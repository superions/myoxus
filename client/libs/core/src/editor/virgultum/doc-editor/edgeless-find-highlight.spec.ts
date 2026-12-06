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

  it("expands selected Frames via EdgelessFrameManagerIdentifier.resolveFrameContents without duplicating containment geometry", () => {
    const frameModel = { id: "frame-1", flavour: "myoxus:frame" };
    const shapeModel = { id: "shape-1", type: "shape" };
    const noteModel = { id: "note-1", flavour: "myoxus:note" };

    const frameManager = {
      resolveFrameContents: vi.fn(() => [shapeModel, noteModel]),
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
    expect(frameManager.resolveFrameContents).toHaveBeenCalledWith(frameModel, {
      recursive: true,
    });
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

  it("highlights Canvas Note table cells via DOM ranges, marks Note captions, and scales Frame/Group title bounds by zoom", () => {
    const setHighlights = vi.fn();
    const clearOverlay = vi.fn();
    const overlay = { setHighlights, clear: clearOverlay };

    const cellRange = document.createRange();
    const cellToDomRange = vi.fn(() => cellRange);
    const tableHost = document.createElement("div");
    const cellEl = document.createElement("td");
    cellEl.setAttribute("data-row-id", "r1");
    cellEl.setAttribute("data-column-id", "c1");
    cellEl.getBoundingClientRect = () =>
      ({ left: 110, top: 140, width: 90, height: 28 }) as DOMRect;
    const richText = document.createElement("rich-text") as HTMLElement & {
      inlineEditor?: { toDomRange: typeof cellToDomRange };
    };
    richText.inlineEditor = { toDomRange: cellToDomRange };
    cellEl.append(richText);
    tableHost.append(cellEl);
    Object.defineProperty(tableHost, "parentComponent", {
      value: {
        flavour: "myoxus:note",
        getBoundingClientRect: () => ({
          left: 80,
          top: 100,
          width: 300,
          height: 200,
        }),
      },
    });

    const imageBlock = document.createElement("div");
    const captionTextarea = document.createElement("textarea");
    imageBlock.append(captionTextarea);

    const frameEl = {
      id: "frame-1",
      elementBound: new Bound(100, 200, 500, 300),
      rotate: 0,
    };

    const gfx = {
      viewport: {
        zoom: 0.5,
        toModelCoordFromClientCoord: ([x, y]: [number, number]) => [x, y],
      },
      getElementById: (id: string) => (id === "frame-1" ? frameEl : null),
    } as unknown as GfxController;

    const std = {
      getOptional: (token: unknown) =>
        (token as { variant?: string } | null)?.variant === "search-highlight"
          ? overlay
          : null,
      view: {
        getBlock: (id: string) =>
          id === "table-1" ? tableHost : id === "img-1" ? imageBlock : null,
      },
    } as unknown as BlockStdScope;

    const cellMatch: FindMatch = {
      id: "cell:table-1:r1:c1@0:4",
      segment: {
        id: "cell:table-1:r1:c1",
        storage: "ytext",
        targetKind: "edgeless-note-block",
        blockId: "table-1",
        noteId: "note-1",
        cellKey: { rowId: "r1", columnId: "c1" },
        getText: () => "cell text",
        modeScope: "both",
        isTitle: false,
        protected: false,
      },
      start: 0,
      end: 4,
      text: "cell",
      protected: false,
      isTitle: false,
    };

    const captionMatch: FindMatch = {
      id: "caption:img-1@0:4",
      segment: {
        id: "caption:img-1",
        storage: "string-prop",
        targetKind: "page-caption",
        blockId: "img-1",
        noteId: "note-1",
        getText: () => "cell caption",
        modeScope: "both",
        isTitle: false,
        protected: false,
      },
      start: 0,
      end: 4,
      text: "cell",
      protected: false,
      isTitle: false,
    };

    const frameTitleMatch: FindMatch = {
      id: "frame:frame-1@0:4",
      segment: {
        id: "frame:frame-1",
        storage: "ytext",
        targetKind: "edgeless-frame-title",
        blockId: "frame-1",
        frameId: "frame-1",
        getText: () => "cell frame",
        modeScope: "edgeless",
        isTitle: false,
        protected: false,
      },
      start: 0,
      end: 4,
      text: "cell",
      protected: false,
      isTitle: false,
    };

    // Frame title height scales inversely with zoom (zoom=0.5 → 52 model units, width clamped to 280/0.5=560)
    const resolvedFrame = resolveEdgelessMatchTarget(frameTitleMatch, gfx, std);
    expect(resolvedFrame?.overlayBound).toEqual(new Bound(100, 136, 500, 52));

    // Table cell camera jump centers on the cell rect rather than the entire table
    const resolvedCell = resolveEdgelessMatchTarget(cellMatch, gfx, std);
    expect(resolvedCell?.jumpBound).toEqual(new Bound(110, 140, 180, 56));

    const marked = new Set<HTMLElement>();
    const registry = new PageFindHighlightRegistry();
    const paneId = Symbol("edgeless-note-extras");

    paintEdgelessFindHighlights({
      matches: [cellMatch, captionMatch, frameTitleMatch],
      activeIndex: 1,
      gfx,
      std,
      paneId,
      markedElements: marked,
      registry,
    });

    expect(cellToDomRange).toHaveBeenCalledWith({ index: 0, length: 4 });
    expect(registry.paneCount).toBe(1);
    expect(captionTextarea.getAttribute("data-find-caption-match")).toBe(
      "true",
    );
    expect(captionTextarea.getAttribute("data-find-active-block")).toBe("true");
    // Only the Frame title goes to the canvas overlay (table cell & caption stay in DOM)
    expect(setHighlights).toHaveBeenCalledWith([
      { bound: resolvedFrame!.overlayBound, rotate: 0, active: false },
    ]);

    clearEdgelessFindHighlights(std, paneId, registry, marked);
    expect(captionTextarea.hasAttribute("data-find-caption-match")).toBe(false);
    expect(captionTextarea.hasAttribute("data-find-active-block")).toBe(false);
    expect(registry.paneCount).toBe(0);
  });

  it("highlights mounted <myoxus-frame-title> in DOM and uses externalXYWH for Frame/Group bounds", () => {
    const frameBlockView = document.createElement("div");
    const frameTitleEl = document.createElement("myoxus-frame-title");
    const shadow = frameTitleEl.attachShadow({ mode: "open" });
    shadow.append(document.createTextNode("Alpha Frame"));
    frameBlockView.append(frameTitleEl);

    const setHighlights = vi.fn();
    const clear = vi.fn();
    const overlay = { setHighlights, clear };

    const gfx = {
      viewport: { zoom: 0.5 },
      getElementById: (id: string) => {
        if (id === "frame-1") {
          return {
            id: "frame-1",
            elementBound: new Bound(100, 200, 500, 300),
            externalXYWH: "[100,152,240,44]",
            rotate: 0,
          };
        }
        if (id === "group-1") {
          return {
            id: "group-1",
            elementBound: new Bound(400, 200, 300, 200),
            externalXYWH: "[400,164,180,32]",
            rotate: 0,
          };
        }
        return null;
      },
    } as unknown as GfxController;

    const std = {
      getOptional: () => overlay,
      view: {
        getBlock: (id: string) => (id === "frame-1" ? frameBlockView : null),
      },
    } as unknown as BlockStdScope;

    const frameMatch: FindMatch = {
      id: "frame:frame-1@2:7",
      segment: {
        id: "frame-1",
        modeScope: "edgeless",
        targetKind: "edgeless-frame-title",
        storage: "ytext",
        blockId: "frame-1",
        frameId: "frame-1",
        getText: () => "  Alpha Frame",
        isTitle: false,
        protected: false,
      },
      start: 2,
      end: 7,
      text: "Alpha",
      protected: false,
      isTitle: false,
    };

    const groupMatch: FindMatch = {
      id: "group:group-1@0:5",
      segment: {
        id: "group-1",
        modeScope: "edgeless",
        targetKind: "edgeless-group-title",
        storage: "ytext",
        elementId: "group-1",
        getText: () => "Alpha Group",
        isTitle: false,
        protected: false,
      },
      start: 0,
      end: 5,
      text: "Alpha",
      protected: false,
      isTitle: false,
    };

    expect(resolveEdgelessMatchTarget(frameMatch, gfx, std)?.jumpBound).toEqual(
      new Bound(100, 152, 240, 44),
    );
    expect(resolveEdgelessMatchTarget(groupMatch, gfx, std)?.jumpBound).toEqual(
      new Bound(400, 164, 180, 32),
    );

    const marked = new Set<HTMLElement>();
    const registry = new PageFindHighlightRegistry();
    const paneId = Symbol("frame-title-dom");

    paintEdgelessFindHighlights({
      matches: [frameMatch],
      activeIndex: 0,
      gfx,
      std,
      paneId,
      markedElements: marked,
      registry,
    });

    // Mounted <myoxus-frame-title> highlights via CSS.highlights DOM range rather than canvas fallback
    expect(registry.paneCount).toBe(1);
    expect(frameTitleEl.getAttribute("data-find-active-block")).toBe("true");
    expect(setHighlights).not.toHaveBeenCalled();
    expect(clear).toHaveBeenCalledTimes(1);

    clearEdgelessFindHighlights(std, paneId, registry, marked);
    expect(frameTitleEl.hasAttribute("data-find-active-block")).toBe(false);
    expect(registry.paneCount).toBe(0);
  });
});
