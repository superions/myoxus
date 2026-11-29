// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { ReferenceElement, SideObject } from "@floating-ui/dom";
import {
  Bound,
  getCommonBound,
  getCommonBoundWithRotation,
} from "@virgultum/core/primitives/gfx";
import type { BlockComponent } from "@virgultum/core/runtime";
import type { GfxController, GfxModel } from "@virgultum/core/runtime/gfx";

export const MERMAID_NOTICE_SELECTOR =
  '[data-myoxus-ui-role="mermaid-editor-notice"]';

const MERMAID_ROLE_PREFIX = "mermaid-";

type SurfaceModelMetadata = GfxModel & {
  props?: Record<string, unknown>;
  yMap?: { get?: (key: string) => unknown };
};

function readSurfaceRole(model: GfxModel): string {
  const candidate = model as SurfaceModelMetadata;
  const raw =
    candidate.yMap?.get?.("mermaidRole") ?? candidate.props?.mermaidRole;
  return raw == null ? "" : String(raw);
}

/**
 * Resolves the owning `myoxus:mermaid` block when every selected canvas element
 * belongs to that composite diagram, so floating chrome anchors above the whole
 * diagram instead of occluding individual chart nodes.
 */
export function resolveMermaidOwnerToolbarReference(
  gfx: GfxController,
  elements: GfxModel[],
): GfxModel[] | null {
  if (
    elements.length === 0 ||
    !elements.every((el) => readSurfaceRole(el).startsWith(MERMAID_ROLE_PREFIX))
  ) {
    return null;
  }

  const mermaidBlocks = gfx.doc.getBlocksByFlavour("myoxus:mermaid") ?? [];
  for (const entry of mermaidBlocks) {
    const owner = entry.model as GfxModel & { childIds?: readonly string[] };
    const ownedIds = new Set(owner.childIds ?? []);
    if (elements.every((el) => ownedIds.has(el.id))) {
      return [owner];
    }
  }
  return null;
}

/**
 * Expands a projected DOMRect upward when an anchored canvas view renders a
 * Mermaid notice banner above its model bounds, preventing toolbar overlap.
 */
export function expandRectForOverlayNotices(
  gfx: GfxController,
  elements: readonly GfxModel[],
  projected: DOMRect,
): DOMRect {
  let minTop = projected.top;
  for (const element of elements) {
    const view = gfx.view.get(element.id);
    if (!(view instanceof HTMLElement)) continue;
    const notice = view.querySelector<HTMLElement>(MERMAID_NOTICE_SELECTOR);
    const noticeRect = notice?.getBoundingClientRect();
    if (noticeRect && noticeRect.height > 0) {
      minTop = Math.min(minTop, noticeRect.top);
    }
  }
  if (minTop === projected.top) return projected;
  return new DOMRect(
    projected.left,
    minTop,
    projected.width,
    projected.bottom - minTop,
  );
}

/** Computes extra handle clearance insets for selected canvas flavours. */
export function resolveSurfaceSideInsets(
  groupedEntries: readonly [string, GfxModel[]][],
  hasLocked: boolean,
): Partial<SideObject> | null {
  if (!hasLocked && groupedEntries.length === 1) {
    const [flavour, items] = groupedEntries[0];
    if (flavour === "myoxus:surface:shape" && items.length === 1) {
      return { top: 26, bottom: -26 };
    }
  }

  const presentFlavours = new Set(groupedEntries.map(([flavour]) => flavour));
  if (presentFlavours.has("myoxus:surface:frame")) {
    return { top: 28 };
  }
  if (presentFlavours.has("myoxus:surface:group")) {
    return { top: 20 };
  }
  return null;
}

export function createRangeReference(range: Range): ReferenceElement {
  return {
    getBoundingClientRect: () => range.getBoundingClientRect(),
    getClientRects: () =>
      Array.from(range.getClientRects()).filter(
        (rect) => Math.round(rect.width) !== 0,
      ),
  };
}

export function createBlocksReference(
  blocks: readonly BlockComponent[],
): ReferenceElement {
  const getClientRects = () =>
    blocks.map((block) => block.getBoundingClientRect());

  return {
    getBoundingClientRect: () => {
      const rects = getClientRects();
      const union = getCommonBound(rects.map(Bound.fromDOMRect));
      if (!union) return rects[0];
      return new DOMRect(union.x, union.y, union.w, union.h);
    },
    getClientRects,
  };
}

export function createSurfaceElementsReference(
  gfx: GfxController,
  elements: GfxModel[],
  readHostOrigin: () => DOMRect,
): ReferenceElement {
  const measure = (): DOMRect => {
    const modelBound = getCommonBoundWithRotation(elements);
    const origin = readHostOrigin();
    const [vx, vy, vw, vh] = gfx.viewport.toViewBound(modelBound).toXYWH();
    const rawRect = new DOMRect(vx + origin.x, vy + origin.y, vw, vh);
    return expandRectForOverlayNotices(gfx, elements, rawRect);
  };

  return {
    getBoundingClientRect: measure,
    getClientRects: () => [measure()],
  };
}
