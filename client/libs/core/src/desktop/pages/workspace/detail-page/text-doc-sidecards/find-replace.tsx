// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { registerMyoxusCommand } from "@myoxus/core/commands";
import {
  TextDocFindReplaceController,
  type TextDocFindMatchLocation,
  type TextDocStoryGroupLabels,
} from "@myoxus/core/editor/virgultum/text-doc/find-replace-controller";
import { restoreWordStoryFocus } from "@myoxus/core/editor/virgultum/text-doc/selection-ops";
import { registerTextDocFindController } from "@myoxus/core/editor/virgultum/text-doc/story-decorations/find-replace";
import { DocsService } from "@myoxus/core/modules/doc";
import {
  createDocumentFindHotkeyListener,
  openDocumentFind,
} from "@myoxus/core/modules/find-replace";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import {
  useIsActiveView,
  ViewService,
  type WorkbenchView,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ReplaceIcon, SearchIcon } from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  BODY_STORY_ID,
  clampUtf16Offset,
  getParagraphYText,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import { type ReactNode, useCallback, useEffect, useMemo, useRef } from "react";

import { FindReplaceSidecard } from "../sidecards/find-replace/sidecard";
import { useTextDocSessionContext } from "../text-doc-session-context";

const TEXT_DOC_VIEW_FAMILIES = ["document-page"] as const;

export interface TextDocSidecardStubProps {
  readonly docId: string;
  readonly workspaceId: string;
  readonly readonly: boolean;
}

interface PendingWordSearchHandoff {
  readonly docId: string;
  readonly session: TextDocSession;
  readonly query: string;
  readonly targetBlockId?: string;
  readonly view: Pick<WorkbenchView, "showTransientTool">;
}

function escapeCssAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(value);
  }
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}

/**
 * Locate the concrete `[data-word-story-root]` and paragraph DOM node for a
 * Word match across multi-section bodies, headers/footers, nested table cells,
 * footnotes/endnotes, and text boxes. Prefers the actively edited instance when
 * a header/footer story is linked across multiple sections.
 */
function findMatchDomTarget(
  container: HTMLElement,
  storyId: string,
  blockId: string,
): { readonly storyRoot: HTMLElement; readonly paraEl: HTMLElement } | null {
  const escapedStory = escapeCssAttr(storyId);
  const escapedBlock = escapeCssAttr(blockId);
  const storyRoots = container.querySelectorAll<HTMLElement>(
    `[data-word-story-root="${escapedStory}"]`,
  );
  let fallback: {
    readonly storyRoot: HTMLElement;
    readonly paraEl: HTMLElement;
  } | null = null;
  for (const storyRoot of storyRoots) {
    const candidates = storyRoot.querySelectorAll<HTMLElement>(
      `[data-word-block-kind="para"][data-word-block-id="${escapedBlock}"]`,
    );
    for (const paraEl of candidates) {
      if (paraEl.closest("[data-word-story-root]") === storyRoot) {
        if (
          storyRoot.dataset.wordStoryActive === "true" ||
          storyRoot.isContentEditable
        ) {
          return { storyRoot, paraEl };
        }
        if (!fallback) {
          fallback = { storyRoot, paraEl };
        }
      }
    }
  }
  return fallback;
}

function resolvePointInParagraph(
  storyRoot: HTMLElement,
  paraEl: HTMLElement,
  utf16Offset: number,
): { readonly node: Node; readonly offset: number } | null {
  const runs = paraEl.querySelectorAll<HTMLElement>("[data-word-offset]");
  for (const run of runs) {
    if (run.closest("[data-word-story-root]") !== storyRoot) continue;
    const start = Number(run.dataset.wordOffset ?? "0");
    const len = Number(run.dataset.wordLen ?? "0");
    const end = start + len;
    if (run.dataset.wordEmbed === "true") {
      const parent = run.parentNode ?? paraEl;
      const idx = Array.prototype.indexOf.call(parent.childNodes, run);
      if (idx < 0) continue;
      if (utf16Offset <= start) {
        return { node: parent, offset: idx };
      }
      if (utf16Offset === end) {
        return { node: parent, offset: idx + 1 };
      }
      continue;
    }
    if (utf16Offset >= start && utf16Offset <= end) {
      const walker = document.createTreeWalker(run, NodeFilter.SHOW_TEXT);
      let remaining = utf16Offset - start;
      let textNode = walker.nextNode() as Text | null;
      let lastText: Text | null = null;
      while (textNode) {
        lastText = textNode;
        if (remaining <= textNode.length) {
          return { node: textNode, offset: remaining };
        }
        remaining -= textNode.length;
        textNode = walker.nextNode() as Text | null;
      }
      if (lastText) {
        return { node: lastText, offset: lastText.length };
      }
      return { node: run, offset: 0 };
    }
  }
  return null;
}

function measureMatchRect(
  storyRoot: HTMLElement,
  paraEl: HTMLElement,
  start: number,
  end: number,
): DOMRect | null {
  const startPt = resolvePointInParagraph(storyRoot, paraEl, start);
  const endPt = resolvePointInParagraph(storyRoot, paraEl, end);
  if (startPt && endPt) {
    try {
      const range = document.createRange();
      range.setStart(startPt.node, startPt.offset);
      range.setEnd(endPt.node, endPt.offset);
      const rect = range.getBoundingClientRect();
      if (rect.width > 0 || rect.height > 0) {
        return rect;
      }
    } catch {
      // Fall back to paragraph bounds.
    }
  }
  const paraRect = paraEl.getBoundingClientRect();
  return paraRect.width > 0 || paraRect.height > 0 ? paraRect : null;
}

function scrollMatchIntoCanvas(
  container: HTMLElement | null,
  location: TextDocFindMatchLocation,
): void {
  if (!container) return;
  const target = findMatchDomTarget(
    container,
    location.storyId,
    location.blockId,
  );
  if (!target) return;

  const rect = measureMatchRect(
    target.storyRoot,
    target.paraEl,
    location.start,
    location.end,
  );
  const containerRect = container.getBoundingClientRect();
  if (rect && containerRect.height > 0) {
    const targetTop =
      container.scrollTop +
      (rect.top - containerRect.top) -
      (container.clientHeight - rect.height) / 2;
    const targetLeft =
      rect.left < containerRect.left || rect.right > containerRect.right
        ? container.scrollLeft +
          (rect.left - containerRect.left) -
          (container.clientWidth - rect.width) / 2
        : container.scrollLeft;
    if (typeof container.scrollTo === "function") {
      container.scrollTo({
        top: Math.max(0, targetTop),
        left: Math.max(0, targetLeft),
        behavior: "smooth",
      });
      return;
    }
  }

  target.paraEl.scrollIntoView({
    behavior: "smooth",
    block: "center",
    inline: "nearest",
  });
}

function restoreFocusAfterFind(
  container: HTMLElement | null,
  session: TextDocSession,
  location: TextDocFindMatchLocation | null,
): void {
  if (container && location) {
    const target = findMatchDomTarget(
      container,
      location.storyId,
      location.blockId,
    );
    if (target && target.storyRoot.isContentEditable) {
      const yText = getParagraphYText(
        session.ydoc,
        location.storyId,
        location.blockId,
      );
      if (yText) {
        const start = clampUtf16Offset(yText, location.start);
        const end = clampUtf16Offset(yText, location.end);
        // Focus BEFORE `session.setSelection` so any synchronous `selectionchange`
        // emitted on focus never clobbers the restored match selection.
        target.storyRoot.focus({ preventScroll: true });
        session.setSelection({
          kind: "text",
          storyId: location.storyId,
          anchor: { blockId: location.blockId, offset: start },
          focus: { blockId: location.blockId, offset: end },
        });
        return;
      }
    }
  }
  const activeStoryId =
    container?.querySelector<HTMLElement>(
      '[data-word-story-root][data-word-story-active="true"]',
    )?.dataset.wordStoryRoot ??
    session.selection?.storyId ??
    BODY_STORY_ID;
  restoreWordStoryFocus(container, session, activeStoryId);
}

/**
 * Right-Sidebar Find & Replace surface (`surfaceId="find-replace"`, `WD-07d`)
 * plugging `TextDocFindReplaceController`, CSS Custom Highlight decorations,
 * `Ctrl/Cmd+F`/`H` hotkeys, Command Center actions, and `?find=` search
 * handoffs into the shared `FindReplaceSidecard` via `TextDocSessionContext`.
 */
export function TextDocFindReplaceSidecard({
  docId,
  readonly,
}: TextDocSidecardStubProps): ReactNode {
  const t = useI18n();
  const ctx = useTextDocSessionContext();
  const session = ctx?.session ?? null;
  const view = useServiceOptional(ViewService)?.view;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const docs = useServiceOptional(DocsService);
  const server = useLiveData(
    useServiceOptional(WorkspaceServerService)?.server$,
  );
  const account = useLiveData(server?.account$);
  const isActiveView = useIsActiveView();

  const docRecord$ = useMemo(
    () => docs?.list.doc$(docId) ?? null,
    [docs, docId],
  );
  const docRecord = useLiveData(docRecord$);
  const isInTrash = Boolean(useLiveData(docRecord?.trash$));

  const effectiveReadonly =
    readonly ||
    Boolean(ctx?.readonly) ||
    ctx?.viewMode === "print" ||
    ctx?.markupMode === "original";

  const effectiveReadonlyRef = useRef(effectiveReadonly);
  effectiveReadonlyRef.current = effectiveReadonly;

  const containerRef = useRef(ctx?.container$);
  containerRef.current = ctx?.container$;

  const workspaceRef = useRef(workspace);
  workspaceRef.current = workspace;

  const accountRef = useRef(account);
  accountRef.current = account;

  const controllerRef = useRef<TextDocFindReplaceController | null>(null);
  const jumpRafRef = useRef<number | null>(null);
  const restoreFocusRafRef = useRef<number | null>(null);
  const handoffCleanupRef = useRef<(() => void) | null>(null);
  const pendingHandoffRef = useRef<PendingWordSearchHandoff | null>(null);
  const handoffInterruptedRef = useRef(false);

  const storyGroupLabels = useMemo<TextDocStoryGroupLabels>(
    () => ({
      header: t["com.myoxus.settings.workspace.documents.badge.header"](),
      footer: t["com.myoxus.pdf-export.dialog.field.footer"](),
      headerForSection: (section) =>
        t["com.myoxus.text-doc.canvas.header-label"]({ section }),
      footerForSection: (section) =>
        t["com.myoxus.text-doc.canvas.footer-label"]({ section }),
      footnote: t["com.myoxus.editor.footnote"](),
      endnote: t["com.myoxus.editor.endnote"](),
      textbox: t["com.myoxus.text-doc.object.textbox"](),
    }),
    [t],
  );
  const storyGroupLabelsRef = useRef(storyGroupLabels);
  storyGroupLabelsRef.current = storyGroupLabels;

  const cancelPendingJump = useCallback(() => {
    if (jumpRafRef.current !== null) {
      cancelAnimationFrame(jumpRafRef.current);
      jumpRafRef.current = null;
    }
    if (restoreFocusRafRef.current !== null) {
      cancelAnimationFrame(restoreFocusRafRef.current);
      restoreFocusRafRef.current = null;
    }
  }, []);

  const controller = useMemo(() => {
    if (!session) return null;
    return new TextDocFindReplaceController({
      session,
      isReadonly: () => effectiveReadonlyRef.current,
      revisionActor: () => {
        const current = accountRef.current;
        if (!current) return null;
        const author = (current.label || current.email || "").trim();
        if (!author) return null;
        return { author, date: new Date().toISOString() };
      },
      storyGroupLabels: () => storyGroupLabelsRef.current,
      onJumpToMatch: (location) => {
        // Defer one animation frame so post-replace jumps measure committed DOM.
        if (jumpRafRef.current !== null) {
          cancelAnimationFrame(jumpRafRef.current);
        }
        jumpRafRef.current = requestAnimationFrame(() => {
          jumpRafRef.current = null;
          scrollMatchIntoCanvas(containerRef.current?.value ?? null, location);
        });
      },
      onRestoreFocus: () => {
        const loc = controllerRef.current?.activeMatchLocation ?? null;
        restoreFocusAfterFind(
          containerRef.current?.value ?? null,
          session,
          loc,
        );
        // `WorkbenchContextPanelSurface` returns focus to its header toggle in
        // a post-commit effect when closing a transient tool; re-assert editor
        // focus on the next frame if focus was pulled outside the canvas.
        if (restoreFocusRafRef.current !== null) {
          cancelAnimationFrame(restoreFocusRafRef.current);
        }
        restoreFocusRafRef.current = requestAnimationFrame(() => {
          restoreFocusRafRef.current = null;
          const container = containerRef.current?.value ?? null;
          if (
            container &&
            !container.contains(document.activeElement) &&
            !document.activeElement?.closest(
              '[role="dialog"], [aria-modal="true"]',
            )
          ) {
            restoreFocusAfterFind(container, session, loc);
          }
        });
      },
    });
  }, [session]);

  controllerRef.current = controller;

  const startSearchHandoff = useCallback(
    (payload: PendingWordSearchHandoff) => {
      if (!session || !controller || payload.session !== session) return;
      handoffCleanupRef.current?.();
      handoffInterruptedRef.current = false;
      pendingHandoffRef.current = payload;

      const abortController = new AbortController();
      let cancelled = false;
      let consumed = false;
      let unsubRoot: (() => void) | null = null;
      let rafOuter: number | null = null;
      let rafInner: number | null = null;

      const clearPendingIfSame = () => {
        if (pendingHandoffRef.current === payload) {
          pendingHandoffRef.current = null;
        }
      };

      const cleanup = () => {
        cancelled = true;
        abortController.abort();
        unsubRoot?.();
        unsubRoot = null;
        if (rafOuter !== null) {
          cancelAnimationFrame(rafOuter);
          rafOuter = null;
        }
        if (rafInner !== null) {
          cancelAnimationFrame(rafInner);
          rafInner = null;
        }
      };
      handoffCleanupRef.current = cleanup;

      const consume = () => {
        if (cancelled || consumed || !session.root) return;
        consumed = true;
        unsubRoot?.();
        unsubRoot = null;

        if (!controller.hasSearchHandoffMatch(payload.query)) {
          clearPendingIfSame();
          return;
        }

        controller.activate({
          query: payload.query,
          expandReplace: false,
          jump: false,
          resetOptions: true,
        });
        payload.view.showTransientTool("find-replace");

        rafOuter = requestAnimationFrame(() => {
          rafOuter = null;
          if (cancelled) return;
          rafInner = requestAnimationFrame(() => {
            rafInner = null;
            if (cancelled) return;
            clearPendingIfSame();
            const jumped = payload.targetBlockId
              ? controller.selectFirstInBlock(payload.targetBlockId, {
                  jump: true,
                })
              : false;
            if (!jumped) {
              controller.selectFirstBodyMatch({ jump: true });
            }
          });
        });
      };

      const waitForRootAndConsume = () => {
        if (cancelled) return;
        if (session.root) {
          consume();
          return;
        }
        unsubRoot = session.subscribe(() => {
          if (!session.root) return;
          unsubRoot?.();
          unsubRoot = null;
          queueMicrotask(() => {
            consume();
          });
        });
      };

      const docEngine = workspaceRef.current?.engine?.doc as
        | {
            waitForDocLoaded?: (
              id: string,
              signal?: AbortSignal,
            ) => Promise<void>;
          }
        | undefined;

      if (typeof docEngine?.waitForDocLoaded === "function") {
        void docEngine
          .waitForDocLoaded(payload.docId, abortController.signal)
          .then(() => {
            waitForRootAndConsume();
          })
          .catch(() => {
            // Ignore aborts when navigating away or under StrictMode remount.
          });
      } else {
        waitForRootAndConsume();
      }
    },
    [controller, session],
  );

  // Bind controller into the story-decorations registry for CSS Custom Highlights,
  // resume any StrictMode-interrupted `?find=` handoff for the same session/doc,
  // and deactivate cleanly on session swap or unmount.
  useEffect(() => {
    if (!session || !controller) return;
    const unregister = registerTextDocFindController(session, controller);

    const pending = pendingHandoffRef.current;
    if (pending) {
      if (pending.session !== session || pending.docId !== docId) {
        pendingHandoffRef.current = null;
        handoffInterruptedRef.current = false;
      } else if (handoffInterruptedRef.current) {
        handoffInterruptedRef.current = false;
        startSearchHandoff(pending);
      }
    }

    return () => {
      cancelPendingJump();
      if (pendingHandoffRef.current) {
        handoffInterruptedRef.current = true;
      }
      handoffCleanupRef.current?.();
      handoffCleanupRef.current = null;
      unregister();
      controller.deactivate();
    };
  }, [cancelPendingJump, controller, docId, session, startSearchHandoff]);

  // Refresh localized story group headers immediately on dynamic language switch.
  useEffect(() => {
    controller?.refreshLabels();
  }, [controller, storyGroupLabels]);

  // Register `Ctrl/Cmd+F`, `Ctrl+H` / `Cmd+Shift+H` / `Cmd+Alt+F` (capture
  // phase so `TextDocStoryEditor`'s bubble `stopPropagation` never blocks them)
  // and Command Center actions strictly while this active Word pane is not trashed.
  useEffect(() => {
    if (!view || !controller || !isActiveView) return;

    const unsubs: Array<() => void> = [];

    if (!isInTrash) {
      const hotkeyListener = createDocumentFindHotkeyListener({
        view,
        findReplace: controller,
        isReadonly: () => effectiveReadonlyRef.current,
      });
      window.addEventListener("keydown", hotkeyListener, { capture: true });
      unsubs.push(() => {
        window.removeEventListener("keydown", hotkeyListener, {
          capture: true,
        });
      });
    }

    unsubs.push(
      registerMyoxusCommand({
        id: "editor:find-in-document",
        preconditionStrategy: () => !isInTrash,
        category: "editor:page",
        icon: <SearchIcon />,
        label: t["com.myoxus.find-replace.command.find"](),
        keyBinding: {
          binding: "$mod+f",
          skipRegister: true,
        },
        run() {
          openDocumentFind({
            view,
            findReplace: controller,
            expandReplace: false,
            readonly: effectiveReadonlyRef.current,
            captureSelection: false,
          });
        },
      }),
      registerMyoxusCommand({
        id: "editor:find-and-replace-in-document",
        preconditionStrategy: () => !isInTrash,
        category: "editor:page",
        icon: <ReplaceIcon />,
        label: t["com.myoxus.find-replace.command.find-replace"](),
        keyBinding: {
          binding: "$mod+Shift+h",
          skipRegister: true,
        },
        run() {
          openDocumentFind({
            view,
            findReplace: controller,
            expandReplace: true,
            readonly: effectiveReadonlyRef.current,
            captureSelection: false,
          });
        },
      }),
    );

    return () => {
      for (const unsub of unsubs) {
        unsub();
      }
    };
  }, [controller, isActiveView, isInTrash, t, view]);

  // Consume `?find=` handoffs from Command Center / `/search/results` once the
  // Yjs document has hydrated, opening transiently ONLY when live content hits.
  const handleSearchHandoff = useCallback(
    ({
      query,
      targetBlockId,
      view: targetView,
    }: {
      query: string;
      targetBlockId?: string;
      view: Pick<WorkbenchView, "showTransientTool">;
    }) => {
      if (!session || !controller) return;
      startSearchHandoff({
        docId,
        session,
        query,
        targetBlockId,
        view: targetView,
      });
    },
    [controller, docId, session, startSearchHandoff],
  );

  if (!controller) {
    return null;
  }

  return (
    <FindReplaceSidecard
      readonly={effectiveReadonly}
      isJournal={false}
      controller={controller}
      viewFamilies={TEXT_DOC_VIEW_FAMILIES}
      onSearchHandoff={handleSearchHandoff}
    />
  );
}
