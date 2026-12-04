// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { EdgelessFrameManagerIdentifier } from "@virgultum/editor/blocks/frame";
import { Bound } from "@virgultum/editor/global/gfx";
import type { BlockStdScope } from "@virgultum/editor/std";
import type { GfxController } from "@virgultum/editor/std/gfx";
import { describe, expect, it, vi } from "vitest";

import type { FindMatch } from "../../../modules/find-replace";
import {
  clearEdgelessFindHighlights,
  jumpEdgelessViewportToBound,
  paintEdgelessFindHighlights,
  readEdgelessSelectionScope,
  resolveEdgelessMatchTarget,
} from "./edgeless-find-highlight";
import { PageFindHighlightRegistry } from "./page-find-highlight";

describe("edgeless-find-highlight", () => {
  it("clamps viewport jump zoom cleanly and delegates to getFitToScreenData + setViewport", () => {
    const setViewport = vi.fn();
    const getFitToScreenData = vi.fn(() => ({
      zoom: 4.2,
      centerX: 150,
      centerY: 220,
    }));

    const bound = new Bound(100, 200, 100, 40);
    const clampedHigh = jumpEdgelessViewportToBound(bound, {
      getFitToScreenData,
      setViewport,
    });
    expect(getFitToScreenData).toHaveBeenCalledWith(
      bound,
      [20, 20, 100, 20],
      1.5,
    );
    expect(clampedHigh).toEqual({ zoom: 1.5, centerX: 150, centerY: 220 });
    expect(setViewport).toHaveBeenCalledWith(1.5, [150, 220], true);

    getFitToScreenData.mockReturnValueOnce({
      zoom: 0.1,
      centerX: 0,
      centerY: 0,
    });
    const clampedLow = jumpEdgelessViewportToBound(bound, {
      getFitToScreenData,
      setViewport,
    });
    expect(clampedLow.zoom).toBe(0.4);
  });

  it("expands selected Frames via EdgelessFrameManagerIdentifier without duplicating containment geometry", () => {
    const frameModel = { id: "frame-1", flavour: "myoxus:frame" };
    const shapeModel = { id: "shape-1", type: "shape" };
    const noteModel = { id: "note-1", flavour: "myoxus:note" };

    const frameManager = {
      getElementsInFrameBound: vi.fn(() => [shapeModel]),
      getChildElementsInFrame: vi.fn(() => [noteModel]),
    };

    const gfx = {
      selection: {
        selectedElements: [frameModel],
      },
    } as unknown as GfxController;

    const std = {
      getOptional: (token: unknown) =>
        token === EdgelessFrameManagerIdentifier ? frameManager : null,
    } as unknown as BlockStdScope;

    const scope = readEdgelessSelectionScope(gfx, std);
    expect(scope?.edgelessIds).toEqual(
      new Set(["frame-1", "shape-1", "note-1"]),
    );
    expect(frameManager.getElementsInFrameBound).toHaveBeenCalledWith(
      frameModel,
    );
    expect(frameManager.getChildElementsInFrame).toHaveBeenCalledWith(
      frameModel,
    );
  });

  it("drives SearchHighlightOverlay + Canvas Note DOM ranges and clears both unconditionally", () => {
    const setHighlights = vi.fn();
    const clearOverlay = vi.fn();
    const overlay = { setHighlights, clear: clearOverlay };

    const domRange = document.createRange();
    const toDomRange = vi.fn(() => domRange);
    const noteBlockView = {
      inlineEditor: { toDomRange },
      parentComponent: {
        flavour: "myoxus:note",
        getBoundingClientRect: () => ({
          left: 50,
          top: 60,
          width: 300,
          height: 200,
        }),
      },
      getBoundingClientRect: () => ({
        left: 50,
        top: 80,
        width: 300,
        height: 24,
      }),
    };

    const shapeEl = {
      id: "shape-1",
      type: "shape",
      elementBound: new Bound(10, 20, 120, 60),
      rotate: 10,
    };

    const gfx = {
      viewport: {
        zoom: 1,
        toModelCoordFromClientCoord: ([x, y]: [number, number]) => [x, y],
      },
      getElementById: (id: string) => (id === "shape-1" ? shapeEl : null),
    } as unknown as GfxController;

    const std = {
      getOptional: (token: unknown) =>
        (token as { variant?: string } | null)?.variant === "search-highlight"
          ? overlay
          : null,
      view: {
        getBlock: (id: string) => (id === "p-in-note" ? noteBlockView : null),
      },
    } as unknown as BlockStdScope;

    const shapeMatch: FindMatch = {
      id: "el:shape-1:text@0:5",
      segment: {
        id: "el:shape-1:text",
        storage: "ytext",
        targetKind: "edgeless-element-text",
        elementId: "shape-1",
        getText: () => "alpha shape",
        modeScope: "edgeless",
        isTitle: false,
        protected: false,
      },
      start: 0,
      end: 5,
      text: "alpha",
      protected: false,
      isTitle: false,
    };

    const noteMatch: FindMatch = {
      id: "edgeless-note-block:p-in-note@0:5",
      segment: {
        id: "edgeless-note-block:p-in-note",
        storage: "ytext",
        targetKind: "edgeless-note-block",
        blockId: "p-in-note",
        noteId: "note-1",
        getText: () => "alpha note",
        modeScope: "edgeless",
        isTitle: false,
        protected: false,
      },
      start: 0,
      end: 5,
      text: "alpha",
      protected: false,
      isTitle: false,
    };

    // Resolve target bound inside mounted Canvas Note via toModelCoordFromClientCoord
    const resolvedNote = resolveEdgelessMatchTarget(noteMatch, gfx, std);
    expect(resolvedNote?.jumpBound).toEqual(new Bound(50, 80, 300, 24));

    const registry = new PageFindHighlightRegistry();
    const paneId = Symbol("edgeless-pane");

    paintEdgelessFindHighlights({
      matches: [shapeMatch, noteMatch],
      activeIndex: 1,
      gfx,
      std,
      paneId,
      registry,
    });

    expect(setHighlights).toHaveBeenCalledWith([
      {
        bound: shapeEl.elementBound,
        rotate: 10,
        active: false,
      },
    ]);
    expect(toDomRange).toHaveBeenCalledWith({ index: 0, length: 5 });
    expect(registry.paneCount).toBe(1);

    clearEdgelessFindHighlights(std, paneId, registry);
    expect(clearOverlay).toHaveBeenCalledTimes(1);
    expect(registry.paneCount).toBe(0);
  });
});
