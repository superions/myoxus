// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { EditorService } from "@myoxus/core/modules/editor";
import {
  evaluateSearchHandoff,
  FindReplaceService,
  stripFindParamFromSearch,
} from "@myoxus/core/modules/find-replace";
import type { FindReplaceController } from "@myoxus/core/modules/find-replace/shortcuts";
import { parseDocSearchParams } from "@myoxus/core/modules/navigation/utils";
import {
  ViewContextSurface,
  ViewService,
  type WorkbenchView,
} from "@myoxus/core/modules/workbench";
import type { ComponentProps } from "react";
import { useI18n } from "@myoxus/i18n";
import { SearchIcon } from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import { useEffect, useRef } from "react";

import { FindReplacePanel } from "./panel";

const FIND_REPLACE_VIEW_FAMILIES = [
  "document-page",
  "document-edgeless",
  "journal",
] as const;

export interface FindReplaceSidecardProps {
  readonly readonly: boolean;
  readonly isJournal: boolean;
  readonly controller?: FindReplaceController;
  readonly viewFamilies?: ComponentProps<
    typeof ViewContextSurface
  >["viewFamilies"];
  readonly onSearchHandoff?: (params: {
    query: string;
    targetBlockId?: string;
    controller: FindReplaceController;
    view: Pick<WorkbenchView, "showTransientTool">;
  }) => void;
}

export function FindReplaceSidecard({
  readonly,
  isJournal,
  controller,
  viewFamilies,
  onSearchHandoff,
}: FindReplaceSidecardProps) {
  const t = useI18n();
  const editor = useServiceOptional(EditorService)?.editor;
  const serviceFindReplace = useServiceOptional(FindReplaceService);
  const findReplace = controller ?? serviceFindReplace;
  const view = useServiceOptional(ViewService)?.view;
  const location = useLiveData(view?.location$);
  const pendingJumpRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      pendingJumpRef.current?.();
      pendingJumpRef.current = null;
    };
  }, []);

  // Consume transient `?find=` handoff from Command Center or `/search/results`.
  // Opens the dashlet transiently ONLY when the query matches live body content
  // (never title-only hits or stale index entries) and always strips `?find=`.
  useEffect(() => {
    if (!view || !location || !findReplace) return;
    const rawFind = new URLSearchParams(location.search).get("find")?.trim();
    if (!rawFind) return;

    const parsedParams = parseDocSearchParams(location.search);
    if (!editor) {
      if (!onSearchHandoff) return;
      const currentLoc = view.history.location;
      const cleanedSearch = stripFindParamFromSearch(currentLoc.search);
      if (cleanedSearch !== currentLoc.search) {
        view.replace({
          pathname: currentLoc.pathname,
          search: cleanedSearch,
          hash: currentLoc.hash,
        });
      }
      const targetBlockId =
        parsedParams.blockIds?.[0] ?? parsedParams.elementIds?.[0];
      onSearchHandoff({
        query: rawFind,
        targetBlockId,
        controller: findReplace,
        view,
      });
      return;
    }

    const store = editor.doc.virgultumDoc;
    const targetBlockId =
      parsedParams.blockIds?.[0] ??
      parsedParams.elementIds?.[0] ??
      editor.selector$.value?.blockIds?.[0] ??
      editor.selector$.value?.elementIds?.[0];

    const abortController = new AbortController();
    let cancelled = false;
    let consumed = false;

    const consume = () => {
      if (cancelled || consumed || !store.root) return;
      consumed = true;

      const currentLoc = view.history.location;
      const cleanedSearch = stripFindParamFromSearch(currentLoc.search);
      if (cleanedSearch !== currentLoc.search) {
        view.replace({
          pathname: currentLoc.pathname,
          search: cleanedSearch,
          hash: currentLoc.hash,
        });
      }

      const mode = editor.mode$.value === "edgeless" ? "edgeless" : "page";
      const evaluation = evaluateSearchHandoff(store, rawFind, {
        mode,
        isJournal,
      });

      if (!evaluation.shouldOpen) {
        return;
      }

      findReplace.activate({
        isJournal,
        query: rawFind,
        expandReplace: false,
        jump: false,
        resetOptions: true,
      });
      view.showTransientTool("find-replace");

      if (evaluation.hasActiveBodyMatch) {
        // Keep the settled jump alive across the location re-render triggered
        // by stripping `?find=`, cancelling only on unmount or a newer handoff.
        pendingJumpRef.current?.();
        let jumpCancelled = false;
        let rafInner: number | null = null;
        const rafOuter = requestAnimationFrame(() => {
          if (jumpCancelled) return;
          rafInner = requestAnimationFrame(() => {
            if (jumpCancelled) return;
            pendingJumpRef.current = null;
            const jumped = targetBlockId
              ? Boolean(
                  findReplace.selectFirstInBlock?.(targetBlockId, {
                    jump: true,
                  }),
                )
              : false;
            if (!jumped) {
              findReplace.selectFirstBodyMatch?.({ jump: true });
            }
          });
        });
        pendingJumpRef.current = () => {
          jumpCancelled = true;
          cancelAnimationFrame(rafOuter);
          if (rafInner !== null) cancelAnimationFrame(rafInner);
        };
      }
    };

    const waitForRootAndConsume = () => {
      if (cancelled) return;
      if (store.root) {
        consume();
        return;
      }
      const sub = store.slots.rootAdded.subscribe(() => {
        if (!store.root) return;
        sub.unsubscribe();
        // Defer past the active Yjs hydration transaction so child blocks are
        // materialized before `readPageContent(store)` evaluates body matches.
        queueMicrotask(() => {
          consume();
        });
      });
      abortController.signal.addEventListener(
        "abort",
        () => sub.unsubscribe(),
        { once: true },
      );
    };

    const waitForSyncReady = (
      editor.doc as {
        waitForSyncReady?: (signal?: AbortSignal) => Promise<void>;
      }
    ).waitForSyncReady;

    if (typeof waitForSyncReady === "function") {
      void waitForSyncReady
        .call(editor.doc, abortController.signal)
        .then(() => {
          waitForRootAndConsume();
        })
        .catch(() => {
          // Ignore aborts when navigating away before sync settles.
        });
    } else {
      waitForRootAndConsume();
    }

    return () => {
      cancelled = true;
      abortController.abort();
    };
  }, [editor, findReplace, isJournal, location, onSearchHandoff, view]);

  if (!findReplace) {
    return null;
  }

  return (
    <ViewContextSurface
      surfaceId="find-replace"
      order={5}
      label={t["com.myoxus.find-replace.title"]()}
      tooltip={t["com.myoxus.find-replace.tooltip"]()}
      icon={<SearchIcon />}
      viewFamilies={viewFamilies ?? FIND_REPLACE_VIEW_FAMILIES}
      boundedBody
    >
      <FindReplacePanel
        readonly={readonly}
        isJournal={isJournal}
        controller={findReplace}
      />
    </ViewContextSurface>
  );
}
