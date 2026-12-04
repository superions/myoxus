// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { ParagraphBlockModel } from "@virgultum/core/models";
import type { BlockModel, Store } from "@virgultum/core/store";
import { calculateCollapsedSiblings } from "@virgultum/core/utils/collapsed";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import { useEffect, useRef } from "react";

import type { Editor } from "../../../modules/editor";
import {
  type FindMatch,
  FindReplaceService,
  type FindSelectionScope,
} from "../../../modules/find-replace";
import { readPageRange, resolveDomPoint } from "./plain-page-input";
import type { PageLine } from "./plain-page-model";

const HIGHLIGHT_MATCH_NAME = "myoxus-find-match";
const HIGHLIGHT_ACTIVE_NAME = "myoxus-find-active";

export interface PaneHighlightEntry {
  readonly matches: Range[];
  readonly active: Range | null;
}

interface HighlightRegistryLike {
  set(name: string, highlight: unknown): void;
  delete(name: string): void;
}

function getCssHighlights(): HighlightRegistryLike | null {
  if (typeof CSS === "undefined") return null;
  const candidate = (CSS as unknown as { highlights?: HighlightRegistryLike })
    .highlights;
  if (!candidate || typeof candidate.set !== "function") return null;
  if (typeof (globalThis as { Highlight?: unknown }).Highlight !== "function") {
    return null;
  }
  return candidate;
}

/**
 * Coordinates global `CSS.highlights` across multiple mounted panes (Split View,
 * Page + Edgeless Canvas Notes) so no pane overwrites another pane's ranges.
 */
export class PageFindHighlightRegistry {
  private readonly panes = new Map<symbol, PaneHighlightEntry>();

  set(paneId: symbol, entry: PaneHighlightEntry) {
    this.panes.set(paneId, entry);
    this.flush();
  }

  delete(paneId: symbol) {
    if (!this.panes.delete(paneId)) return;
    this.flush();
  }

  get paneCount(): number {
    return this.panes.size;
  }

  private flush() {
    const registry = getCssHighlights();
    if (!registry) return;
    const HighlightCtor = (
      globalThis as unknown as {
        Highlight: new (...ranges: Range[]) => unknown;
      }
    ).Highlight;

    const allMatches: Range[] = [];
    const allActive: Range[] = [];

    for (const entry of this.panes.values()) {
      for (const range of entry.matches) {
        allMatches.push(range);
      }
      if (entry.active) {
        allActive.push(entry.active);
      }
    }

    if (allMatches.length > 0) {
      registry.set(HIGHLIGHT_MATCH_NAME, new HighlightCtor(...allMatches));
    } else {
      registry.delete(HIGHLIGHT_MATCH_NAME);
    }

    if (allActive.length > 0) {
      registry.set(HIGHLIGHT_ACTIVE_NAME, new HighlightCtor(...allActive));
    } else {
      registry.delete(HIGHLIGHT_ACTIVE_NAME);
    }
  }
}

export const pageFindHighlightRegistry = new PageFindHighlightRegistry();

/**
 * Resolve a UTF-16 character offset inside a text container while treating
 * `[data-page-inline-length]` markers by their model run length.
 */
export function resolveOffsetInElement(
  container: HTMLElement,
  offset: number,
): [Node, number] | null {
  let left = Math.max(0, offset);
  const doc = container.ownerDocument;
  const walker = doc.createTreeWalker(
    container,
    NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT,
    {
      acceptNode(node) {
        const el = node instanceof Element ? node : node.parentElement;
        if (
          el?.parentElement?.closest("[data-page-inline-length]") ||
          (node.nodeType === Node.TEXT_NODE &&
            el?.closest("[data-page-inline-length]"))
        ) {
          return NodeFilter.FILTER_REJECT;
        }
        return node.nodeType === Node.TEXT_NODE ||
          el?.hasAttribute("data-page-inline-length")
          ? NodeFilter.FILTER_ACCEPT
          : NodeFilter.FILTER_SKIP;
      },
    },
  );

  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node instanceof HTMLElement) {
      const len = Number(node.dataset.pageInlineLength) || 0;
      if (left <= len) {
        const parent = node.parentNode;
        if (!parent) return null;
        return [
          parent,
          Array.prototype.indexOf.call(parent.childNodes, node) +
            (left > 0 ? 1 : 0),
        ];
      }
      left -= len;
      continue;
    }
    const len = node.textContent?.length ?? 0;
    if (left <= len) return [node, left];
    left -= len;
  }

  return [container, container.childNodes.length];
}

/**
 * Inverse of `resolveOffsetInElement`: measure the UTF-16 model offset of a
 * DOM `(targetNode, targetOffset)` point inside `container`, respecting
 * `[data-page-inline-length]` sentinel chips.
 */
export function measureOffsetInElement(
  container: HTMLElement,
  targetNode: Node,
  targetOffset: number,
): number {
  const doc = container.ownerDocument;
  const walker = doc.createTreeWalker(
    container,
    NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT,
    {
      acceptNode(node) {
        const el = node instanceof Element ? node : node.parentElement;
        if (
          el?.parentElement?.closest("[data-page-inline-length]") ||
          (node.nodeType === Node.TEXT_NODE &&
            el?.closest("[data-page-inline-length]"))
        ) {
          return NodeFilter.FILTER_REJECT;
        }
        return node.nodeType === Node.TEXT_NODE ||
          el?.hasAttribute("data-page-inline-length")
          ? NodeFilter.FILTER_ACCEPT
          : NodeFilter.FILTER_SKIP;
      },
    },
  );

  const boundaryNode =
    targetNode instanceof Element
      ? (targetNode.childNodes[targetOffset] ?? null)
      : null;

  let total = 0;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const len =
      node instanceof HTMLElement
        ? Number(node.dataset.pageInlineLength) || 0
        : (node.textContent?.length ?? 0);

    if (node === targetNode) {
      if (node instanceof HTMLElement) {
        if (targetOffset > 0) total += len;
      } else {
        total += Math.min(Math.max(0, targetOffset), len);
      }
      return total;
    }

    if (targetNode instanceof Element && targetNode.contains(node)) {
      if (
        boundaryNode &&
        (node === boundaryNode ||
          Boolean(
            node.compareDocumentPosition(boundaryNode) &
            Node.DOCUMENT_POSITION_PRECEDING,
          ))
      ) {
        return total;
      }
      total += len;
      continue;
    }

    if (node instanceof HTMLElement && node.contains(targetNode)) {
      return total;
    }

    if (
      node.compareDocumentPosition(targetNode) &
      Node.DOCUMENT_POSITION_FOLLOWING
    ) {
      total += len;
      continue;
    }

    return total;
  }

  return total;
}

function buildRange(
  doc: Document,
  startPoint: [Node, number] | null,
  endPoint: [Node, number] | null,
): Range | null {
  if (!startPoint || !endPoint) return null;
  try {
    const range = doc.createRange();
    range.setStart(startPoint[0], startPoint[1]);
    range.setEnd(endPoint[0], endPoint[1]);
    return range;
  } catch {
    return null;
  }
}

export function locatePageMatchContainer(
  root: HTMLElement,
  match: FindMatch,
): HTMLElement | null {
  const { segment } = match;
  if (segment.targetKind === "page-title") {
    return (
      (segment.blockId
        ? root.querySelector<HTMLElement>(
            `[data-page-text="${CSS.escape(segment.blockId)}"]`,
          )
        : null) ?? root.querySelector<HTMLElement>("[data-page-title]")
    );
  }
  if (segment.targetKind === "page-text" && segment.blockId) {
    return root.querySelector<HTMLElement>(
      `[data-page-text="${CSS.escape(segment.blockId)}"]`,
    );
  }
  if (
    segment.targetKind === "page-table-cell" &&
    segment.blockId &&
    segment.cellKey
  ) {
    return root.querySelector<HTMLElement>(
      `[data-block-id="${CSS.escape(segment.blockId)}"] [data-cell-editor][data-row="${CSS.escape(segment.cellKey.rowId)}"][data-column="${CSS.escape(segment.cellKey.columnId)}"]`,
    );
  }
  if (segment.targetKind === "page-code" && segment.blockId) {
    const paintEl = root.querySelector<HTMLElement>(
      `[data-page-code="${CSS.escape(segment.blockId)}"] [data-code-paint]`,
    );
    if (paintEl && !paintEl.closest("[hidden]")) {
      return paintEl;
    }
    return root.querySelector<HTMLElement>(
      `[data-page-code="${CSS.escape(segment.blockId)}"]`,
    );
  }
  if (segment.targetKind === "page-caption" && segment.blockId) {
    const blockEl = root.querySelector<HTMLElement>(
      `[data-block-id="${CSS.escape(segment.blockId)}"]`,
    );
    return blockEl?.querySelector<HTMLElement>("textarea") ?? blockEl;
  }
  return null;
}

export function createPageMatchRange(
  root: HTMLElement,
  match: FindMatch,
): Range | null {
  const { segment } = match;
  const doc = root.ownerDocument;

  if (segment.targetKind === "page-caption") {
    // Native <textarea> captions cannot be painted with CSS.highlights.
    return null;
  }

  if (
    (segment.targetKind === "page-text" ||
      segment.targetKind === "page-title") &&
    segment.blockId
  ) {
    const startPoint = resolveDomPoint(root, {
      id: segment.blockId,
      offset: match.start,
    });
    const endPoint = resolveDomPoint(root, {
      id: segment.blockId,
      offset: match.end,
    });
    if (startPoint && endPoint) {
      return buildRange(doc, startPoint, endPoint);
    }
  }

  const container = locatePageMatchContainer(root, match);
  if (!container) return null;
  if (
    segment.targetKind === "page-code" &&
    !container.hasAttribute("data-code-paint")
  ) {
    // Code block is in Preview mode (`[data-code-source][hidden]`); fall back
    // to block-level active highlight and scroll rather than painting toolbar text.
    return null;
  }
  const startPoint = resolveOffsetInElement(container, match.start);
  const endPoint = resolveOffsetInElement(container, match.end);
  return buildRange(doc, startPoint, endPoint);
}

function unfoldCalloutAncestors(
  store: Store,
  targetBlockId: string,
  root: HTMLElement | null,
): boolean {
  if (!root) return false;
  const targetModel = store.getBlock(targetBlockId)?.model;
  if (!targetModel) return false;
  let unfolded = false;
  let parent: BlockModel | null = store.getParent(targetModel);
  while (parent) {
    if (parent.flavour === "myoxus:callout") {
      const calloutEl = root.querySelector<HTMLElement>(
        `[data-page-callout="${CSS.escape(parent.id)}"]`,
      );
      if (
        calloutEl?.querySelector(
          ":scope > [data-callout-content] > [data-callout-body][hidden]",
        )
      ) {
        unfolded = true;
        calloutEl.dispatchEvent(new CustomEvent("myoxus:find-expand"));
      }
    }
    parent = store.getParent(parent);
  }
  return unfolded;
}

/**
 * Unfold any collapsed heading, list, or callout hiding `targetBlockId`.
 * Returns `true` when at least one container was unfolded.
 */
export function unfoldAncestorsForBlock(
  store: Store,
  lines: readonly PageLine[],
  targetBlockId: string,
  options: {
    readonly readonly: boolean;
    readonly root: HTMLElement | null;
    readonly onLocalUnfold: (blockId: string) => void;
  },
): boolean {
  let unfolded = false;
  const targetModel = store.getBlock(targetBlockId)?.model;
  if (!targetModel) return false;

  const ancestorIds = new Set<string>([targetBlockId]);
  let parent: BlockModel | null = store.getParent(targetModel);
  while (parent) {
    ancestorIds.add(parent.id);
    if (parent.flavour === "myoxus:list") {
      const collapsed = Boolean(
        (parent.props as { collapsed?: boolean }).collapsed,
      );
      if (collapsed) {
        unfolded = true;
        if (options.readonly || store.readonly) {
          options.onLocalUnfold(parent.id);
        } else {
          store.updateBlock(parent, { collapsed: false });
        }
      }
    }
    parent = store.getParent(parent);
  }

  if (unfoldCalloutAncestors(store, targetBlockId, options.root)) {
    unfolded = true;
  }

  // Check collapsed headings whose collapsed siblings include the target or any ancestor.
  for (const line of lines) {
    if (!line.heading) continue;
    const headingModel = line.model as ParagraphBlockModel;
    if (!headingModel.props.collapsed) continue;
    const collapsedSiblings = calculateCollapsedSiblings(headingModel);
    const hidesTarget = collapsedSiblings.some((sibling) =>
      ancestorIds.has(sibling.id),
    );
    if (!hidesTarget) continue;

    unfolded = true;
    if (options.readonly || store.readonly) {
      options.onLocalUnfold(headingModel.id);
    } else {
      store.updateBlock(headingModel, { collapsed: false });
    }
  }

  return unfolded;
}

export function readPageSelectionScope(
  root: HTMLElement,
  lines: readonly PageLine[],
  editor?: Editor,
): FindSelectionScope | null {
  // Check precise intra-block text selection first; `editor.selectedPageBlocks()`
  // also reports the owning block for a single-paragraph substring selection and
  // would otherwise coarsen it to the entire block.
  const pageRange = readPageRange(root);
  if (pageRange) {
    const { anchor, focus } = pageRange;
    if (anchor.id === focus.id) {
      if (anchor.offset !== focus.offset) {
        return {
          pageTextRange: {
            blockId: anchor.id,
            start: Math.min(anchor.offset, focus.offset),
            end: Math.max(anchor.offset, focus.offset),
          },
        };
      }
    } else {
      const selectedBlocks = editor?.selectedPageBlocks() ?? [];
      if (selectedBlocks.length > 0) {
        return { pageBlockIds: new Set(selectedBlocks) };
      }
      const aIdx = lines.findIndex((line) => line.model.id === anchor.id);
      const bIdx = lines.findIndex((line) => line.model.id === focus.id);
      if (aIdx >= 0 && bIdx >= 0) {
        const ids = new Set(
          lines
            .slice(Math.min(aIdx, bIdx), Math.max(aIdx, bIdx) + 1)
            .map((line) => line.model.id),
        );
        if (ids.size > 0) {
          return { pageBlockIds: ids };
        }
      }
    }
  }

  // Table cell text selection fallback.
  const sel = root.ownerDocument.getSelection();
  if (sel && sel.rangeCount > 0 && !sel.isCollapsed && sel.anchorNode) {
    const cellEl = (
      sel.anchorNode instanceof Element
        ? sel.anchorNode
        : sel.anchorNode.parentElement
    )?.closest<HTMLElement>("[data-cell-editor][data-row][data-column]");
    if (cellEl && root.contains(cellEl) && cellEl.contains(sel.focusNode)) {
      const tableEl = cellEl.closest<HTMLElement>("[data-block-id]");
      const tableId = tableEl?.dataset.blockId;
      const rowId = cellEl.dataset.row;
      const columnId = cellEl.dataset.column;
      if (tableId && rowId && columnId) {
        const range = sel.getRangeAt(0);
        const start = measureOffsetInElement(
          cellEl,
          range.startContainer,
          range.startOffset,
        );
        const end = measureOffsetInElement(
          cellEl,
          range.endContainer,
          range.endOffset,
        );
        if (end > start) {
          return {
            pageTextRange: {
              blockId: tableId,
              cellKey: { rowId, columnId },
              start,
              end,
            },
          };
        }
      }
    }
  }

  const activeEl = root.ownerDocument.activeElement;
  if (
    activeEl instanceof Element &&
    activeEl.closest('[data-testid="find-replace-panel"]')
  ) {
    // Keep the cached selection scope captured before focus moved into the
    // Find & Replace panel so `editor.selectedPageBlocks()` never downgrades a
    // precise intra-block `pageTextRange` to a whole-block selection.
    return null;
  }

  const selectedBlocks = editor?.selectedPageBlocks() ?? [];
  if (selectedBlocks.length > 0) {
    return { pageBlockIds: new Set(selectedBlocks) };
  }

  return null;
}

export function paintPageFindHighlights(
  root: HTMLElement,
  paneId: symbol,
  matches: readonly FindMatch[],
  activeIndex: number,
  markedElements: Set<HTMLElement>,
  registry: PageFindHighlightRegistry = pageFindHighlightRegistry,
): { activeRange: Range | null; activeElement: HTMLElement | null } {
  // Always clear previously marked caption/fallback attributes first.
  for (const el of markedElements) {
    el.removeAttribute("data-find-caption-match");
    el.removeAttribute("data-find-active-block");
  }
  markedElements.clear();

  if (matches.length === 0) {
    registry.delete(paneId);
    return { activeRange: null, activeElement: null };
  }

  const hasCssHighlights = getCssHighlights() !== null;
  const ranges: Range[] = [];
  let activeRange: Range | null = null;
  let activeElement: HTMLElement | null = null;

  for (let i = 0; i < matches.length; i += 1) {
    const match = matches[i]!;
    const isActive = i === activeIndex;

    if (match.segment.targetKind === "page-caption") {
      const el = locatePageMatchContainer(root, match);
      if (el) {
        el.setAttribute("data-find-caption-match", "true");
        markedElements.add(el);
        if (isActive) {
          el.setAttribute("data-find-active-block", "true");
          activeElement = el;
        }
      }
      continue;
    }

    const range = createPageMatchRange(root, match);
    if (range) {
      if (isActive) {
        activeRange = range;
      } else {
        ranges.push(range);
      }
    }

    if (isActive) {
      const container = locatePageMatchContainer(root, match);
      activeElement = container;
      if ((!hasCssHighlights || !range) && container) {
        container.setAttribute("data-find-active-block", "true");
        markedElements.add(container);
      }
    }
  }

  registry.set(paneId, { matches: ranges, active: activeRange });
  return { activeRange, activeElement };
}

export function clearPageFindHighlights(
  paneId: symbol,
  markedElements: Set<HTMLElement>,
  registry: PageFindHighlightRegistry = pageFindHighlightRegistry,
) {
  for (const el of markedElements) {
    el.removeAttribute("data-find-caption-match");
    el.removeAttribute("data-find-active-block");
  }
  markedElements.clear();
  registry.delete(paneId);
}

/**
 * Connects `VirgultumPageEditor` to the document's `EditorScope`-owned
 * `FindReplaceService` for non-CRDT highlighting, auto-unfolding, scroll-to-match,
 * and selection-scope extraction.
 */
export function usePageFindHighlight(params: {
  readonly store: Store;
  readonly rootRef: React.RefObject<HTMLDivElement | null>;
  readonly lines: readonly PageLine[];
  readonly readonly: boolean;
  readonly editor?: Editor;
  readonly isComposing: () => boolean;
  readonly onLocalUnfold: (blockId: string) => void;
  readonly epoch: number;
}) {
  const findReplace = useServiceOptional(FindReplaceService);
  const active = useLiveData(findReplace?.active$);
  const query = useLiveData(findReplace?.query$);
  const matches = useLiveData(findReplace?.matches$);
  const activeIndex = useLiveData(findReplace?.activeIndex$);
  const jumpSequence = useLiveData(findReplace?.jumpSequence$);

  const paneIdRef = useRef<symbol>(Symbol("page-find-pane"));
  const markedRef = useRef<Set<HTMLElement>>(new Set());
  const latestRef = useRef({
    lines: params.lines,
    readonly: params.readonly,
    isComposing: params.isComposing,
    onLocalUnfold: params.onLocalUnfold,
    matches: matches ?? [],
    activeIndex: activeIndex ?? -1,
    active: Boolean(active),
    query: query ?? "",
  });
  latestRef.current = {
    lines: params.lines,
    readonly: params.readonly,
    isComposing: params.isComposing,
    onLocalUnfold: params.onLocalUnfold,
    matches: matches ?? [],
    activeIndex: activeIndex ?? -1,
    active: Boolean(active),
    query: query ?? "",
  };

  // Register Page selection scope provider and push selection updates while active.
  useEffect(() => {
    if (!findReplace) return;
    const unregister = findReplace.registerSelectionScopeProvider(
      "page",
      () => {
        const root = params.rootRef.current;
        if (!root) return null;
        return readPageSelectionScope(
          root,
          latestRef.current.lines,
          params.editor,
        );
      },
    );
    return unregister;
  }, [findReplace, params.editor, params.rootRef]);

  useEffect(() => {
    if (!findReplace || !active) return;
    const onSelectionChange = () => {
      const root = params.rootRef.current;
      if (!root) return;
      // Preserve the editor's cached selection scope when focus/selection moves
      // into the Find & Replace panel (e.g. typing a query or clicking
      // "Only in selection").
      const activeEl = document.activeElement;
      if (
        activeEl instanceof Element &&
        activeEl.closest('[data-testid="find-replace-panel"]')
      ) {
        return;
      }
      const sel = document.getSelection();
      const anchorEl =
        sel?.anchorNode instanceof Element
          ? sel.anchorNode
          : sel?.anchorNode?.parentElement;
      if (anchorEl?.closest('[data-testid="find-replace-panel"]')) {
        return;
      }
      findReplace.notifySelectionChanged(
        readPageSelectionScope(root, latestRef.current.lines, params.editor),
      );
    };
    onSelectionChange();
    document.addEventListener("selectionchange", onSelectionChange);
    return () => {
      document.removeEventListener("selectionchange", onSelectionChange);
    };
  }, [findReplace, active, params.editor, params.rootRef]);

  // Paint / clear CSS.highlights (skipping active IME composition and repainting on compositionend).
  useEffect(() => {
    const paneId = paneIdRef.current;
    const marked = markedRef.current;
    const root = params.rootRef.current;

    if (!findReplace || !active || !query || !root) {
      clearPageFindHighlights(paneId, marked);
      return;
    }

    const paint = () => {
      if (latestRef.current.isComposing()) return;
      if (!latestRef.current.active || !latestRef.current.query) {
        clearPageFindHighlights(paneId, marked);
        return;
      }
      paintPageFindHighlights(
        root,
        paneId,
        latestRef.current.matches,
        latestRef.current.activeIndex,
        marked,
      );
    };

    paint();
    root.addEventListener("compositionend", paint);
    return () => {
      root.removeEventListener("compositionend", paint);
    };
  }, [
    findReplace,
    active,
    query,
    matches,
    activeIndex,
    params.epoch,
    params.lines,
    params.rootRef,
  ]);

  // Guaranteed cleanup on unmount.
  useEffect(() => {
    const paneId = paneIdRef.current;
    const marked = markedRef.current;
    return () => {
      clearPageFindHighlights(paneId, marked);
    };
  }, []);

  // Auto-unfold collapsed ancestors & scroll active match into view on jump.
  useEffect(() => {
    if (!findReplace || !active || !jumpSequence) return;
    const root = params.rootRef.current;
    const currentMatches = latestRef.current.matches;
    const currentIndex = latestRef.current.activeIndex;
    const activeMatch =
      currentIndex >= 0 ? (currentMatches[currentIndex] ?? null) : null;
    if (!root || !activeMatch) return;

    const targetBlockId = activeMatch.segment.blockId;
    const unfolded = targetBlockId
      ? unfoldAncestorsForBlock(
          params.store,
          latestRef.current.lines,
          targetBlockId,
          {
            readonly: latestRef.current.readonly,
            root,
            onLocalUnfold: latestRef.current.onLocalUnfold,
          },
        )
      : false;

    let rafId: number | null = null;
    let rafFollowupId: number | null = null;
    const scrollTarget = () => {
      const { activeRange, activeElement } = paintPageFindHighlights(
        root,
        paneIdRef.current,
        latestRef.current.matches,
        latestRef.current.activeIndex,
        markedRef.current,
      );
      const scrollEl =
        activeElement ??
        (activeRange?.startContainer instanceof Element
          ? activeRange.startContainer
          : activeRange?.startContainer.parentElement) ??
        (targetBlockId
          ? root.querySelector<HTMLElement>(
              `[data-block-id="${CSS.escape(targetBlockId)}"]`,
            )
          : null);
      scrollEl?.scrollIntoView({ block: "center" });
    };

    if (unfolded) {
      rafId = requestAnimationFrame(() => {
        // A foldable callout nested inside a collapsed heading/list only mounts
        // after the outer container unfolds; expand it before scrolling.
        if (
          targetBlockId &&
          unfoldCalloutAncestors(params.store, targetBlockId, root)
        ) {
          rafFollowupId = requestAnimationFrame(scrollTarget);
          return;
        }
        scrollTarget();
      });
    } else {
      scrollTarget();
    }

    return () => {
      if (rafId !== null) cancelAnimationFrame(rafId);
      if (rafFollowupId !== null) cancelAnimationFrame(rafFollowupId);
    };
  }, [findReplace, active, jumpSequence, params.store, params.rootRef]);
}
