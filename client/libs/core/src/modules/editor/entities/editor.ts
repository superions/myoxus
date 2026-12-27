import type { MyoxusEditorContainer } from "@myoxus/core/editor/virgultum/doc-editor";
import { Entity, LiveData } from "@myoxus/infra";
import { effect } from "@preact/signals-core";
import { PresentTool } from "@virgultum/editor/blocks/frame";
import { DefaultTool } from "@virgultum/editor/blocks/surface";
import type { DocTitle } from "@virgultum/editor/fragments/doc-title";
import { findCommentedTexts } from "@virgultum/editor/inlines/comment";
import type { DocMode, ReferenceParams } from "@virgultum/editor/model";
import { HighlightSelection } from "@virgultum/editor/shared/selection";
import {
  DocModeProvider,
  findCommentedBlocks,
  findCommentedElements,
} from "@virgultum/editor/shared/services";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import type { InlineEditor } from "@virgultum/core/runtime/inline";
import { isEqual, omit } from "lodash-es";
import { skip } from "rxjs";

import { TemplateCheckService } from "../../template-doc/services/template-check";
import { DocCommentManagerService } from "../../comment/services/doc-comment-manager";
import { CommentPanelService } from "../../comment/services/comment-panel-service";
import { primaryModeToEditorMode, type DocService } from "../../doc";
import { parseDocSearchParams } from "../../navigation/utils";
import type { WorkbenchView } from "../../workbench";
import type { WorkspaceService } from "../../workspace";
import { EditorScope } from "../scopes/editor";
import type { EditorSelector } from "../types";
import type { PageBookmark } from "../../../editor/virgultum/doc-editor/plain-page-input";

type EditorDocStore = DocService["doc"]["virgultumDoc"];

/**
 * Materialize the canonical canvas container before Edgeless services mount.
 *
 * Older and imported Page documents can legitimately have no surface block.
 * Switching such a document directly to Edgeless used to mount an unusable
 * editor whose root service threw before its first render. Readonly or
 * structurally incomplete documents stay in Page mode instead of failing.
 */
export function ensureEdgelessSurface(doc: EditorDocStore): boolean {
  if (doc.getBlocksByFlavour("myoxus:surface").length > 0) {
    return true;
  }

  const root = doc.root;
  if (!root || doc.readonly) {
    return false;
  }

  doc.addBlock("myoxus:surface", {}, root.id);
  return doc.getBlocksByFlavour("myoxus:surface").length > 0;
}

/**
 * Distinguishes page-root title diagnostics (`blockId` empty, root not yet
 * hydrated, or matching the page root block) from non-root `kind === "title"`
 * diagnostics such as `myoxus:callout` custom titles so navigation targets the
 * owning block.
 */
export function isRootTitleDiagnostic(
  diagnostic: { kind: string; blockId?: string },
  rootBlockId?: string | null,
): boolean {
  return (
    diagnostic.kind === "title" &&
    (!diagnostic.blockId || !rootBlockId || diagnostic.blockId === rootBlockId)
  );
}

export class Editor extends Entity {
  readonly scope = this.framework.createScope(EditorScope, {
    editor: this as Editor,
  });

  readonly mode$ = new LiveData<DocMode>("page");
  /** Transient per-view reading mode; prevents accidental edits while keeping links and local folding active. */
  readonly readingMode$ = new LiveData<boolean>(false);
  /** Imperative fold/unfold-all pulse consumed by the active Page renderer. */
  readonly foldAllRequest$ = new LiveData<{
    version: number;
    collapsed: boolean;
  } | null>(null);
  readonly selector$ = new LiveData<EditorSelector | undefined>(undefined);
  readonly doc = this.docService.doc;
  readonly isSharedMode =
    this.workspaceService.workspace.openOptions.isSharedMode;
  readonly editorContainer$ = new LiveData<MyoxusEditorContainer | null>(null);
  readonly nativeOrigin$ = new LiveData<HTMLElement | null>(null);
  pageSelection: PageBookmark | null = null;
  private canvasPresentationOwner?: () => void;
  private pageBlockSelection?: () => string[];
  private commentRef?: ReturnType<DocCommentManagerService["get"]>;

  setReadingMode(reading: boolean) {
    if (this.readingMode$.value === reading) return;
    this.readingMode$.next(reading);
  }

  toggleReadingMode() {
    this.setReadingMode(!this.readingMode$.value);
  }

  requestFoldAll(collapsed: boolean) {
    const nextVersion = (this.foldAllRequest$.value?.version ?? 0) + 1;
    this.foldAllRequest$.next({ version: nextVersion, collapsed });
  }

  openCommentThread(id: string) {
    // Keep the requested highlight across slow sidebar loads and renderer changes.
    if (!this.commentRef) {
      const ref = this.framework
        .get(DocCommentManagerService)
        .get(this.doc.virgultumDoc);
      this.commentRef = ref;
      this.disposables.push(() => ref.release());
    }
    this.framework.get(CommentPanelService).openCommentPanel();
    this.commentRef.obj.highlightComment(id);
  }

  selectedPageBlocks() {
    return this.pageBlockSelection?.() ?? [];
  }

  bindCanvasOrigin(origin: HTMLElement, present: () => void) {
    this.nativeOrigin$.next(origin);
    this.canvasPresentationOwner = present;
    return () => {
      if (this.nativeOrigin$.value === origin) {
        this.nativeOrigin$.next(null);
        this.canvasPresentationOwner = undefined;
      }
    };
  }

  /** Bind the Page viewport without allocating a native standard scope merely
   * to support printing, scroll restoration or a pending route mode. */
  bindPageOrigin(
    origin: HTMLElement,
    viewport: HTMLElement | null,
    selectedBlocks: () => string[],
    options?: { readonly?: boolean },
  ) {
    // React runs descendant layout effects (`PageView`) before parent layout
    // effects (`PageDetailEditor`). Sync explicit readonly state before
    // resolving a pending Edgeless route so neither `false -> true` nor a
    // previously-readonly `true -> false` transition races `ensureEdgelessSurface`.
    if (typeof options?.readonly === "boolean") {
      this.doc.virgultumDoc.readonly = options.readonly;
    }
    const pending = this.pendingWorkbenchMode;
    if (pending) {
      if (this.setMode(pending)) {
        this.pendingWorkbenchMode = null;
        return () => {};
      }
      // At page-ready time a failed surface check is terminal (for example a
      // readonly Page-only document), so expose the actual Page mode in the
      // route instead of leaving an impossible Edgeless URL behind.
      this.pendingWorkbenchMode = null;
      this.workbenchView?.updateQueryString(
        { mode: this.mode$.value },
        { replace: true },
      );
    }
    this.nativeOrigin$.next(origin);
    this.pageBlockSelection = selectedBlocks;
    if (this.scrollPosition.page !== null)
      viewport?.scrollTo(0, this.scrollPosition.page);
    const scroll = () => {
      if (viewport) {
        this.scrollPosition.page = viewport.scrollTop;
        this.workbenchView?.setScrollPosition(viewport.scrollTop);
      }
    };
    viewport?.addEventListener("scroll", scroll);
    const cleanups: (() => void)[] = [
      () => viewport?.removeEventListener("scroll", scroll),
    ];
    const checks = this.framework.getOptional(TemplateCheckService);
    if (checks) {
      const subscription = checks.location$.subscribe((request) => {
        if (!request || request.result.sourceDocId !== this.doc.id) return;
        if (!request.result.isCurrent() || !origin.isConnected) {
          checks.location$.setValue(null);
          return;
        }
        const { diagnostic } = request;
        const isRootTitle = isRootTitleDiagnostic(
          diagnostic,
          this.doc.virgultumDoc?.root?.id,
        );
        const calloutTitleTarget =
          diagnostic.kind === "title" && !isRootTitle
            ? origin.querySelector<HTMLElement>(
                `[data-block-id="${CSS.escape(diagnostic.blockId)}"][data-callout-title]`,
              )
            : null;
        const visibleCalloutTitle =
          calloutTitleTarget && !calloutTitleTarget.hidden
            ? calloutTitleTarget
            : null;
        const target = isRootTitle
          ? origin.querySelector<HTMLElement>("[data-page-title]")
          : diagnostic.kind === "title"
            ? (visibleCalloutTitle ??
              origin.querySelector<HTMLElement>(
                `[data-block-id="${CSS.escape(diagnostic.blockId)}"]`,
              ))
            : diagnostic.kind === "cell"
              ? diagnostic.rowId && diagnostic.columnId
                ? origin.querySelector<HTMLElement>(
                    `[data-block-id="${CSS.escape(diagnostic.blockId)}"] [data-cell-editor][data-row="${CSS.escape(diagnostic.rowId)}"][data-column="${CSS.escape(diagnostic.columnId)}"]`,
                  )
                : null
              : origin.querySelector<HTMLElement>(
                  `[data-page-text="${CSS.escape(diagnostic.blockId)}"], [data-block-id="${CSS.escape(diagnostic.blockId)}"]`,
                );
        target?.scrollIntoView({ block: "center" });
        // Skip DOM offset selection when falling back to an untitled callout
        // block container so title offsets never highlight the callout body.
        const selectOffsets =
          Boolean(target) &&
          (diagnostic.kind !== "title" ||
            isRootTitle ||
            Boolean(visibleCalloutTitle));
        if (target && selectOffsets) {
          const editableHost = target.closest<HTMLElement>(
            '[contenteditable="true"]',
          );
          editableHost?.focus({ preventScroll: true });
          const startOffset = Math.max(0, diagnostic.start);
          const endOffset = Math.max(
            startOffset,
            diagnostic.start + diagnostic.length,
          );
          const locateOffset = (
            rootEl: HTMLElement,
            offset: number,
          ): { node: Node; offset: number } => {
            const walker = document.createTreeWalker(
              rootEl,
              NodeFilter.SHOW_TEXT,
            );
            let remaining = offset;
            let lastText: Text | null = null;
            for (
              let current = walker.nextNode() as Text | null;
              current;
              current = walker.nextNode() as Text | null
            ) {
              lastText = current;
              const length = current.data.length;
              if (remaining <= length) {
                return { node: current, offset: remaining };
              }
              remaining -= length;
            }
            return lastText
              ? { node: lastText, offset: lastText.data.length }
              : { node: rootEl, offset: rootEl.childNodes.length };
          };
          const startPos = locateOffset(target, startOffset);
          const endPos = locateOffset(target, endOffset);
          const range = document.createRange();
          range.setStart(startPos.node, startPos.offset);
          range.setEnd(endPos.node, endPos.offset);
          const selection = window.getSelection();
          selection?.removeAllRanges();
          selection?.addRange(range);
        }
        if (checks.location$.value === request) {
          checks.location$.setValue(null);
        }
      });
      cleanups.push(() => subscription.unsubscribe());
    }
    return () => {
      for (const cleanup of cleanups) cleanup();
      if (this.nativeOrigin$.value === origin) {
        this.nativeOrigin$.next(null);
        this.pageBlockSelection = undefined;
      }
    };
  }
  workbenchView: WorkbenchView | null = null;
  private pendingWorkbenchMode: DocMode | null = null;
  scrollPosition: {
    page: number | null;
    edgeless: {
      centerX: number;
      centerY: number;
      zoom: number;
    } | null;
  } = {
    page: null,
    edgeless: null,
  };

  private readonly focusAt$ = LiveData.computed((get) => {
    const selector = get(this.selector$);
    const mode = get(this.mode$);
    let id = selector?.blockIds?.[0];
    let commentId = selector?.commentId;
    let key: "blockIds" | "elementIds" = "blockIds";

    if (mode === "edgeless") {
      const elementId = selector?.elementIds?.[0];
      if (elementId) {
        id = elementId;
        key = "elementIds";
      }
    }

    if (!id && !commentId) return null;

    return {
      id,
      key,
      mode,
      refreshKey: selector?.refreshKey,
      commentId: commentId,
    };
  });

  isPresenting$ = new LiveData<boolean>(false);

  togglePresentation() {
    const gfx = this.editorContainer$.value?.host?.std.get(
      GfxControllerIdentifier,
    );
    if (!gfx) {
      this.canvasPresentationOwner?.();
      return;
    }
    if (!this.isPresenting$.value) {
      gfx.tool.setTool(PresentTool);
    } else {
      gfx.tool.setTool(DefaultTool);
    }
  }

  setSelector(selector: EditorSelector | undefined) {
    this.selector$.next(selector);
  }

  toggleMode() {
    this.setMode(this.mode$.value === "edgeless" ? "page" : "edgeless");
  }

  setMode(mode: DocMode): boolean {
    if (mode === "edgeless" && !ensureEdgelessSurface(this.doc.virgultumDoc)) {
      return false;
    }
    this.mode$.next(mode);
    return true;
  }

  /**
   * sync editor params with view query string
   *
   * this function will be called when editor is initialized with in a workbench view
   *
   * this won't be called in shared page.
   */
  bindWorkbenchView(view: WorkbenchView) {
    if (this.workbenchView) {
      throw new Error("already bound");
    }
    this.workbenchView = view;
    const savedScrollPosition = view.getScrollPosition() ?? null;
    if (typeof savedScrollPosition === "number") {
      this.scrollPosition.page = savedScrollPosition;
    } else if (typeof savedScrollPosition === "object") {
      this.scrollPosition.edgeless = savedScrollPosition;
    }

    const routeParams$ = view.queryString$<
      ReferenceParams & { refreshKey?: string }
    >(parseDocSearchParams);
    const viewParams$ = LiveData.computed((get) => {
      const params = get(routeParams$);
      // Cloud metadata may arrive after route binding. An absent URL mode
      // follows that metadata; an explicit mode remains authoritative. Never
      // mutate cached route params by writing a provisional Page default.
      return {
        ...params,
        mode:
          params.mode ?? primaryModeToEditorMode(get(this.doc.primaryMode$)),
      };
    });

    const editorParams$ = LiveData.computed((get) => {
      return {
        mode: get(this.mode$),
        ...get(this.selector$),
      };
    });

    // prevent infinite loop
    let updating = false;

    const unsubscribeViewParams = viewParams$.subscribe((params) => {
      if (updating) return;
      updating = true;
      // when view params changed, sync to editor
      try {
        const editorParams = editorParams$.value;
        if (params.mode !== editorParams.mode) {
          this.pendingWorkbenchMode = this.setMode(params.mode)
            ? null
            : params.mode;
        } else {
          this.pendingWorkbenchMode = null;
        }

        const selector = omit(params, ["mode"]);
        if (!isEqual(selector, omit(editorParams, ["mode"]))) {
          this.setSelector(selector);
        }
      } finally {
        updating = false;
      }
    });

    const unsubscribeEditorParams = editorParams$.subscribe((params) => {
      if (updating) return;
      // A route can request Edgeless before the asynchronously opened document
      // has materialized its root. Keep that route authoritative until the
      // editor container is ready to create or resolve the canonical surface.
      if (this.pendingWorkbenchMode === viewParams$.value.mode) return;
      updating = true;
      try {
        // when editor params changed, sync to view
        if (!isEqual(params, viewParams$.value)) {
          const newQueryString: Record<string, string> = {};

          Object.entries(params).forEach(([k, v]) => {
            newQueryString[k] = Array.isArray(v) ? v.join(",") : v;
          });

          view.updateQueryString(newQueryString, { replace: true });
        }
      } finally {
        updating = false;
      }
    });

    // A cold-opened `?mode=edgeless` route can bind before the document's root
    // and surface blocks finish hydrating. Resolve eagerly once the persisted
    // surface is present so Edgeless mounts directly without flashing Page UI;
    // legacy Page-only docs wait for mount after permissions set `readonly`.
    let workbenchBound = true;
    let eagerSurfaceCheckQueued = false;
    const queueEagerEdgelessResolution = () => {
      const pending = this.pendingWorkbenchMode;
      if (pending !== "edgeless" || eagerSurfaceCheckQueued) return;
      eagerSurfaceCheckQueued = true;
      queueMicrotask(() => {
        eagerSurfaceCheckQueued = false;
        if (!workbenchBound || this.pendingWorkbenchMode !== pending) return;
        if (
          this.doc.virgultumDoc.getBlocksByFlavour("myoxus:surface").length >
            0 &&
          this.setMode(pending)
        ) {
          this.pendingWorkbenchMode = null;
        }
      });
    };
    const unsubscribeRootAdded =
      this.doc.virgultumDoc?.slots?.rootAdded?.subscribe(
        queueEagerEdgelessResolution,
      );
    const unsubscribeBlockUpdated =
      this.doc.virgultumDoc?.slots?.blockUpdated?.subscribe((event) => {
        if (
          event.type === "add" &&
          (event.flavour === "myoxus:surface" ||
            event.flavour === "affine:surface")
        ) {
          queueEagerEdgelessResolution();
        }
      });

    return () => {
      workbenchBound = false;
      this.workbenchView = null;
      this.pendingWorkbenchMode = null;
      unsubscribeBlockUpdated?.unsubscribe();
      unsubscribeRootAdded?.unsubscribe();
      unsubscribeEditorParams.unsubscribe();
      unsubscribeViewParams.unsubscribe();
    };
  }

  handleFocusAt(focusAt: {
    key: "blockIds" | "elementIds";
    mode: DocMode;
    id?: string;
    commentId?: string;
  }) {
    const editorContainer = this.editorContainer$.value;
    if (!editorContainer) return;

    const selection = editorContainer.host?.std.selection;
    const { id, key, mode, commentId } = focusAt;

    let finalId = id;
    let finalKey = key;
    let highlight = true;

    // If we have commentId but no blockId, find the block from the comment
    if (commentId && !id && editorContainer.host?.std) {
      const std = editorContainer.host.std;

      // First try to find inline commented texts
      const inlineCommentedSelections = findCommentedTexts(
        std.store,
        commentId,
      );
      if (inlineCommentedSelections.length > 0) {
        const firstSelection = inlineCommentedSelections[0];
        finalId = firstSelection.from.blockId;
        finalKey = "blockIds";
      } else {
        // Then try to find block comments
        const blockCommentedBlocks = findCommentedBlocks(std.store, commentId);
        if (blockCommentedBlocks.length > 0) {
          finalId = blockCommentedBlocks[0].id;
          finalKey = "blockIds";
        } else {
          const commentedElements = findCommentedElements(std.store, commentId);
          if (commentedElements.length > 0) {
            finalId = commentedElements[0].id;
            finalKey = "elementIds";
          }
        }
      }
      // Workaround: clear selection to avoid comment editor flickering
      selection?.clear();

      // highlight comment
      setTimeout(() => {
        this.openCommentThread(commentId);
      }, 0);

      // do not highlight block
      highlight = false;
    }

    if (mode === this.mode$.value && finalId) {
      selection?.setGroup("scene", [
        selection?.create(HighlightSelection, {
          mode,
          [finalKey]: [finalId],
          highlight,
        } as const),
      ]);
    }
  }

  bindEditorContainer(
    editorContainer: MyoxusEditorContainer,
    docTitle?: DocTitle | null,
    scrollViewport?: HTMLElement | null,
  ) {
    if (this.editorContainer$.value) {
      throw new Error("already bound");
    }

    const pendingMode = this.pendingWorkbenchMode;
    if (pendingMode) {
      if (ensureEdgelessSurface(this.doc.virgultumDoc)) {
        // This ready callback still belongs to the Page container rendered
        // before the deferred route mode could be applied. Bind only the
        // replacement Edgeless container so consumers never observe a
        // half-configured editor.
        queueMicrotask(() => {
          if (this.pendingWorkbenchMode !== pendingMode) return;
          this.pendingWorkbenchMode = null;
          this.setMode(pendingMode);
        });
        return () => {};
      }

      // At editor-ready time a failed surface check is terminal (for example a
      // readonly Page-only document), so expose the actual Page mode in the
      // route instead of leaving an impossible Edgeless URL behind.
      this.pendingWorkbenchMode = null;
      this.workbenchView?.updateQueryString(
        { mode: this.mode$.value },
        { replace: true },
      );
    }
    this.editorContainer$.next(editorContainer);
    const unsubs: (() => void)[] = [];

    const gfx = editorContainer.host?.std.get(GfxControllerIdentifier);

    // ----- Scroll Position and Selection -----
    // if we have default scroll position, we should restore it
    if (this.mode$.value === "page" && this.scrollPosition.page !== null) {
      scrollViewport?.scrollTo(0, this.scrollPosition.page);
    } else if (
      this.mode$.value === "edgeless" &&
      this.scrollPosition.edgeless &&
      gfx
    ) {
      gfx.viewport.setViewport(this.scrollPosition.edgeless.zoom, [
        this.scrollPosition.edgeless.centerX,
        this.scrollPosition.edgeless.centerY,
      ]);
    } else {
      // if we don't have default scroll position, we should focus on the title
      const initialFocusAt = this.focusAt$.value;

      if (initialFocusAt === null) {
        const title = docTitle?.querySelector<
          HTMLElement & { inlineEditor: InlineEditor | null }
        >("rich-text");
        // Only focus on the title when it's empty on mobile edition.
        if (BUILD_CONFIG.isMobileEdition) {
          const titleText = this.doc.title$.value;
          if (!titleText?.length) {
            title?.inlineEditor?.focusEnd();
          }
        } else {
          title?.inlineEditor?.focusEnd();
        }
      } else {
        this.handleFocusAt(initialFocusAt);
      }
    }

    // update scroll position when scrollViewport scroll
    const saveScrollPosition = () => {
      if (this.mode$.value === "page" && scrollViewport) {
        this.scrollPosition.page = scrollViewport.scrollTop;
        this.workbenchView?.setScrollPosition(scrollViewport.scrollTop);
      } else if (this.mode$.value === "edgeless" && gfx) {
        const pos = {
          centerX: gfx.viewport.centerX,
          centerY: gfx.viewport.centerY,
          zoom: gfx.viewport.zoom,
        };
        this.scrollPosition.edgeless = pos;
        this.workbenchView?.setScrollPosition(pos);
      }
    };
    scrollViewport?.addEventListener("scroll", saveScrollPosition);
    unsubs.push(() => {
      scrollViewport?.removeEventListener("scroll", saveScrollPosition);
    });
    if (gfx) {
      const subscription =
        gfx.viewport.viewportUpdated.subscribe(saveScrollPosition);
      unsubs.push(subscription.unsubscribe.bind(subscription));
    }

    // update selection when focusAt$ changed
    const subscription = this.focusAt$
      .distinctUntilChanged(
        (a, b) =>
          a?.id === b?.id &&
          a?.key === b?.key &&
          a?.refreshKey === b?.refreshKey,
      )
      .pipe(skip(1))
      .subscribe((anchor) => {
        if (!anchor) return;
        this.handleFocusAt(anchor);
      });
    unsubs.push(subscription.unsubscribe.bind(subscription));

    const checks = this.framework.getOptional(TemplateCheckService);
    if (checks) {
      const subscription = checks.location$.subscribe(async (request) => {
        if (!request || request.result.sourceDocId !== this.doc.id) return;
        if (!request.result.isCurrent()) {
          checks.location$.setValue(null);
          return;
        }
        const { diagnostic } = request;
        // The native renderer can still be completing its view update when a
        // Library result opens the source. Never select a stale snapshot range.
        await editorContainer.updateComplete;
        // A retired render must not consume a newer location request.
        if (checks.location$.value !== request) return;
        if (
          !request.result.isCurrent() ||
          !editorContainer.origin?.isConnected
        ) {
          checks.location$.setValue(null);
          return;
        }
        const isRootTitle = isRootTitleDiagnostic(
          diagnostic,
          this.doc.virgultumDoc?.root?.id,
        );
        const block = isRootTitle
          ? docTitle
          : editorContainer.host?.std.view?.getBlock(diagnostic.blockId);
        await block?.updateComplete;
        if (checks.location$.value !== request) return;
        if (!request.result.isCurrent()) {
          checks.location$.setValue(null);
          return;
        }
        const cell =
          diagnostic.kind === "cell"
            ? Array.from(
                block?.querySelectorAll<HTMLElement>(
                  "[data-row-id][data-column-id]",
                ) ?? [],
              ).find(
                (cell) =>
                  cell.dataset.rowId === diagnostic.rowId &&
                  cell.dataset.columnId === diagnostic.columnId,
              )
            : null;
        const calloutTitle =
          diagnostic.kind === "title" && !isRootTitle
            ? block?.querySelector<HTMLElement>("[data-callout-title]")
            : null;
        const visibleCalloutTitle =
          calloutTitle && !calloutTitle.hidden ? calloutTitle : null;
        const richText =
          diagnostic.kind === "title" && !isRootTitle
            ? visibleCalloutTitle?.querySelector<
                HTMLElement & { inlineEditor?: InlineEditor }
              >("rich-text")
            : (cell ?? block)?.querySelector<
                HTMLElement & { inlineEditor?: InlineEditor }
              >("rich-text");
        const inline = richText?.inlineEditor;
        (visibleCalloutTitle ?? cell ?? richText ?? block)?.scrollIntoView({
          block: "center",
        });
        if (inline) {
          await inline.waitForUpdate();
          if (!request.result.isCurrent() || checks.location$.value !== request)
            return;
          const range = { index: diagnostic.start, length: diagnostic.length };
          // Std only projects paragraph/list selection while its DOM editor
          // is active. Focus/sync first, then publish the same native range.
          inline.syncInlineRange(range);
          inline.setInlineRange(range);
        }
        if (checks.location$.value === request) checks.location$.setValue(null);
      });
      unsubs.push(() => subscription.unsubscribe());
    }

    // ----- Presenting -----
    const std = editorContainer.host?.std;
    const editorMode = std?.get(DocModeProvider)?.getEditorMode();
    if (!editorMode || editorMode !== "edgeless" || !gfx) {
      this.isPresenting$.next(false);
    } else {
      this.isPresenting$.next(
        gfx.tool.currentToolName$.peek() === "frameNavigator",
      );

      const disposable = effect(() => {
        this.isPresenting$.next(
          gfx.tool.currentToolName$.value === "frameNavigator",
        );
      });
      unsubs.push(disposable);
    }

    return () => {
      this.editorContainer$.next(null);
      for (const unsub of unsubs) {
        unsub();
      }
    };
  }

  constructor(
    private readonly docService: DocService,
    private readonly workspaceService: WorkspaceService,
  ) {
    super();

    const leaveEdgelessAfterSurfaceRemoval = () => {
      if (
        this.mode$.value !== "edgeless" ||
        this.doc.virgultumDoc.getBlocksByFlavour("myoxus:surface").length > 0
      ) {
        return;
      }

      // Storage applies an exact server restore as a local Yjs transaction.
      // A snapshot captured before its first Edgeless visit has no Surface;
      // preserve those bytes and leave Edgeless instead of creating content.
      this.setMode("page");
    };
    this.doc.yDoc.on("afterTransaction", leaveEdgelessAfterSurfaceRemoval);
    this.disposables.push(() => {
      this.doc.yDoc.off("afterTransaction", leaveEdgelessAfterSurfaceRemoval);
    });
  }
}
