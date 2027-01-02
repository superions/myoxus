// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import {
  extractWordCommentAnchorFromSelection,
  registerTextDocCommentHighlightState,
  scrollToWordCommentAnchor,
} from "@myoxus/core/editor/virgultum/text-doc/comment-anchor-bridge";
import type { DocCommentEntity } from "@myoxus/core/modules/comment/entities/doc-comment";
import { DocCommentManagerService } from "@myoxus/core/modules/comment/services/doc-comment-manager";
import type {
  CommentAnchorBridge,
  DocComment,
  TextDocCommentAnchor,
} from "@myoxus/core/modules/comment/types";
import { ServerService } from "@myoxus/core/modules/server";
import { ViewService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { ServerFeature } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { CommentIcon } from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { Button } from "@myoxus/ui-facade";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { CommentsSidecard } from "../sidecards/comments/sidecard";
import { useTextDocSessionContext } from "../text-doc-session-context";

const TEXT_DOC_VIEW_FAMILIES = ["document-page"] as const;
const SYNC_WAIT_TIMEOUT_MS = 5_000;

export interface TextDocSidecardStubProps {
  readonly docId: string;
  readonly workspaceId: string;
  readonly readonly: boolean;
}

function isTextDocCommentAnchor(value: unknown): value is TextDocCommentAnchor {
  if (!value || typeof value !== "object") return false;
  const rec = value as Record<string, unknown>;
  return (
    typeof rec.storyId === "string" &&
    rec.storyId.trim().length > 0 &&
    typeof rec.paraId === "string" &&
    rec.paraId.trim().length > 0 &&
    typeof rec.startRelPos === "number" &&
    Number.isFinite(rec.startRelPos) &&
    typeof rec.endRelPos === "number" &&
    Number.isFinite(rec.endRelPos)
  );
}

/**
 * Always-mounted Word document Comments sidecard host (`surfaceId="comment"`,
 * `WD-10c`):
 * - Hydrates live Postgres comments & projects canvas range highlights via
 *   `registerTextDocCommentHighlightState` immediately on load.
 * - Registers `session.registerNewCommentHook` so the Word canvas context menu
 *   and Review ribbon `"New comment"` trigger work even before the Comments
 *   sidecard is opened.
 * - Renders a `"New comment"` action button at the top of the shared
 *   `CommentsSidecard` (gated by `Doc_Comments_Create`, working for both
 *   `Editor` and `DocRole::Commenter`).
 */
export function TextDocCommentsSidecard({
  docId,
}: TextDocSidecardStubProps): ReactNode {
  const t = useI18n();
  const ctx = useTextDocSessionContext();
  const session = ctx?.session ?? null;
  const workspace = useService(WorkspaceService).workspace;
  const serverService = useService(ServerService);
  const serverConfig = useLiveData(serverService.server.config$);
  const commentManager = useService(DocCommentManagerService);
  const view = useServiceOptional(ViewService)?.view;

  const isAvailable =
    workspace.flavour !== "local" &&
    serverConfig.features.includes(ServerFeature.Comment);

  const canCreateGuard = useGuard("Doc_Comments_Create", docId, {
    enabled: isAvailable,
    revalidate: "if-missing",
  });
  const canCreate = Boolean(isAvailable && canCreateGuard);

  const [entity, setEntity] = useState<DocCommentEntity | null>(null);
  const entityRef = useRef<DocCommentEntity | null>(null);
  entityRef.current = entity;

  const containerRef = useRef(ctx?.container$);
  containerRef.current = ctx?.container$;

  const refreshPreviewRef = useRef(ctx?.refreshPreview);
  refreshPreviewRef.current = ctx?.refreshPreview;

  // Retain a live ref-counted `DocCommentEntity` while this TextDocDetail view
  // is open so canvas comment highlights and context-menu "New comment" work
  // immediately without waiting for the Comments sidecard tab to be opened.
  useEffect(() => {
    if (!isAvailable || !docId) {
      setEntity(null);
      return;
    }
    const ref = commentManager.get(docId);
    const cur = ref.obj;
    setEntity(cur);
    cur.start();
    return () => {
      cur.stop();
      ref.release();
      setEntity(null);
    };
  }, [commentManager, docId, isAvailable]);

  // Honor `?commentId=` deep links (Inbox `@mention` / reply notifications &
  // "Copy link" URLs) by opening the Comments sidecard, highlighting the thread,
  // and scrolling to its Word canvas anchor once comments hydrate.
  const viewLocation = useLiveData(view?.location$);
  const deepLinkCommentId = useMemo(() => {
    const search = viewLocation?.search;
    if (!search) return null;
    const id = new URLSearchParams(search).get("commentId")?.trim();
    return id || null;
  }, [viewLocation?.search]);
  const deepLinkKey = deepLinkCommentId
    ? `${viewLocation?.key ?? ""}:${deepLinkCommentId}`
    : null;
  const scrolledDeepLinkRef = useRef<string | null>(null);
  const entityComments = useLiveData(entity?.comments$);
  const canvasContainer = useLiveData(ctx?.container$);

  useEffect(() => {
    if (!deepLinkCommentId || !deepLinkKey || !entity || !isAvailable) return;
    view?.showTool("comment");
    entity.highlightComment(deepLinkCommentId);
  }, [deepLinkCommentId, deepLinkKey, entity, isAvailable, view]);

  useEffect(() => {
    if (
      !deepLinkCommentId ||
      !deepLinkKey ||
      !session ||
      !entityComments ||
      scrolledDeepLinkRef.current === deepLinkKey
    ) {
      return;
    }
    const matchedThread = entityComments.find(
      (c) =>
        c.id === deepLinkCommentId ||
        c.replies?.some((r) => r.id === deepLinkCommentId),
    );
    if (!matchedThread) return;
    if (!matchedThread.textDocDurableId) {
      scrolledDeepLinkRef.current = deepLinkKey;
      return;
    }
    if (!canvasContainer) return;

    let disposed = false;
    let rafId: number | null = null;
    let timeoutId: ReturnType<typeof setTimeout> | null = null;
    let unsubscribeSession: (() => void) | null = null;
    let observer: MutationObserver | null = null;

    const cleanupListeners = () => {
      if (rafId !== null) {
        cancelAnimationFrame(rafId);
        rafId = null;
      }
      if (timeoutId !== null) {
        clearTimeout(timeoutId);
        timeoutId = null;
      }
      unsubscribeSession?.();
      unsubscribeSession = null;
      observer?.disconnect();
      observer = null;
    };

    const scheduleAttempt = () => {
      if (disposed || scrolledDeepLinkRef.current === deepLinkKey) return;
      if (rafId !== null) return;
      rafId = requestAnimationFrame(() => {
        rafId = null;
        if (disposed || scrolledDeepLinkRef.current === deepLinkKey) return;
        if (
          scrollToWordCommentAnchor(canvasContainer, session, matchedThread)
        ) {
          scrolledDeepLinkRef.current = deepLinkKey;
          cleanupListeners();
        }
      });
    };

    unsubscribeSession = session.subscribe(scheduleAttempt);
    if (typeof MutationObserver !== "undefined") {
      observer = new MutationObserver(scheduleAttempt);
      observer.observe(canvasContainer, { childList: true, subtree: true });
    }
    // Bound retries for orphaned comments whose anchor markers were deleted.
    timeoutId = setTimeout(() => {
      scrolledDeepLinkRef.current = deepLinkKey;
      cleanupListeners();
    }, 10_000);
    scheduleAttempt();

    return () => {
      disposed = true;
      cleanupListeners();
    };
  }, [
    canvasContainer,
    deepLinkCommentId,
    deepLinkKey,
    entityComments,
    session,
  ]);

  // Project live comment anchors (`word-comment-anchor` / active) onto the canvas.
  useEffect(() => {
    if (!session || !entity) return;
    return registerTextDocCommentHighlightState(session, {
      comments$: entity.comments$,
      highlightedId$: entity.commentHighlighted$,
    });
  }, [entity, session]);

  const startNewWordComment = useCallback(
    async (preferredQuote?: string): Promise<boolean> => {
      const curEntity = entityRef.current;
      if (!canCreate || !curEntity || !session) return false;
      const anchor = extractWordCommentAnchorFromSelection(
        session,
        preferredQuote,
      );
      if (!anchor) return false;
      view?.showTool("comment");
      await curEntity.addComment([], anchor.quote, anchor);
      return true;
    },
    [canCreate, session, view],
  );

  // Activate the pre-wired canvas context-menu & Review ribbon "New comment" hook.
  useEffect(() => {
    if (!session || !canCreate || !entity) return;
    return session.registerNewCommentHook((event) =>
      startNewWordComment(event.quote),
    );
  }, [canCreate, entity, session, startNewWordComment]);

  const anchorBridge = useMemo<CommentAnchorBridge>(
    () => ({
      hasModes: false,
      focusThread: (thread: DocComment) => {
        if (!session) return;
        scrollToWordCommentAnchor(
          containerRef.current?.value ?? null,
          session,
          thread,
        );
      },
      createComment: async ({ content, mentions, customAnchor }) => {
        const curEntity = entityRef.current;
        if (!curEntity) {
          throw new Error("Comment entity unavailable");
        }
        const anchor = isTextDocCommentAnchor(customAnchor)
          ? customAnchor
          : session
            ? extractWordCommentAnchorFromSelection(session, content.preview)
            : null;
        if (!anchor) {
          throw new Error("Could not resolve text document comment anchor");
        }

        // Wait briefly for pending local Yjs edits to flush before the server
        // validates UTF-16 anchor coordinates on its snapshot (`comments.rs`).
        const docEngine = workspace.engine.doc as
          | {
              waitForSynced?: (
                id: string,
                signal?: AbortSignal,
              ) => Promise<void>;
            }
          | undefined;
        if (typeof docEngine?.waitForSynced === "function") {
          const controller = new AbortController();
          const timerId = window.setTimeout(
            () => controller.abort(),
            SYNC_WAIT_TIMEOUT_MS,
          );
          try {
            await docEngine.waitForSynced(docId, controller.signal);
          } catch {
            // Proceed even on timeout/abort; server will validate live state.
          } finally {
            window.clearTimeout(timerId);
          }
        }

        const created = await curEntity.createTextDocComment({
          content,
          anchor,
          mentions,
        });
        refreshPreviewRef.current?.();
        return created;
      },
    }),
    [docId, session, workspace.engine.doc],
  );

  if (!isAvailable) {
    return null;
  }

  const headerAction = canCreate ? (
    <Button
      size="compact"
      variant="secondary"
      prefix={<CommentIcon />}
      disabled={!session || !entity}
      data-testid="text-doc-new-comment-btn"
      onMouseDown={(e) => {
        // Keep the current canvas text selection intact so anchor extraction
        // captures the user's highlighted quote cleanly.
        e.preventDefault();
      }}
      onClick={() => {
        void startNewWordComment();
      }}
    >
      {t["com.myoxus.text-doc.context-menu.new-comment"]()}
    </Button>
  ) : undefined;

  return (
    <CommentsSidecard
      workspaceFlavour={workspace.flavour}
      docId={docId}
      optionalAnchorBridge={anchorBridge}
      viewFamilies={TEXT_DOC_VIEW_FAMILIES}
      headerAction={headerAction}
    />
  );
}
