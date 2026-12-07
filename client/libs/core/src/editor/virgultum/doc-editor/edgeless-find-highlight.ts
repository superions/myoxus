// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useLiveData, useServiceOptional } from "@myoxus/infra";
import type { InlineEditor } from "@virgultum/core/runtime/inline";
import { EdgelessFrameManagerIdentifier } from "@virgultum/editor/blocks/frame";
import { OverlayIdentifier } from "@virgultum/editor/blocks/surface";
import type {
  SearchHighlightItem,
  SearchHighlightOverlay,
} from "@virgultum/editor/gfx/text";
import { Bound, deserializeXYWH } from "@virgultum/editor/global/gfx";
import type {
  ConnectorElementModel,
  DocMode,
  FrameBlockModel,
} from "@virgultum/editor/model";
import type { BlockStdScope, EditorHost } from "@virgultum/editor/std";
import {
  type GfxController,
  GfxControllerIdentifier,
  type GfxModel,
} from "@virgultum/editor/std/gfx";
import { useEffect, useRef } from "react";

import {
  type FindMatch,
  FindReplaceService,
  type FindSelectionScope,
} from "../../../modules/find-replace";
import {
  type PageFindHighlightRegistry,
  pageFindHighlightRegistry,
} from "./page-find-highlight";

const JUMP_PADDING: [number, number, number, number] = [20, 20, 100, 20];
const JUMP_MIN_ZOOM = 0.4;
const JUMP_MAX_ZOOM = 1.5;

export interface ResolvedEdgelessTarget {
  readonly overlayBound: Bound;
  readonly jumpBound: Bound;
  readonly rotate: number;
}

function parseXywhToBound(xywh: string | undefined): Bound | null {
  if (!xywh) return null;
  try {
    return Bound.fromXYWH(
      deserializeXYWH(xywh as `[${number},${number},${number},${number}]`),
    );
  } catch {
    return null;
  }
}

/**
 * Compute both the overlay highlight rect and the camera jump bound for an
 * Edgeless match, reusing `toModelCoordFromClientCoord` for child blocks inside
 * a mounted Canvas Note (matching `scroll-anchoring.ts`).
 */
export function resolveEdgelessMatchTarget(
  match: FindMatch,
  gfx: GfxController,
  std: BlockStdScope,
): ResolvedEdgelessTarget | null {
  const { segment } = match;

  if (
    segment.targetKind === "edgeless-element-text" ||
    segment.targetKind === "edgeless-group-title"
  ) {
    const el = segment.elementId
      ? gfx.getElementById<GfxModel>(segment.elementId)
      : null;
    if (!el) {
      const fallback = parseXywhToBound(segment.xywh);
      return fallback
        ? { overlayBound: fallback, jumpBound: fallback, rotate: 0 }
        : null;
    }

    if (segment.targetKind === "edgeless-group-title") {
      const external = parseXywhToBound(
        (el as { externalXYWH?: string }).externalXYWH,
      );
      if (external) {
        return {
          overlayBound: external,
          jumpBound: external,
          rotate: el.rotate ?? 0,
        };
      }
      const base = el.elementBound;
      const zoom = gfx.viewport.zoom || 1;
      const titleHeight = 24 / zoom;
      const titleGap = 4 / zoom;
      const titleBound = new Bound(
        base.x,
        base.y - titleHeight - titleGap,
        Math.min(Math.max(base.w, 120 / zoom), 260 / zoom),
        titleHeight,
      );
      return {
        overlayBound: titleBound,
        jumpBound: titleBound,
        rotate: el.rotate ?? 0,
      };
    }

    const connector = el as unknown as Partial<ConnectorElementModel>;
    if (
      "type" in el &&
      el.type === "connector" &&
      Array.isArray(connector.labelXYWH) &&
      connector.labelXYWH.length === 4
    ) {
      const labelBound = Bound.fromXYWH(connector.labelXYWH);
      return {
        overlayBound: labelBound,
        jumpBound: labelBound,
        rotate: 0,
      };
    }

    const bound = el.elementBound;
    return {
      overlayBound: bound,
      jumpBound: bound,
      rotate: el.rotate ?? 0,
    };
  }

  if (segment.targetKind === "edgeless-frame-title") {
    const frame = segment.blockId
      ? gfx.getElementById<GfxModel>(segment.blockId)
      : null;
    const external = parseXywhToBound(
      (frame as Partial<FrameBlockModel> | null)?.externalXYWH,
    );
    if (external) {
      return {
        overlayBound: external,
        jumpBound: external,
        rotate: frame?.rotate ?? 0,
      };
    }
    const base = frame?.elementBound ?? parseXywhToBound(segment.xywh);
    if (!base) return null;
    const zoom = gfx.viewport.zoom || 1;
    const titleHeight = 26 / zoom;
    const titleGap = 6 / zoom;
    const titleBound = new Bound(
      base.x,
      base.y - titleHeight - titleGap,
      Math.min(Math.max(base.w, 160 / zoom), 280 / zoom),
      titleHeight,
    );
    return {
      overlayBound: titleBound,
      jumpBound: titleBound,
      rotate: frame?.rotate ?? 0,
    };
  }

  // Canvas Note child block, EdgelessText child block, or Note block caption.
  if (segment.blockId) {
    const blockView = std.view.getBlock(segment.blockId);
    let noteView = segment.noteId ? std.view.getBlock(segment.noteId) : null;
    if (!noteView && blockView) {
      let ancestor = blockView.parentComponent;
      while (ancestor) {
        if (ancestor.flavour === "myoxus:note") {
          noteView = ancestor;
          break;
        }
        ancestor = ancestor.parentComponent;
      }
    }
    if (blockView && noteView) {
      const cellEl =
        segment.cellKey && typeof blockView.querySelector === "function"
          ? blockView.querySelector<HTMLElement>(
              `[data-row-id="${CSS.escape(segment.cellKey.rowId)}"][data-column-id="${CSS.escape(segment.cellKey.columnId)}"]`,
            )
          : null;
      const parentRect = noteView.getBoundingClientRect();
      const targetRect = (cellEl ?? blockView).getBoundingClientRect();
      if (targetRect.width > 0 && targetRect.height > 0) {
        const [mx, my] = gfx.viewport.toModelCoordFromClientCoord([
          cellEl ? targetRect.left : parentRect.left,
          targetRect.top,
        ]);
        const zoom = gfx.viewport.zoom || 1;
        const bound = new Bound(
          mx,
          my,
          (cellEl ? targetRect.width : parentRect.width) / zoom,
          targetRect.height / zoom,
        );
        return { overlayBound: bound, jumpBound: bound, rotate: 0 };
      }
    }
  }

  const containerId = segment.noteId ?? segment.blockId;
  const container = containerId
    ? gfx.getElementById<GfxModel>(containerId)
    : null;
  const bound = container?.elementBound ?? parseXywhToBound(segment.xywh);
  if (!bound) return null;
  return {
    overlayBound: bound,
    jumpBound: bound,
    rotate: container?.rotate ?? 0,
  };
}

/**
 * Compute and apply a readable viewport jump to `bound` using Virgultum's
 * `getFitToScreenData` with clamped zoom so small labels stay legible without
 * extreme over-zoom.
 */
export function jumpEdgelessViewportToBound(
  bound: Bound,
  viewport: Pick<
    GfxController["viewport"],
    "getFitToScreenData" | "setViewport"
  >,
): { zoom: number; centerX: number; centerY: number } {
  const fit = viewport.getFitToScreenData(bound, JUMP_PADDING, JUMP_MAX_ZOOM);
  const zoom = Math.min(JUMP_MAX_ZOOM, Math.max(JUMP_MIN_ZOOM, fit.zoom));
  viewport.setViewport(zoom, [fit.centerX, fit.centerY], true);
  return { zoom, centerX: fit.centerX, centerY: fit.centerY };
}

/**
 * Extract selected Edgeless element/block IDs, reusing `EdgelessFrameManager`
 * to expand any selected Frame to its contained elements and Notes.
 */
export function readEdgelessSelectionScope(
  gfx: GfxController,
  std: BlockStdScope,
): FindSelectionScope | null {
  const selected = gfx.selection.selectedElements;
  if (!selected || selected.length === 0) return null;

  const ids = new Set<string>();
  const frameManager = std.getOptional(EdgelessFrameManagerIdentifier);

  const addModel = (model: GfxModel) => {
    ids.add(model.id);
    if (
      "flavour" in model &&
      model.flavour === "myoxus:frame" &&
      frameManager
    ) {
      const frame = model as unknown as FrameBlockModel;
      for (const child of frameManager.resolveFrameContents(frame, {
        recursive: true,
      })) {
        ids.add(child.id);
      }
    }
  };

  for (const el of selected) {
    addModel(el);
  }

  return ids.size > 0 ? { edgelessIds: ids } : null;
}

function getInlineEditorForBlock(
  std: BlockStdScope,
  blockId: string,
  cellKey?: { readonly rowId: string; readonly columnId: string },
): InlineEditor | null {
  const blockView = std.view.getBlock(blockId);
  if (!blockView) return null;
  if (cellKey) {
    if (typeof blockView.querySelector !== "function") return null;
    const cellEl = blockView.querySelector<HTMLElement>(
      `[data-row-id="${CSS.escape(cellKey.rowId)}"][data-column-id="${CSS.escape(cellKey.columnId)}"]`,
    );
    const cellRichText = cellEl?.querySelector<
      HTMLElement & { inlineEditor?: InlineEditor | null }
    >("rich-text");
    return cellRichText?.inlineEditor ?? null;
  }
  const direct = (
    blockView as unknown as { inlineEditor?: InlineEditor | null }
  ).inlineEditor;
  if (direct) return direct;
  if (typeof blockView.querySelector !== "function") return null;
  const richText = blockView.querySelector<
    HTMLElement & { inlineEditor?: InlineEditor | null }
  >("rich-text");
  return richText?.inlineEditor ?? null;
}

function locateEdgelessCaptionElement(
  std: BlockStdScope,
  blockId: string,
): HTMLElement | null {
  const blockView = std.view.getBlock(blockId);
  if (!blockView) return null;
  if (typeof blockView.querySelector === "function") {
    const textarea = blockView.querySelector<HTMLElement>("textarea");
    if (textarea) return textarea;
  }
  return blockView instanceof HTMLElement ? blockView : null;
}

function createFrameTitleDomRange(
  std: BlockStdScope,
  blockId: string,
  rawText: string,
  start: number,
  end: number,
): { readonly element: HTMLElement; readonly range: Range } | null {
  const blockView = std.view.getBlock(blockId);
  if (!blockView || typeof blockView.querySelector !== "function") return null;
  const titleEl = blockView.querySelector<HTMLElement>("myoxus-frame-title");
  if (!titleEl) return null;
  const container: ParentNode = titleEl.shadowRoot ?? titleEl;
  let textNode: Text | null = null;
  for (const child of Array.from(container.childNodes)) {
    if (
      child.nodeType === Node.TEXT_NODE &&
      (child.textContent?.length ?? 0) > 0
    ) {
      textNode = child as Text;
      break;
    }
  }
  if (!textNode) return null;
  const trimOffset = rawText.length - rawText.trimStart().length;
  const maxLen = textNode.data.length;
  const localStart = Math.max(0, Math.min(maxLen, start - trimOffset));
  const localEnd = Math.max(localStart, Math.min(maxLen, end - trimOffset));
  if (localEnd <= localStart) return null;
  const doc = titleEl.ownerDocument ?? document;
  const range = doc.createRange();
  range.setStart(textNode, localStart);
  range.setEnd(textNode, localEnd);
  return { element: titleEl, range };
}

function clearMarkedElements(markedElements: Set<HTMLElement> | undefined) {
  if (!markedElements) return;
  for (const el of markedElements) {
    el.removeAttribute("data-find-caption-match");
    el.removeAttribute("data-find-active-block");
  }
  markedElements.clear();
}

export function paintEdgelessFindHighlights(params: {
  readonly matches: readonly FindMatch[];
  readonly activeIndex: number;
  readonly gfx: GfxController;
  readonly std: BlockStdScope;
  readonly paneId: symbol;
  readonly markedElements?: Set<HTMLElement>;
  readonly registry?: PageFindHighlightRegistry;
}): void {
  const {
    matches,
    activeIndex,
    gfx,
    std,
    paneId,
    markedElements,
    registry = pageFindHighlightRegistry,
  } = params;

  clearMarkedElements(markedElements);

  const overlay = std.getOptional(
    OverlayIdentifier("search-highlight"),
  ) as SearchHighlightOverlay | null;

  if (matches.length === 0) {
    overlay?.clear();
    registry.delete(paneId);
    return;
  }

  // Deduplicate canvas overlay items by element/block key, preferring active=true.
  const overlayByKey = new Map<string, SearchHighlightItem>();
  const domRanges: Range[] = [];
  let activeDomRange: Range | null = null;

  for (let i = 0; i < matches.length; i += 1) {
    const match = matches[i]!;
    const isActive = i === activeIndex;
    const { segment } = match;

    if (segment.targetKind === "edgeless-frame-title" && segment.blockId) {
      const frameTitleMatch = createFrameTitleDomRange(
        std,
        segment.blockId,
        segment.getText(),
        match.start,
        match.end,
      );
      if (frameTitleMatch) {
        if (isActive) {
          activeDomRange = frameTitleMatch.range;
          frameTitleMatch.element.setAttribute(
            "data-find-active-block",
            "true",
          );
          markedElements?.add(frameTitleMatch.element);
        } else {
          domRanges.push(frameTitleMatch.range);
        }
        continue;
      }
    }

    if (segment.targetKind === "page-caption" && segment.blockId) {
      const captionEl = locateEdgelessCaptionElement(std, segment.blockId);
      if (captionEl) {
        captionEl.setAttribute("data-find-caption-match", "true");
        markedElements?.add(captionEl);
        if (isActive) {
          captionEl.setAttribute("data-find-active-block", "true");
        }
        continue;
      }
    }

    if (
      (segment.targetKind === "edgeless-note-block" ||
        segment.targetKind === "edgeless-text") &&
      segment.storage === "ytext" &&
      segment.blockId
    ) {
      const inlineEditor = getInlineEditorForBlock(
        std,
        segment.blockId,
        segment.cellKey,
      );
      const domRange = inlineEditor?.toDomRange({
        index: match.start,
        length: match.end - match.start,
      });
      if (domRange) {
        if (isActive) {
          activeDomRange = domRange;
        } else {
          domRanges.push(domRange);
        }
        continue;
      }
    }

    const target = resolveEdgelessMatchTarget(match, gfx, std);
    if (!target) continue;
    const key = segment.elementId ?? segment.blockId ?? segment.id;
    const existing = overlayByKey.get(key);
    if (!existing || isActive) {
      overlayByKey.set(key, {
        bound: target.overlayBound,
        rotate: target.rotate,
        active: isActive,
      });
    }
  }

  if (overlay) {
    const items = Array.from(overlayByKey.values());
    if (items.length > 0) {
      overlay.setHighlights(items);
    } else {
      overlay.clear();
    }
  }

  if (domRanges.length > 0 || activeDomRange) {
    registry.set(paneId, { matches: domRanges, active: activeDomRange });
  } else {
    registry.delete(paneId);
  }
}

export function clearEdgelessFindHighlights(
  std: BlockStdScope | null | undefined,
  paneId: symbol,
  registry: PageFindHighlightRegistry = pageFindHighlightRegistry,
  markedElements?: Set<HTMLElement>,
): void {
  clearMarkedElements(markedElements);
  const overlay = std?.getOptional(
    OverlayIdentifier("search-highlight"),
  ) as SearchHighlightOverlay | null;
  overlay?.clear();
  registry.delete(paneId);
}

/**
 * Connects `VirgultumEditorImpl` (Edgeless mode, both writable and readonly) to
 * `FindReplaceService` for canvas `SearchHighlightOverlay`, Canvas Note DOM
 * highlights, viewport jump, and Frame-aware selection scope.
 */
export function useEdgelessFindHighlight(params: {
  readonly hostRef: React.RefObject<EditorHost | null>;
  readonly mode: DocMode;
  readonly readyEpoch: number;
}) {
  const findReplace = useServiceOptional(FindReplaceService);
  const active = useLiveData(findReplace?.active$);
  const query = useLiveData(findReplace?.query$);
  const matches = useLiveData(findReplace?.matches$);
  const activeIndex = useLiveData(findReplace?.activeIndex$);
  const jumpSequence = useLiveData(findReplace?.jumpSequence$);

  const paneIdRef = useRef<symbol>(Symbol("edgeless-find-pane"));
  const markedRef = useRef<Set<HTMLElement>>(new Set());
  const latestRef = useRef({
    matches: matches ?? [],
    activeIndex: activeIndex ?? -1,
  });
  latestRef.current = {
    matches: matches ?? [],
    activeIndex: activeIndex ?? -1,
  };

  // Register Edgeless selection scope provider and push selection updates while active.
  useEffect(() => {
    if (!findReplace || params.mode !== "edgeless") return;
    const std = params.hostRef.current?.std;
    if (!std) return;
    const gfx = std.getOptional(GfxControllerIdentifier);
    if (!gfx) return;

    const unregister = findReplace.registerSelectionScopeProvider(
      "edgeless",
      () => readEdgelessSelectionScope(gfx, std),
    );
    return unregister;
  }, [findReplace, params.hostRef, params.mode, params.readyEpoch]);

  useEffect(() => {
    if (!findReplace || !active || params.mode !== "edgeless") return;
    const std = params.hostRef.current?.std;
    const gfx = std?.getOptional(GfxControllerIdentifier);
    if (!std || !gfx) return;

    const pushSelection = () => {
      findReplace.notifySelectionChanged(readEdgelessSelectionScope(gfx, std));
    };
    pushSelection();
    const sub = gfx.selection.slots.updated.subscribe(pushSelection);
    return () => {
      sub.unsubscribe();
    };
  }, [findReplace, active, params.hostRef, params.mode, params.readyEpoch]);

  // Paint / clear canvas overlay + Canvas Note DOM highlights.
  useEffect(() => {
    const paneId = paneIdRef.current;
    const marked = markedRef.current;
    const std = params.hostRef.current?.std;
    if (
      !findReplace ||
      !active ||
      !query ||
      params.mode !== "edgeless" ||
      !std
    ) {
      clearEdgelessFindHighlights(std, paneId, undefined, marked);
      return;
    }
    const gfx = std.getOptional(GfxControllerIdentifier);
    if (!gfx) {
      clearEdgelessFindHighlights(std, paneId, undefined, marked);
      return;
    }

    paintEdgelessFindHighlights({
      matches: matches ?? [],
      activeIndex: activeIndex ?? -1,
      gfx,
      std,
      paneId,
      markedElements: marked,
    });
  }, [
    findReplace,
    active,
    query,
    matches,
    activeIndex,
    params.hostRef,
    params.mode,
    params.readyEpoch,
  ]);

  // Unconditional cleanup on unmount or mode change.
  useEffect(() => {
    const paneId = paneIdRef.current;
    const marked = markedRef.current;
    const hostRef = params.hostRef;
    return () => {
      clearEdgelessFindHighlights(
        hostRef.current?.std,
        paneId,
        undefined,
        marked,
      );
    };
  }, [params.hostRef, params.mode]);

  // Camera jump to active match on jumpSequence$.
  useEffect(() => {
    if (
      !findReplace ||
      !active ||
      !jumpSequence ||
      params.mode !== "edgeless"
    ) {
      return;
    }
    const std = params.hostRef.current?.std;
    const gfx = std?.getOptional(GfxControllerIdentifier);
    if (!std || !gfx) return;

    const currentMatches = latestRef.current.matches;
    const currentIndex = latestRef.current.activeIndex;
    const activeMatch =
      currentIndex >= 0 ? (currentMatches[currentIndex] ?? null) : null;
    if (!activeMatch) return;

    const target = resolveEdgelessMatchTarget(activeMatch, gfx, std);
    if (!target) return;
    jumpEdgelessViewportToBound(target.jumpBound, gfx.viewport);
  }, [
    findReplace,
    active,
    jumpSequence,
    params.hostRef,
    params.mode,
    params.readyEpoch,
  ]);
}
