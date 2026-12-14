// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import * as Y from "yjs";
import { signal } from "@preact/signals-core";
import {
  EdgelessFrameManager,
  EdgelessFrameManagerIdentifier,
  PresentTool,
} from "@virgultum/canvas/blocks";
import {
  EdgelessLegacySlotIdentifier,
  getSurfaceBlock,
  SurfaceBlockSchemaExtension,
} from "@virgultum/canvas-runtime/surface";
import { ViewExtensionManagerIdentifier } from "@virgultum/core/extensions";
import {
  BookmarkBlockSchemaExtension,
  DefaultTheme,
  EdgelessTextBlockSchemaExtension,
  type FrameBlockModel,
  FrameBlockSchemaExtension,
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
  TableBlockSchemaExtension,
} from "@virgultum/core/models";
import { DisposableGroup } from "@virgultum/core/primitives/disposable";
import {
  BlockStdScope,
  type EditorHost,
  LifeCycleWatcher,
} from "@virgultum/core/runtime";
import { GfxControllerIdentifier, Viewport } from "@virgultum/core/runtime/gfx";
import {
  DocModeProvider,
  EditPropsStore,
  ThemeProvider,
  ViewportElementProvider,
} from "@virgultum/core/services";
import { type ExtensionType, Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { Subject } from "rxjs";
import { describe, expect, test, vi } from "vitest";

import { prepareCloneData } from "../../../blocks/root/edgeless/utils/clone-utils";
import {
  FrameNavigatorController,
  type PresentationLayoutSnapshot,
  type PresentationTemplateApplyPayload,
} from "../frame-navigator-controller";

function createFixture(
  mode: "page" | "edgeless" = "edgeless",
  extraExtensions: ExtensionType[] = [],
) {
  const workspace = new TestWorkspace();
  workspace.storeExtensions = [
    RootBlockSchemaExtension,
    SurfaceBlockSchemaExtension,
    FrameBlockSchemaExtension,
    ...extraExtensions,
  ];
  workspace.meta.initialize();
  const doc = workspace.createDoc("frames-doc");
  doc.load();
  const store = doc.getStore();
  const rootId = store.addBlock("myoxus:page");
  const surfaceId = store.addBlock("myoxus:surface", {}, rootId);

  const frameA = store.addBlock(
    "myoxus:frame",
    {
      title: new Text("Intro"),
      xywh: "[0,0,400,300]",
      presentationIndex: "a0",
    },
    surfaceId,
  );
  const frameB = store.addBlock(
    "myoxus:frame",
    {
      title: new Text("Summary"),
      xywh: "[500,0,400,300]",
      presentationIndex: "a1",
    },
    surfaceId,
  );

  const storage = new Map<string, unknown>();
  const selectionSet = vi.fn();
  const setViewportByBound = vi.fn();
  const setTool = vi.fn();
  const setEditorMode = vi.fn();
  let currentMode = mode;
  const navigatorSettingUpdated = new Subject<{
    blackBackground?: boolean;
    fillScreen?: boolean;
    hideToolbar?: boolean;
  }>();

  const serviceMap = new Map<unknown, unknown>([
    [
      GfxControllerIdentifier,
      {
        selection: { set: selectionSet },
        viewport: { setViewportByBound },
        tool: { setTool },
      },
    ],
    [
      DocModeProvider,
      {
        getEditorMode: () => currentMode,
        setEditorMode: (next: "page" | "edgeless") => {
          currentMode = next;
          setEditorMode(next);
        },
      },
    ],
    [
      EditPropsStore,
      {
        getStorage: (key: string) => storage.get(key),
        setStorage: (key: string, value: unknown) => storage.set(key, value),
      },
    ],
    [EdgelessLegacySlotIdentifier, { navigatorSettingUpdated }],
  ]);

  const editor = {
    store,
    std: {
      get: (id: unknown) => serviceMap.get(id),
      getOptional: (id: unknown) => serviceMap.get(id),
    },
  } as unknown as EditorHost;

  return {
    workspace,
    store,
    rootId,
    surfaceId,
    frameA,
    frameB,
    editor,
    serviceMap,
    storage,
    selectionSet,
    setViewportByBound,
    setTool,
    setEditorMode,
    navigatorSettingUpdated,
  };
}

describe("FrameNavigatorController", () => {
  test("tracks frame ordering, live renames, and selection mirroring", () => {
    const fx = createFixture("edgeless");
    try {
      const controller = new FrameNavigatorController(fx.editor, {
        fitPadding: [20, 20, 20, 20],
      });
      const listener = vi.fn();
      const unsubscribe = controller.subscribe(listener);
      try {
        expect(controller.getSnapshot().frames.map((f) => f.title)).toEqual([
          "Intro",
          "Summary",
        ]);

        controller.select(fx.frameA, false);
        expect(controller.getSnapshot().selectedIds).toEqual([fx.frameA]);
        expect(fx.selectionSet).toHaveBeenLastCalledWith({
          elements: [fx.frameA],
          editing: false,
        });

        controller.select(fx.frameB, true);
        expect(controller.getSnapshot().selectedIds).toEqual([
          fx.frameA,
          fx.frameB,
        ]);

        controller.renameFrame(fx.frameA, "Agenda");
        expect(controller.getSnapshot().frames[0].title).toBe("Agenda");

        controller.clearSelection();
        expect(controller.getSnapshot().selectedIds).toEqual([]);
      } finally {
        unsubscribe();
      }
    } finally {
      fx.workspace.dispose();
    }
  });

  test("reorders frames via presentationIndex and persists settings", () => {
    const fx = createFixture("edgeless");
    try {
      const controller = new FrameNavigatorController(fx.editor);
      const unsubscribe = controller.subscribe(() => {});
      try {
        controller.reorderFrames([fx.frameB], 0);
        expect(controller.getSnapshot().frames.map((f) => f.id)).toEqual([
          fx.frameB,
          fx.frameA,
        ]);

        controller.setSetting("fillScreen", true);
        controller.setSetting("darkBackground", false);
        controller.setSetting("hideToolbar", true);
        expect(controller.getSnapshot().settings).toEqual({
          fillScreen: true,
          darkBackground: false,
          hideToolbar: true,
        });
        expect(fx.storage.get("presentFillScreen")).toBe(true);
        expect(fx.storage.get("presentBlackBackground")).toBe(false);
        expect(fx.storage.get("presentHideToolbar")).toBe(true);
      } finally {
        unsubscribe();
      }
    } finally {
      fx.workspace.dispose();
    }
  });

  test("fits viewport in edgeless mode and hands off viewport from page mode", () => {
    const fx = createFixture("edgeless");
    try {
      const controller = new FrameNavigatorController(fx.editor, {
        fitPadding: [10, 20, 30, 40],
      });
      controller.fitFrame(fx.frameA);
      expect(fx.setViewportByBound).toHaveBeenCalledTimes(1);
      expect(fx.setViewportByBound.mock.calls[0][1]).toEqual([10, 20, 30, 40]);

      const pageFx = createFixture("page");
      try {
        const pageController = new FrameNavigatorController(pageFx.editor, {
          fitPadding: [12, 12, 12, 12],
        });
        pageController.fitFrame(pageFx.frameB);
        expect(pageFx.setEditorMode).toHaveBeenCalledWith("edgeless");
        expect(pageFx.storage.get("viewport")).toMatchObject({
          referenceId: pageFx.frameB,
          padding: [12, 12, 12, 12],
        });
      } finally {
        pageFx.workspace.dispose();
      }
    } finally {
      fx.workspace.dispose();
    }
  });

  test("sorts mixed indexed and legacy frames deterministically and refreshes all legacy keys", () => {
    const workspace = new TestWorkspace();
    workspace.storeExtensions = [
      RootBlockSchemaExtension,
      SurfaceBlockSchemaExtension,
      FrameBlockSchemaExtension,
    ];
    workspace.meta.initialize();
    const doc = workspace.createDoc("mixed-order-doc");
    doc.load();
    const store = doc.getStore();
    try {
      const rootId = store.addBlock("myoxus:page");
      const surfaceId = store.addBlock("myoxus:surface", {}, rootId);

      const indexedSecond = store.addBlock(
        "myoxus:frame",
        {
          title: new Text("Indexed 2"),
          xywh: "[500,0,400,300]",
          index: "a3",
          presentationIndex: "a2",
        },
        surfaceId,
      );
      const legacyEarly = store.addBlock(
        "myoxus:frame",
        {
          title: new Text("Legacy Early"),
          xywh: "[1000,0,400,300]",
          index: "a0",
        },
        surfaceId,
      );
      store
        .getBlock(legacyEarly)!
        .model.yBlock.delete("prop:presentationIndex");
      const indexedFirst = store.addBlock(
        "myoxus:frame",
        {
          title: new Text("Indexed 1"),
          xywh: "[0,0,400,300]",
          index: "a4",
          presentationIndex: "a0",
        },
        surfaceId,
      );
      const legacyLate = store.addBlock(
        "myoxus:frame",
        {
          title: new Text("Legacy Late"),
          xywh: "[1500,0,400,300]",
          index: "a1",
        },
        surfaceId,
      );
      store.getBlock(legacyLate)!.model.yBlock.delete("prop:presentationIndex");
      const legacyTieA = store.addBlock(
        "myoxus:frame",
        {
          id: "frame-tie-a",
          title: new Text("Legacy Tie A"),
          xywh: "[2000,0,400,300]",
          index: "a1",
        },
        surfaceId,
      );
      store.getBlock(legacyTieA)!.model.yBlock.delete("prop:presentationIndex");
      const legacyTieB = store.addBlock(
        "myoxus:frame",
        {
          id: "frame-tie-b",
          title: new Text("Legacy Tie B"),
          xywh: "[2500,0,400,300]",
          index: "a1",
        },
        surfaceId,
      );
      store.getBlock(legacyTieB)!.model.yBlock.delete("prop:presentationIndex");

      const manager = new EdgelessFrameManager({
        doc: store,
        surface: null,
      } as never);
      const expectedTieOrder = [legacyLate, legacyTieA, legacyTieB].sort(
        (a, b) => (a < b ? -1 : a > b ? 1 : 0),
      );
      const expectedOrder = [
        indexedFirst,
        indexedSecond,
        legacyEarly,
        ...expectedTieOrder,
      ];

      expect(manager.frames.map((frame) => frame.id)).toEqual(expectedOrder);

      // Even though splitIndex === 0 (indexed frames come first), every
      // unindexed legacy frame must receive a monotonic key after "a2".
      manager.refreshLegacyFrameOrder();

      const afterRefresh = manager.frames;
      expect(afterRefresh.map((frame) => frame.id)).toEqual(expectedOrder);
      const keys = afterRefresh.map((frame) => frame.props.presentationIndex);
      expect(
        keys.every((key) => typeof key === "string" && key.length > 0),
      ).toBe(true);
      for (let i = 1; i < keys.length; i++) {
        expect(keys[i]! > keys[i - 1]!).toBe(true);
      }

      // Freshly generated key must sort strictly after all normalized frames.
      const nextKey = manager.generatePresentationIndex();
      expect(nextKey > keys[keys.length - 1]!).toBe(true);
    } finally {
      workspace.dispose();
    }
  });

  test("normalizes mixed frames and reorders single and multi-frame selections cleanly", () => {
    const fx = createFixture("edgeless");
    try {
      const surface = fx.store.getModelsByFlavour("myoxus:surface")[0]!;
      const frameC = fx.store.addBlock(
        "myoxus:frame",
        {
          title: new Text("Legacy C"),
          xywh: "[1000,0,400,300]",
          index: "a0",
        },
        surface.id,
      );
      fx.store.getBlock(frameC)!.model.yBlock.delete("prop:presentationIndex");
      const frameD = fx.store.addBlock(
        "myoxus:frame",
        {
          title: new Text("Legacy D"),
          xywh: "[1500,0,400,300]",
          index: "a1",
        },
        surface.id,
      );
      fx.store.getBlock(frameD)!.model.yBlock.delete("prop:presentationIndex");

      const controller = new FrameNavigatorController(fx.editor);
      const unsubscribe = controller.subscribe(() => {});
      try {
        expect(controller.getSnapshot().frames.map((f) => f.id)).toEqual([
          fx.frameA,
          fx.frameB,
          frameC,
          frameD,
        ]);

        // Move single frame forward across legacy frames to the end.
        controller.reorderFrames([fx.frameA], 4);
        expect(controller.getSnapshot().frames.map((f) => f.id)).toEqual([
          fx.frameB,
          frameC,
          frameD,
          fx.frameA,
        ]);
        const keysAfterForward = [fx.frameB, frameC, frameD, fx.frameA].map(
          (id) =>
            (fx.store.getBlock(id)!.model as FrameBlockModel).props
              .presentationIndex,
        );
        expect(new Set(keysAfterForward).size).toBe(4);
        for (let i = 1; i < keysAfterForward.length; i++) {
          expect(keysAfterForward[i]! > keysAfterForward[i - 1]!).toBe(true);
        }

        // Move non-contiguous multi-select backward to start.
        controller.reorderFrames([frameC, fx.frameA], 0);
        expect(controller.getSnapshot().frames.map((f) => f.id)).toEqual([
          frameC,
          fx.frameA,
          fx.frameB,
          frameD,
        ]);

        // Move multi-select forward into the middle (between frameB and frameD).
        controller.reorderFrames([frameC, fx.frameA], 3);
        expect(controller.getSnapshot().frames.map((f) => f.id)).toEqual([
          fx.frameB,
          frameC,
          fx.frameA,
          frameD,
        ]);

        // Move single frame backward to start.
        controller.reorderFrames([frameD], 0);
        expect(controller.getSnapshot().frames.map((f) => f.id)).toEqual([
          frameD,
          fx.frameB,
          frameC,
          fx.frameA,
        ]);
      } finally {
        unsubscribe();
      }
    } finally {
      fx.workspace.dispose();
    }
  });

  test("Viewport.onResize invalidates cached bounding rect after 0x0 initial mount", () => {
    vi.useFakeTimers();
    const shell = document.createElement("div");
    let rect = new DOMRect(0, 0, 0, 0);
    vi.spyOn(shell, "getBoundingClientRect").mockImplementation(() => rect);
    Object.defineProperty(shell, "offsetWidth", {
      configurable: true,
      get: () => rect.width,
    });

    const viewport = new Viewport();
    try {
      viewport.setShellElement(shell);
      expect(viewport.width).toBe(0);
      expect(viewport.height).toBe(0);

      // Resize container after initial 0x0 layout and trigger external onResize()
      // directly (matching EdgelessRootPreviewBlockComponent's ResizeObserver).
      rect = new DOMRect(0, 0, 240, 135);
      const sizeEvents: Array<{ width: number; height: number }> = [];
      const sub = viewport.sizeUpdated.subscribe((evt) => {
        sizeEvents.push({ width: evt.width, height: evt.height });
      });
      try {
        viewport.onResize();
        expect(viewport.width).toBe(240);
        expect(viewport.height).toBe(135);

        vi.advanceTimersByTime(250);
        expect(sizeEvents).toEqual([{ width: 240, height: 135 }]);
      } finally {
        sub.unsubscribe();
      }
    } finally {
      viewport.dispose();
      vi.useRealTimers();
    }
  });

  test("mountPreview sizes before mount, allows wide-slide zoom < 0.1, persists resize re-fits, and projects theme backgrounds", () => {
    const fx = createFixture("edgeless");
    const wideFrameId = fx.store.addBlock(
      "myoxus:frame",
      {
        title: new Text("Widescreen 16:9"),
        xywh: "[0,0,1920,1080]",
        presentationIndex: "a2",
        background: "--myoxus-palette-shape-blue",
      },
      fx.surfaceId,
    );
    const wideFrame = fx.store.getBlock(wideFrameId)!.model as FrameBlockModel;

    const edgelessTheme$ = signal<"light" | "dark">("light");
    const appTheme$ = signal<"light" | "dark">("light");
    const generateColorProperty = vi.fn((color: unknown, fallback: string) => {
      const mode = edgelessTheme$.value;
      if (color === "--myoxus-palette-shape-blue") {
        return mode === "dark" ? "rgb(30, 58, 138)" : "rgb(219, 234, 254)";
      }
      if (color === "--myoxus-palette-shape-green") {
        return mode === "dark" ? "rgb(20, 83, 45)" : "rgb(220, 252, 231)";
      }
      return fallback;
    });
    fx.serviceMap.set(ThemeProvider, {
      edgeless$: edgelessTheme$,
      app$: appTheme$,
      generateColorProperty,
    });

    const previewViewport = new Viewport();
    let shellWidthBeforeRender = "";
    let shellHeightBeforeRender = "";
    let containerWidth = 160;
    let viewportRect = new DOMRect(0, 0, 160, 90);

    const previewExtensions: ExtensionType[] = [
      {
        setup: (di) => {
          di.override(
            GfxControllerIdentifier,
            () =>
              ({
                viewport: previewViewport,
                created() {},
                rendered() {},
                mounted() {},
                unmounted() {},
              }) as never,
          );
        },
      },
      class PreviewMountProbe extends LifeCycleWatcher {
        static override key = "preview-mount-probe";
        override mounted() {
          const shell = this.std.get(ViewportElementProvider).viewportElement;
          vi.spyOn(shell, "getBoundingClientRect").mockImplementation(
            () => viewportRect,
          );
          Object.defineProperty(shell, "offsetWidth", {
            configurable: true,
            get: () => viewportRect.width,
          });
          previewViewport.setShellElement(shell);
          this.std.view.viewUpdated.next({
            type: "block",
            method: "add",
            view: { model: { flavour: "myoxus:page" } },
          } as never);
        }
      },
    ];
    fx.serviceMap.set(ViewExtensionManagerIdentifier, {
      get: () => previewExtensions,
    });

    const observers: Array<{ callback: ResizeObserverCallback }> = [];
    const OriginalResizeObserver = globalThis.ResizeObserver;
    class MockResizeObserver {
      callback: ResizeObserverCallback;
      constructor(callback: ResizeObserverCallback) {
        this.callback = callback;
        observers.push(this);
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    }
    globalThis.ResizeObserver =
      MockResizeObserver as unknown as typeof ResizeObserver;

    const container = document.createElement("div");
    Object.defineProperty(container, "clientWidth", {
      configurable: true,
      get: () => containerWidth,
    });
    document.body.append(container);

    // Happy-DOM stubs customElements to no-op in unit tests, so emulate
    // DocumentEditorHost creation + connectedCallback lifecycle on a div shell.
    let previewScope: BlockStdScope | null = null;
    const hostDisposables = new DisposableGroup();
    const renderSpy = vi
      .spyOn(BlockStdScope.prototype, "render")
      .mockImplementation(function (this: BlockStdScope) {
        const viewportEl = container.querySelector<HTMLElement>(
          "[data-frame-preview-viewport]",
        );
        shellWidthBeforeRender = viewportEl?.style.width ?? "";
        shellHeightBeforeRender = viewportEl?.style.height ?? "";
        const hostEl = document.createElement("div") as unknown as EditorHost;
        Object.assign(hostEl, {
          std: this,
          store: this.store,
          selection: this.selection,
          event: this.event,
          command: this.command,
          range: this.range,
          view: this.view,
          disposables: hostDisposables,
        });
        (this as unknown as { bindHost(host: EditorHost): void }).bindHost(
          hostEl,
        );
        previewScope = hostEl.std;
        return hostEl as never;
      });

    const controller = new FrameNavigatorController(fx.editor);
    let unmountPreview: (() => void) | null = null;
    try {
      const setViewportSpy = vi.spyOn(previewViewport, "setViewportByBound");
      unmountPreview = controller.mountPreview(container, wideFrameId);
      // Simulate DocumentEditorHost.connectedCallback() after DOM insertion.
      (previewScope as BlockStdScope | null)?.mount();

      // `viewportEl` must already be sized BEFORE previewHost renders/mounts
      // so `Viewport.setShellElement` never observes a 0x0 shell.
      expect(Number.parseFloat(shellWidthBeforeRender)).toBeGreaterThan(0);
      expect(Number.parseFloat(shellHeightBeforeRender)).toBeGreaterThan(0);

      // Wide 1920x1080 frame inside 160px container requires zoom < 0.1.
      expect(previewViewport.ZOOM_MIN).toBe(0.02);
      expect(previewViewport.zoom).toBeLessThan(0.1);
      expect(previewViewport.zoom).toBeGreaterThanOrEqual(0.02);

      // Theme-reactive background projection on viewportEl.
      const viewportEl = container.querySelector<HTMLElement>(
        "[data-frame-preview-viewport]",
      )!;
      expect(viewportEl.style.backgroundColor).toBe("rgb(219, 234, 254)");

      // Switching theme updates projected background reactively.
      edgelessTheme$.value = "dark";
      expect(viewportEl.style.backgroundColor).toBe("rgb(30, 58, 138)");

      // Updating frame background prop updates projected background reactively.
      fx.store.updateBlock(wideFrame, {
        background: "--myoxus-palette-shape-green" as never,
      });
      expect(viewportEl.style.backgroundColor).toBe("rgb(20, 83, 45)");
      expect(generateColorProperty).toHaveBeenCalledWith(
        "--myoxus-palette-shape-green",
        DefaultTheme.transparent,
      );

      // Persistent `sizeUpdated` subscription must keep re-fitting across
      // multiple emissions (never unsubscribing after the first one).
      setViewportSpy.mockClear();
      viewportRect = new DOMRect(0, 0, 220, 124);
      previewViewport.sizeUpdated.next({
        left: 0,
        top: 0,
        width: 220,
        height: 124,
      });
      previewViewport.sizeUpdated.next({
        left: 0,
        top: 0,
        width: 300,
        height: 169,
      });
      expect(setViewportSpy).toHaveBeenCalledTimes(2);

      // Container ResizeObserver must re-measure dynamic `container.clientWidth`
      // and update both viewport CSS size and camera zoom.
      containerWidth = 320;
      viewportRect = new DOMRect(0, 0, 320, 180);
      for (const observer of observers) {
        observer.callback([], observer as unknown as ResizeObserver);
      }
      expect(Number.parseFloat(viewportEl.style.width)).toBeCloseTo(320, 0);
      expect(previewViewport.zoom).toBeGreaterThan(0.12);
    } finally {
      (previewScope as BlockStdScope | null)?.unmount();
      hostDisposables.dispose();
      unmountPreview?.();
      renderSpy.mockRestore();
      container.remove();
      previewViewport.dispose();
      globalThis.ResizeObserver = OriginalResizeObserver;
      fx.workspace.dispose();
    }
  });

  test("tracks live elementCount from EdgelessFrameManager and falls back to childIds in Page mode", () => {
    const fx = createFixture("edgeless");
    const originalRaf = globalThis.requestAnimationFrame;
    const originalCancelRaf = globalThis.cancelAnimationFrame;
    const rafCallbacks: FrameRequestCallback[] = [];
    globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    }) as typeof requestAnimationFrame;
    globalThis.cancelAnimationFrame = vi.fn();

    try {
      const surface = getSurfaceBlock(fx.store)!;
      let frameAContentCount = 2;
      const resolveFrameContents = vi.fn((frame: FrameBlockModel) =>
        frame.id === fx.frameA
          ? Array.from({ length: frameAContentCount }, (_, i) => ({
              id: `el-${i}`,
            }))
          : [],
      );
      fx.serviceMap.set(EdgelessFrameManagerIdentifier, {
        resolveFrameContents,
      });

      const controller = new FrameNavigatorController(fx.editor);
      const listener = vi.fn();
      const unsubscribe = controller.subscribe(listener);
      try {
        expect(
          controller.getSnapshot().frames.map((frame) => frame.elementCount),
        ).toEqual([2, 0]);

        // Spatial surface mutation without touching frame.props refreshes count.
        frameAContentCount = 3;
        surface.elementAdded.next({ id: "shape-1", local: true });
        expect(rafCallbacks.length).toBeGreaterThan(0);
        const cb = rafCallbacks.shift()!;
        cb(16);

        expect(
          controller.getSnapshot().frames.map((frame) => frame.elementCount),
        ).toEqual([3, 0]);

        // Without EdgelessFrameManager (Page mode), falls back to frame.childIds.length.
        fx.serviceMap.delete(EdgelessFrameManagerIdentifier);
        const frameModelA = fx.store.getBlock(fx.frameA)!
          .model as FrameBlockModel;
        frameModelA.addChild({ id: "child-x" } as never);
        const fallbackSnapshot = new FrameNavigatorController(
          fx.editor,
        ).getSnapshot();
        expect(
          fallbackSnapshot.frames.find((f) => f.id === fx.frameA)?.elementCount,
        ).toBe(1);
      } finally {
        unsubscribe();
      }
    } finally {
      globalThis.requestAnimationFrame = originalRaf;
      globalThis.cancelAnimationFrame = originalCancelRaf;
      fx.workspace.dispose();
    }
  });

  test("createSlideFrame creates a 1600x900 slide, selects and focuses it, and no-ops in readonly", () => {
    const fx = createFixture("edgeless");
    try {
      const createdId = fx.store.addBlock(
        "myoxus:frame",
        {
          title: new Text("Slide 3"),
          xywh: "[-800,-450,1600,900]",
          presentationIndex: "a2",
        },
        fx.surfaceId,
      );
      const createdModel = fx.store.getBlock(createdId)!
        .model as FrameBlockModel;
      const createFrameOnViewportCenter = vi.fn(() => createdModel);
      fx.serviceMap.set(EdgelessFrameManagerIdentifier, {
        createFrameOnViewportCenter,
        resolveFrameContents: () => [],
      });

      const controller = new FrameNavigatorController(fx.editor);
      const result = controller.createSlideFrame();
      expect(createFrameOnViewportCenter).toHaveBeenCalledWith([1600, 900]);
      expect(result?.id).toBe(createdId);
      expect(controller.getSnapshot().selectedIds).toEqual([createdId]);
      expect(fx.setViewportByBound).toHaveBeenCalledTimes(1);

      // Readonly store must reject creation cleanly.
      fx.store.readonly = true;
      createFrameOnViewportCenter.mockClear();
      expect(controller.createSlideFrame()).toBeNull();
      expect(createFrameOnViewportCenter).not.toHaveBeenCalled();
    } finally {
      fx.workspace.dispose();
    }
  });

  test("enterPresentationMode activates immediately in Edgeless, hands off deterministically from Page mode, and cancels on doc change", () => {
    const edgelessFx = createFixture("edgeless");
    const pageFx = createFixture("page");
    const otherDocFx = createFixture("edgeless");
    try {
      // 1. Immediate activation in Edgeless with startFrameId and fill mode.
      const edgelessController = new FrameNavigatorController(
        edgelessFx.editor,
      );
      edgelessController.setSetting("fillScreen", true);
      edgelessController.enterPresentationMode(edgelessFx.frameB);
      expect(edgelessFx.selectionSet).toHaveBeenLastCalledWith({
        elements: [edgelessFx.frameB],
        editing: false,
      });
      expect(edgelessFx.setTool).toHaveBeenCalledWith(PresentTool, {
        mode: "fill",
        startFrameId: edgelessFx.frameB,
      });

      // 2. Deterministic Page -> Edgeless handoff fulfilled in setHost (no timer).
      const pageController = new FrameNavigatorController(pageFx.editor);
      const unsub = pageController.subscribe(() => {});
      try {
        pageController.enterPresentationMode(pageFx.frameB);
        expect(pageFx.setEditorMode).toHaveBeenCalledWith("edgeless");
        expect(pageFx.setTool).not.toHaveBeenCalled();

        const swappedSelectionSet = vi.fn();
        const swappedSetTool = vi.fn();
        const swappedServiceMap = new Map<unknown, unknown>([
          [
            GfxControllerIdentifier,
            {
              selection: { set: swappedSelectionSet },
              viewport: { setViewportByBound: vi.fn() },
              tool: { setTool: swappedSetTool },
            },
          ],
          [
            DocModeProvider,
            {
              getEditorMode: () => "edgeless",
              setEditorMode: vi.fn(),
            },
          ],
          [
            EditPropsStore,
            {
              getStorage: (key: string) => pageFx.storage.get(key),
              setStorage: (key: string, value: unknown) =>
                pageFx.storage.set(key, value),
            },
          ],
        ]);
        const edgelessHostForSameDoc = {
          store: pageFx.store,
          std: {
            get: (id: unknown) => swappedServiceMap.get(id),
            getOptional: (id: unknown) => swappedServiceMap.get(id),
          },
        } as unknown as EditorHost;

        pageController.setHost(edgelessHostForSameDoc);
        expect(swappedSelectionSet).toHaveBeenCalledWith({
          elements: [pageFx.frameB],
          editing: false,
        });
        expect(swappedSetTool).toHaveBeenCalledWith(PresentTool, {
          mode: "fit",
          startFrameId: pageFx.frameB,
        });

        // 3. Pending presentation start must cancel when switching to another doc.
        const pageFx2 = createFixture("page");
        try {
          const cancelController = new FrameNavigatorController(pageFx2.editor);
          cancelController.enterPresentationMode(pageFx2.frameA);
          const otherDocStore = otherDocFx.workspace.createDoc("other-doc");
          otherDocStore.load();
          const otherHost = {
            ...otherDocFx.editor,
            store: otherDocStore.getStore(),
          } as unknown as EditorHost;
          cancelController.setHost(otherHost);
          expect(otherDocFx.setTool).not.toHaveBeenCalled();
        } finally {
          pageFx2.workspace.dispose();
        }
      } finally {
        unsub();
      }
    } finally {
      edgelessFx.workspace.dispose();
      pageFx.workspace.dispose();
      otherDocFx.workspace.dispose();
    }
  });

  test("createSlideFromLayout, applyPresentationTemplate (preserving user content + 1-step Undo), and live syncSlideNumberElements after reorderFrames", () => {
    const fx = createFixture("edgeless");
    try {
      const surface = getSurfaceBlock(fx.store)!;
      const frameAModel = fx.store.getBlock(fx.frameA)!
        .model as FrameBlockModel;
      const frameBModel = fx.store.getBlock(fx.frameB)!
        .model as FrameBlockModel;

      // Seed a user-authored shape and an old master chrome element on frameA.
      const userShapeId = surface.addElement({
        type: "shape",
        shapeType: "rect",
        xywh: "[40,40,120,80]",
        fillColor: "#fef08a",
        strokeColor: "#000000",
        filled: true,
        index: "a5",
      } as never);
      const oldMasterId = surface.addElement({
        type: "shape",
        shapeType: "rect",
        xywh: "[0,0,400,24]",
        fillColor: "#cccccc",
        strokeColor: "#cccccc",
        filled: true,
        deckRole: "master-chrome",
        index: "a0",
      } as never);
      const slideNumA = surface.addElement({
        type: "text",
        xywh: "[340,260,50,24]",
        text: new (
          surface.yBlock.doc!.getText("tmp").constructor as new (
            s?: string,
          ) => unknown
        )("0 / 0"),
        deckRole: "slide-number",
        index: "a1",
      } as never);
      const slideNumB = surface.addElement({
        type: "text",
        xywh: "[840,260,50,24]",
        text: new (
          surface.yBlock.doc!.getText("tmp2").constructor as new (
            s?: string,
          ) => unknown
        )("0 / 0"),
        deckRole: "slide-number",
        index: "a1",
      } as never);
      fx.store.updateBlock(frameAModel, {
        slideLayout: "title",
        childElementIds: {
          [userShapeId]: true,
          [oldMasterId]: true,
          [slideNumA]: true,
        },
      });
      fx.store.updateBlock(frameBModel, {
        slideLayout: "content",
        childElementIds: { [slideNumB]: true },
      });

      const controller = new FrameNavigatorController(fx.editor);
      const unsub = controller.subscribe(() => {});
      try {
        // 1. Live slide numbers sync and renumber across reorderFrames.
        controller.syncSlideNumberElements();
        expect(
          (
            surface.getElementById(slideNumA) as {
              text?: { toString(): string };
            }
          )?.text?.toString(),
        ).toBe("1 / 2");
        expect(
          (
            surface.getElementById(slideNumB) as {
              text?: { toString(): string };
            }
          )?.text?.toString(),
        ).toBe("2 / 2");

        controller.reorderFrames([fx.frameB], 0);
        expect(
          (
            surface.getElementById(slideNumB) as {
              text?: { toString(): string };
            }
          )?.text?.toString(),
        ).toBe("1 / 2");
        expect(
          (
            surface.getElementById(slideNumA) as {
              text?: { toString(): string };
            }
          )?.text?.toString(),
        ).toBe("2 / 2");

        // Hidden frames must be skipped by slide numbering.
        fx.store.updateBlock(frameBModel, { hidden: true });
        controller.syncSlideNumberElements();
        expect(
          (
            surface.getElementById(slideNumA) as {
              text?: { toString(): string };
            }
          )?.text?.toString(),
        ).toBe("1 / 1");
        fx.store.updateBlock(frameBModel, { hidden: false });
        controller.reorderFrames([fx.frameA], 0);

        // 2. createSlideFromLayout inserts a new slide with layout elements + updated numbers.
        const contentLayout: PresentationLayoutSnapshot = {
          id: "content",
          role: "content",
          title: "Content Slide",
          width: 1280,
          height: 720,
          background: "#ffffff",
          elements: [
            {
              id: "tpl-chrome",
              kind: "surface-element",
              type: "shape",
              relativeRect: [0, 0, 1280, 12],
              deckRole: "master-chrome",
              props: {
                shapeType: "rect",
                fillColor: "#2563eb",
                strokeColor: "#2563eb",
                filled: true,
              },
            },
            {
              id: "tpl-num",
              kind: "surface-element",
              type: "text",
              relativeRect: [1200, 680, 60, 24],
              deckRole: "slide-number",
              props: {},
              text: "0 / 0",
            },
          ],
        };

        const created = controller.createSlideFromLayout(
          contentLayout,
          "content",
        );
        expect(created).not.toBeNull();
        expect(created?.props.slideLayout).toBe("content");
        expect(created?.childIds.length).toBe(2);
        expect(
          (
            surface.getElementById(slideNumA) as {
              text?: { toString(): string };
            }
          )?.text?.toString(),
        ).toBe("1 / 3");
        expect(
          (
            surface.getElementById(slideNumB) as {
              text?: { toString(): string };
            }
          )?.text?.toString(),
        ).toBe("2 / 3");
        const createdNum = created!.childIds
          .map(
            (id) =>
              surface.getElementById(id) as {
                deckRole?: string;
                text?: { toString(): string };
              },
          )
          .find((el) => el?.deckRole === "slide-number");
        expect(createdNum?.text?.toString()).toBe("3 / 3");

        // 3. applyPresentationTemplate swaps master chrome & deckMeta atomically,
        // preserves user-authored elements, and reverts cleanly in 1 Undo step.
        const executivePayload: PresentationTemplateApplyPayload = {
          deckMeta: {
            templateId: "myoxus-executive-16x9",
            templateVersion: "1.0.0",
            aspectRatio: "16:9",
            slideSize: { width: 1280, height: 720 },
          },
          layouts: [
            {
              id: "title",
              role: "title",
              title: "Executive Title",
              width: 1280,
              height: 720,
              background: "#0f172a",
              elements: [
                {
                  id: "exec-bar",
                  kind: "surface-element",
                  type: "shape",
                  relativeRect: [0, 0, 1280, 18],
                  deckRole: "master-chrome",
                  props: {
                    shapeType: "rect",
                    fillColor: "#38bdf8",
                    strokeColor: "#38bdf8",
                    filled: true,
                  },
                },
                {
                  id: "exec-num",
                  kind: "surface-element",
                  type: "text",
                  relativeRect: [1200, 680, 60, 24],
                  deckRole: "slide-number",
                  props: {},
                  text: "1 / 1",
                },
              ],
            },
            {
              ...contentLayout,
              background: "#1e293b",
            },
          ],
        };

        expect(controller.applyPresentationTemplate(executivePayload)).toBe(
          true,
        );
        expect(controller.getSnapshot().deckMeta?.templateId).toBe(
          "myoxus-executive-16x9",
        );
        // Old master chrome removed; user shape preserved!
        expect(surface.hasElementById(oldMasterId)).toBe(false);
        expect(surface.hasElementById(userShapeId)).toBe(true);
        expect(frameAModel.childIds).toContain(userShapeId);
        expect(frameAModel.props.background).toBe("#0f172a");

        // Single-step Undo restores previous deckMeta, old master chrome, and user shape.
        fx.store.undo();
        expect(surface.props.presentationDeckMeta?.templateId).toBeUndefined();
        expect(surface.hasElementById(oldMasterId)).toBe(true);
        expect(surface.hasElementById(userShapeId)).toBe(true);
      } finally {
        unsub();
      }
    } finally {
      fx.workspace.dispose();
    }
  });

  test("updateNotes and toggleHidden sync collaboratively, renumber visible slides, and no-op in readonly", () => {
    const fx = createFixture("edgeless");
    try {
      const surface = getSurfaceBlock(fx.store)!;
      const frameAModel = fx.store.getBlock(fx.frameA)!
        .model as FrameBlockModel;
      const frameBModel = fx.store.getBlock(fx.frameB)!
        .model as FrameBlockModel;
      const slideNumA = surface.addElement({
        type: "text",
        xywh: "[340,260,50,24]",
        text: new (
          surface.yBlock.doc!.getText("snA").constructor as new (
            s?: string,
          ) => unknown
        )("1 / 2"),
        deckRole: "slide-number",
      } as never);
      const slideNumB = surface.addElement({
        type: "text",
        xywh: "[840,260,50,24]",
        text: new (
          surface.yBlock.doc!.getText("snB").constructor as new (
            s?: string,
          ) => unknown
        )("2 / 2"),
        deckRole: "slide-number",
      } as never);
      fx.store.updateBlock(frameAModel, {
        childElementIds: { [slideNumA]: true },
      });
      fx.store.updateBlock(frameBModel, {
        childElementIds: { [slideNumB]: true },
      });

      const controller = new FrameNavigatorController(fx.editor);
      const unsub = controller.subscribe(() => {});
      try {
        controller.updateNotes(fx.frameA, "Opening talking points");
        expect(controller.getSnapshot().frames[0].notes).toBe(
          "Opening talking points",
        );
        expect(frameAModel.props.notes?.toString()).toBe(
          "Opening talking points",
        );

        // Collaborative update directly on Y.Text refreshes snapshot.
        frameAModel.props.notes?.replace(0, 7, "Welcome");
        expect(controller.getSnapshot().frames[0].notes).toBe(
          "Welcome talking points",
        );

        // toggleHidden hides frameA and immediately renumbers frameB to 1 / 1.
        controller.toggleHidden(fx.frameA);
        expect(controller.getSnapshot().frames[0].hidden).toBe(true);
        expect(
          (
            surface.getElementById(slideNumB) as {
              text?: { toString(): string };
            }
          )?.text?.toString(),
        ).toBe("1 / 1");

        // Readonly blocks both mutations cleanly.
        fx.store.readonly = true;
        controller.updateNotes(fx.frameA, "Blocked");
        controller.toggleHidden(fx.frameA);
        expect(controller.getSnapshot().frames[0].notes).toBe(
          "Welcome talking points",
        );
        expect(controller.getSnapshot().frames[0].hidden).toBe(true);
      } finally {
        unsub();
      }
    } finally {
      fx.workspace.dispose();
    }
  });

  test("setTransition and applyTransitionToAll persist transitions with single-step Undo and no-op in readonly", () => {
    const fx = createFixture("edgeless");
    try {
      const controller = new FrameNavigatorController(fx.editor);
      const unsub = controller.subscribe(() => {});
      try {
        controller.setTransition(fx.frameA, {
          type: "push",
          durationMs: 500,
          direction: "left",
        });
        expect(controller.getSnapshot().frames[0].transition).toEqual({
          type: "push",
          durationMs: 500,
          direction: "left",
        });
        expect(controller.getSnapshot().frames[1].transition).toBeUndefined();

        controller.applyTransitionToAll({ type: "fade", durationMs: 300 });
        expect(controller.getSnapshot().frames[0].transition).toEqual({
          type: "fade",
          durationMs: 300,
        });
        expect(controller.getSnapshot().frames[1].transition).toEqual({
          type: "fade",
          durationMs: 300,
        });

        // Single-step Undo reverts all frames back to pre-applyTransitionToAll state.
        fx.store.undo();
        const frameAModel = fx.store.getBlock(fx.frameA)!
          .model as FrameBlockModel;
        const frameBModel = fx.store.getBlock(fx.frameB)!
          .model as FrameBlockModel;
        expect(frameAModel.props.transition).toEqual({
          type: "push",
          durationMs: 500,
          direction: "left",
        });
        expect(frameBModel.props.transition).toBeUndefined();

        // Setting `none` clears the active transition.
        controller.setTransition(fx.frameA, { type: "none", durationMs: 0 });
        expect(controller.getSnapshot().frames[0].transition).toBeUndefined();

        // Readonly blocks transition mutations.
        fx.store.readonly = true;
        controller.applyTransitionToAll({ type: "zoom", durationMs: 800 });
        expect(controller.getSnapshot().frames[0].transition).toBeUndefined();
      } finally {
        unsub();
      }
    } finally {
      fx.workspace.dispose();
    }
  });

  test("prepareCloneData stamps morphKey on cloned frame descendants without mutating sources", () => {
    const fx = createFixture("edgeless");
    try {
      const surface = getSurfaceBlock(fx.store)!;
      const frameA = fx.store.getBlock(fx.frameA)!.model as FrameBlockModel;
      const plainShapeId = surface.addElement({
        type: "shape",
        shapeType: "rect",
        xywh: "[40,40,120,80]",
      });
      const keyedShapeId = surface.addElement({
        type: "shape",
        shapeType: "ellipse",
        xywh: "[200,40,100,100]",
        morphKey: "hero-orb",
      });
      fx.store.updateBlock(frameA, {
        childElementIds: {
          [plainShapeId]: true,
          [keyedShapeId]: true,
        },
      });
      const plainShape = surface.getElementById(plainShapeId)!;
      const keyedShape = surface.getElementById(keyedShapeId)!;

      const snapshot = prepareCloneData(
        [frameA, plainShape, keyedShape],
        { ...fx.editor.std, store: fx.store } as unknown as BlockStdScope,
        { stampFrameMorphKeys: true },
      );

      const plainClone = snapshot.find(
        (entry) => !("flavour" in entry) && entry.id === plainShapeId,
      );
      const keyedClone = snapshot.find(
        (entry) => !("flavour" in entry) && entry.id === keyedShapeId,
      );

      expect(plainClone).toBeDefined();
      expect(keyedClone).toBeDefined();
      expect((plainClone as Record<string, unknown>).morphKey).toBe(
        plainShapeId,
      );
      expect((keyedClone as Record<string, unknown>).morphKey).toBe("hero-orb");
      // Source element remains untouched.
      expect(
        (plainShape as unknown as { morphKey?: string }).morphKey,
      ).toBeUndefined();
      expect((keyedShape as unknown as { morphKey?: string }).morphKey).toBe(
        "hero-orb",
      );
    } finally {
      fx.workspace.dispose();
    }
  });

  test("applyPresentationTemplate adapts light-to-dark text contrast, keeps slide-number above user content, and preserves single-step Undo/Redo", () => {
    const fx = createFixture("edgeless", [
      EdgelessTextBlockSchemaExtension,
      ParagraphBlockSchemaExtension,
    ]);
    try {
      const surface = getSurfaceBlock(fx.store)!;
      const frameA = fx.store.getBlock(fx.frameA)!.model as FrameBlockModel;
      const etxtId = fx.store.addBlock(
        "myoxus:edgeless-text",
        {
          xywh: "[60,80,400,120]",
          color: "#0f172a",
          index: "a5",
        } as never,
        surface.id,
      );
      const paraId = fx.store.addBlock(
        "myoxus:paragraph",
        {
          text: new Text([
            { insert: "Dark heading", attributes: { color: "#0f172a" } },
          ] as never),
        } as never,
        etxtId,
      );
      fx.store.updateBlock(frameA, {
        background: "#f8fafc",
        slideLayout: "title",
        childElementIds: { [etxtId]: true },
      });
      fx.store.captureSync();

      const controller = new FrameNavigatorController(fx.editor);
      const applied = controller.applyPresentationTemplate({
        deckMeta: {
          templateId: "exec",
          aspectRatio: "16:9",
          theme: {
            primaryColor: "#2563eb",
            accentColor: "#d97706",
            backgroundColor: "#0f172a",
            textColor: "#f8fafc",
            bodyFont: "Inter",
          },
        },
        layouts: [
          {
            id: "title",
            role: "title",
            title: "Title",
            width: 960,
            height: 540,
            background: "#0f172a",
            elements: [
              {
                id: "bg-bar",
                kind: "surface-element",
                type: "shape",
                relativeRect: [0, 0, 12, 540],
                deckRole: "master-chrome",
                props: {
                  shapeType: "rect",
                  fillColor: "#2563eb",
                  filled: true,
                },
              },
              {
                id: "snum",
                kind: "surface-element",
                type: "text",
                relativeRect: [880, 500, 60, 24],
                deckRole: "slide-number",
                props: { color: "#f8fafc", fontSize: 12 },
                text: "1 / 1",
              },
            ],
          },
        ],
      });
      expect(applied).toBe(true);

      const etxtModel = fx.store.getBlock(etxtId)!.model as unknown as {
        props: { color: string; index: string };
      };
      const paraModel = fx.store.getBlock(paraId)!.model as unknown as {
        props: { text: Text };
      };
      // Dark text on dark #0f172a background must be remapped to high-contrast light text.
      expect(etxtModel.props.color).toBe("#f8fafc");
      const paraDelta = paraModel.props.text.yText.toDelta() as Array<{
        attributes?: { color?: string };
      }>;
      expect(paraDelta[0]?.attributes?.color).toBe("#f8fafc");

      // Slide-number z-index must sit strictly ABOVE retained user text, while master-chrome sits BELOW.
      const updatedFrameA = fx.store.getBlock(fx.frameA)!
        .model as FrameBlockModel;
      const chromeEl = updatedFrameA.childIds
        .map((id) => surface.getElementById(id))
        .find(
          (el) =>
            (el as { deckRole?: string } | undefined)?.deckRole ===
            "master-chrome",
        );
      const slideNumEl = updatedFrameA.childIds
        .map((id) => surface.getElementById(id))
        .find(
          (el) =>
            (el as { deckRole?: string } | undefined)?.deckRole ===
            "slide-number",
        );
      expect(chromeEl).toBeDefined();
      expect(slideNumEl).toBeDefined();
      expect(chromeEl!.index < etxtModel.props.index).toBe(true);
      expect(slideNumEl!.index > etxtModel.props.index).toBe(true);

      // Single-step Undo reverts design switch + text contrast atomically and Redo restores it.
      fx.store.undo();
      expect(etxtModel.props.color).toBe("#0f172a");
      fx.store.redo();
      expect(etxtModel.props.color).toBe("#f8fafc");
    } finally {
      fx.workspace.dispose();
    }
  });

  test("createSlideFromLayout reconstructs myoxus:table cells as real Y.Text instances", () => {
    const fx = createFixture("edgeless", [
      EdgelessTextBlockSchemaExtension,
      TableBlockSchemaExtension,
    ]);
    try {
      const controller = new FrameNavigatorController(fx.editor);
      const created = controller.createSlideFromLayout({
        id: "table",
        role: "table",
        title: "Data Table",
        width: 960,
        height: 540,
        background: "#ffffff",
        elements: [
          {
            id: "etxt-tbl",
            kind: "block",
            type: "myoxus:edgeless-text",
            relativeRect: [60, 120, 840, 320],
            props: { color: "#0f172a" },
            richChildren: [
              {
                flavour: "myoxus:table",
                props: {
                  "rows.r1.rowId": "r1",
                  "rows.r1.order": "a0",
                  "columns.c1.columnId": "c1",
                  "columns.c1.order": "a0",
                  "cells.r1:c1.text": "Revenue",
                },
                tableCellDeltas: {
                  "r1:c1": [{ insert: "Revenue", attributes: { bold: true } }],
                },
              },
            ],
          },
        ],
      });
      expect(created).not.toBeNull();
      const tables = fx.store.getBlocksByFlavour("myoxus:table");
      expect(tables).toHaveLength(1);
      const tableModel = tables[0]!.model as unknown as {
        props: { cells: Record<string, { text?: Text }> };
      };
      const cellText = tableModel.props.cells["r1:c1"]?.text;
      expect(cellText).toBeInstanceOf(Text);
      expect(cellText?.toString()).toBe("Revenue");
      expect(cellText?.yText.toDelta()).toEqual([
        { insert: "Revenue", attributes: { bold: true } },
      ]);
    } finally {
      fx.workspace.dispose();
    }
  });

  test("createSlideFromLayout orders nested groups bottom-up and keeps grouped children out of frame.childIds", () => {
    const fx = createFixture("edgeless");
    try {
      const controller = new FrameNavigatorController(fx.editor);
      const surface = getSurfaceBlock(fx.store)!;
      const created = controller.createSlideFromLayout({
        id: "grouped",
        role: "content",
        title: "Grouped",
        width: 960,
        height: 540,
        background: "#ffffff",
        elements: [
          {
            id: "outer-group",
            kind: "surface-element",
            type: "group",
            relativeRect: [0, 0, 400, 300],
            props: { title: "Outer" },
            groupChildIds: ["inner-group"],
          },
          {
            id: "inner-group",
            kind: "surface-element",
            type: "group",
            relativeRect: [0, 0, 200, 150],
            props: { title: "Inner" },
            groupChildIds: ["leaf-shape"],
          },
          {
            id: "leaf-shape",
            kind: "surface-element",
            type: "shape",
            relativeRect: [20, 20, 120, 80],
            props: { shapeType: "rect", fillColor: "#2563eb", filled: true },
          },
        ],
      });
      expect(created).not.toBeNull();
      // Only the top-level outer group should belong to frame.childIds.
      expect(created!.childIds).toHaveLength(1);
      const outer = surface.getElementById(
        created!.childIds[0]!,
      ) as unknown as {
        type: string;
        children: { keys: () => IterableIterator<string> };
      };
      expect(outer?.type).toBe("group");
      const innerIds = Array.from(outer.children.keys());
      expect(innerIds).toHaveLength(1);
      const inner = surface.getElementById(innerIds[0]!) as unknown as {
        type: string;
        children: { keys: () => IterableIterator<string> };
      };
      expect(inner?.type).toBe("group");
      expect(Array.from(inner.children.keys())).toHaveLength(1);
    } finally {
      fx.workspace.dispose();
    }
  });

  test("applyPresentationTemplate skips fixed textProtection, opaque notes/table cells, and nested frames", () => {
    const fx = createFixture("edgeless", [
      EdgelessTextBlockSchemaExtension,
      ParagraphBlockSchemaExtension,
      TableBlockSchemaExtension,
      NoteBlockSchemaExtension,
    ]);
    try {
      const controller = new FrameNavigatorController(fx.editor);
      const surface = getSurfaceBlock(fx.store)!;
      const frameA = fx.store.getBlock(fx.frameA)!.model as FrameBlockModel;

      const etxtId = fx.store.addBlock(
        "myoxus:edgeless-text",
        {
          xywh: "[40,40,300,120]",
          color: "#0f172a",
          index: "a5",
        } as never,
        surface.id,
      );
      const fixedParaId = fx.store.addBlock(
        "myoxus:paragraph",
        {
          text: new Text([
            { insert: "Protected", attributes: { color: "#0f172a" } },
          ] as never),
          textProtection: "fixed",
        } as never,
        etxtId,
      );

      const tableId = fx.store.addBlock(
        "myoxus:table",
        {
          rows: { r1: { rowId: "r1", order: "a0" } },
          columns: { c1: { columnId: "c1", order: "a0" } },
          cells: {
            "r1:c1": {
              text: new Text([
                { insert: "Shaded", attributes: { color: "#0f172a" } },
              ] as never),
              backgroundColor: "#ffffff",
            },
          },
        } as never,
        etxtId,
      );

      const noteId = fx.store.addBlock(
        "myoxus:note",
        {
          xywh: "[40,200,300,140]",
          background: "#ffffff",
          index: "a6",
        } as never,
        fx.store.root!.id,
      );
      const noteParaId = fx.store.addBlock(
        "myoxus:paragraph",
        {
          text: new Text([
            { insert: "Card text", attributes: { color: "#0f172a" } },
          ] as never),
        } as never,
        noteId,
      );

      fx.store.updateBlock(frameA, {
        childElementIds: { [etxtId]: true, [noteId]: true },
      });

      const applied = controller.applyPresentationTemplate({
        deckMeta: {
          templateId: "dark",
          templateVersion: "1.0.0",
          aspectRatio: "16:9",
          theme: { backgroundColor: "#0f172a", textColor: "#f8fafc" },
        },
        layouts: [
          {
            id: "content",
            role: "content",
            title: "Content",
            width: 960,
            height: 540,
            background: "#0f172a",
            elements: [],
          },
        ],
      });
      expect(applied).toBe(true);

      // Fixed-protection paragraph retains its original color.
      const fixedPara = fx.store.getBlock(fixedParaId)!.model as unknown as {
        props: { text: Text };
      };
      expect(
        (
          fixedPara.props.text.yText.toDelta() as Array<{
            attributes?: { color?: string };
          }>
        )[0]?.attributes?.color,
      ).toBe("#0f172a");

      // Table cell with opaque white background retains dark text.
      const tableModel = fx.store.getBlock(tableId)!.model as unknown as {
        props: { cells: Record<string, { text: Text }> };
      };
      expect(
        (
          tableModel.props.cells["r1:c1"]!.text.yText.toDelta() as Array<{
            attributes?: { color?: string };
          }>
        )[0]?.attributes?.color,
      ).toBe("#0f172a");

      // Opaque white note retains dark text on its white card.
      const notePara = fx.store.getBlock(noteParaId)!.model as unknown as {
        props: { text: Text };
      };
      expect(
        (
          notePara.props.text.yText.toDelta() as Array<{
            attributes?: { color?: string };
          }>
        )[0]?.attributes?.color,
      ).toBe("#0f172a");
    } finally {
      fx.workspace.dispose();
    }
  });

  test("materializes root-parented notes, expands master group children, respects table headerRows & column precedence, and skips dangling connectors", () => {
    const fx = createFixture("edgeless", [
      EdgelessTextBlockSchemaExtension,
      ParagraphBlockSchemaExtension,
      TableBlockSchemaExtension,
      NoteBlockSchemaExtension,
    ]);
    try {
      const controller = new FrameNavigatorController(fx.editor);
      const surface = getSurfaceBlock(fx.store)!;

      // Creating a slide with a `myoxus:note` block and a dangling bound connector
      // must attach the note under `root.id` without SchemaValidateError and drop the dangling connector.
      const created = controller.createSlideFromLayout(
        {
          id: "note-layout",
          role: "content",
          title: "Note Layout",
          width: 960,
          height: 540,
          background: "#ffffff",
          elements: [
            {
              id: "note-1",
              kind: "block",
              type: "myoxus:note",
              relativeRect: [40, 40, 320, 180],
              props: { background: "#ffffff" },
              richChildren: [
                {
                  flavour: "myoxus:paragraph",
                  props: {},
                  delta: [{ insert: "Note body" }],
                },
              ],
            },
            {
              id: "dangling-conn",
              kind: "surface-element",
              type: "connector",
              relativeRect: [0, 0, 100, 100],
              props: {},
              connectorEndpoints: {
                sourceId: "missing-box",
                sourcePosition: [1, 0.5],
                targetPosition: [400, 200],
              },
            },
          ],
        },
        "note-layout",
      );
      expect(created).not.toBeNull();
      const createdNoteIds = Object.keys(created!.props.childElementIds ?? {});
      expect(createdNoteIds.length).toBe(1);
      const noteBlock = fx.store.getBlock(createdNoteIds[0]!);
      expect(noteBlock?.model.flavour).toBe("myoxus:note");
      expect(noteBlock?.model.parent?.id).toBe(fx.store.root!.id);
      expect(surface.elementModels.some((el) => el.type === "connector")).toBe(
        false,
      );

      // Add a table with headerRows: 1 + column opaque bg over transparent row bg,
      // plus a protected fixed-text master block that must not be orphaned on switch.
      const etxtId = fx.store.addBlock(
        "myoxus:edgeless-text",
        { xywh: "[40,260,420,180]", index: "a4" } as never,
        surface.id,
      );
      const tableId = fx.store.addBlock(
        "myoxus:table",
        {
          headerRows: 1,
          rows: {
            r1: { rowId: "r1", order: "a0" },
            r2: { rowId: "r2", order: "a1", backgroundColor: "transparent" },
          },
          columns: {
            c1: { columnId: "c1", order: "a0", backgroundColor: "#ffffff" },
            c2: { columnId: "c2", order: "a1" },
          },
          cells: {
            "r1:c2": {
              text: new Text([
                { insert: "Header", attributes: { color: "#0f172a" } },
              ] as never),
            },
            "r2:c1": {
              text: new Text([
                { insert: "OpaqueCol", attributes: { color: "#0f172a" } },
              ] as never),
            },
            "r2:c2": {
              text: new Text([
                { insert: "Plain", attributes: { color: "#0f172a" } },
              ] as never),
            },
          },
        } as never,
        etxtId,
      );
      const fixedMasterId = fx.store.addBlock(
        "myoxus:edgeless-text",
        {
          xywh: "[40,470,200,30]",
          index: "a5",
          deckRole: "master-chrome",
        } as never,
        surface.id,
      );
      fx.store.addBlock(
        "myoxus:paragraph",
        {
          text: new Text("Locked footer"),
          textProtection: "fixed",
        } as never,
        fixedMasterId,
      );
      fx.store.updateBlock(created!, {
        childElementIds: {
          ...created!.props.childElementIds,
          [etxtId]: true,
          [fixedMasterId]: true,
        },
      });

      const applied = controller.applyPresentationTemplate({
        deckMeta: {
          templateId: "dark-grouped",
          templateVersion: "1.0.0",
          aspectRatio: "16:9",
          theme: { backgroundColor: "#0f172a", textColor: "#f8fafc" },
        },
        layouts: [
          {
            id: "note-layout",
            role: "content",
            title: "Dark Grouped",
            width: 960,
            height: 540,
            background: "#0f172a",
            elements: [
              {
                id: "mc-child-1",
                kind: "surface-element",
                type: "shape",
                relativeRect: [0, 0, 960, 12],
                props: {
                  shapeType: "rect",
                  fillColor: "#38bdf8",
                  filled: true,
                },
              },
              {
                id: "mc-group",
                kind: "surface-element",
                type: "group",
                deckRole: "master-chrome",
                relativeRect: [0, 0, 960, 12],
                props: {},
                groupChildIds: ["mc-child-1"],
              },
            ],
          },
        ],
      });
      expect(applied).toBe(true);

      // Master group whose child lacked per-child deckRole must be materialized
      // on every slide (fixture frameA, frameB, and `created`).
      const groups = surface.elementModels.filter((el) => el.type === "group");
      expect(groups.length).toBe(3);
      const createdGroups = groups.filter(
        (el) => created!.props.childElementIds?.[el.id] === true,
      );
      expect(createdGroups.length).toBe(1);
      // Fixed-text master block was not deleted and stayed attached to the frame.
      expect(fx.store.getBlock(fixedMasterId)).toBeDefined();
      expect(created!.props.childElementIds?.[fixedMasterId]).toBe(true);

      const tbl = fx.store.getBlock(tableId)!.model as unknown as {
        props: { cells: Record<string, { text: Text }> };
      };
      const cellColor = (key: string) =>
        (
          tbl.props.cells[key]!.text.yText.toDelta() as Array<{
            attributes?: { color?: string };
          }>
        )[0]?.attributes?.color;
      // Header row (`r1:c2`) and opaque column (`r2:c1`) keep dark text;
      // transparent plain cell (`r2:c2`) adapts to light text on dark slide.
      expect(cellColor("r1:c2")).toBe("#0f172a");
      expect(cellColor("r2:c1")).toBe("#0f172a");
      expect(cellColor("r2:c2")).toBe("#f8fafc");

      // Switching templates a second time when a master-chrome group owns an
      // untagged `myoxus:edgeless-text` child must not crash on stale in-txn lookups.
      const mcEtxtId = fx.store.addBlock(
        "myoxus:edgeless-text",
        {
          xywh: "[40,490,200,24]",
          color: "#0f172a",
          index: "a9",
        } as never,
        surface.id,
      );
      const mcGroupId = surface.addElement({
        type: "group",
        deckRole: "master-chrome",
        children: new Y.Map([[mcEtxtId, true]]),
        index: "aa",
      } as never);
      fx.store.updateBlock(created!, {
        childElementIds: {
          ...created!.props.childElementIds,
          [mcGroupId]: true,
        },
      });
      const switchedAgain = controller.applyPresentationTemplate({
        deckMeta: {
          templateId: "dark-second",
          templateVersion: "2.0.0",
          aspectRatio: "16:9",
          theme: { backgroundColor: "#0f172a", textColor: "#f8fafc" },
        },
        layouts: [
          {
            id: "note-layout",
            role: "content",
            title: "Dark Second",
            width: 960,
            height: 540,
            background: "#0f172a",
            elements: [],
          },
        ],
      });
      expect(switchedAgain).toBe(true);
      expect(fx.store.getBlock(mcEtxtId)).toBeUndefined();
      expect(surface.getElementById(mcGroupId)).toBeNull();
    } finally {
      fx.workspace.dispose();
    }
  });

  test("legacy hydrated frames omit synthetic a0 default, persist all keys on reorder/create, preserve cross-bucket overlay groups and backdrop z-order, and persist bookmark morphKey/deckRole", () => {
    const fx = createFixture();
    try {
      const surface = fx.store.getBlocksByFlavour("myoxus:surface")[0]!
        .model as unknown as {
        id: string;
        elementModels: Array<{
          id: string;
          type: string;
          index: string;
          deckRole?: string;
          children?: Y.Map<boolean>;
          source?: { id?: string };
        }>;
      };

      // Build a persisted Yjs snapshot with 3 legacy frames lacking `prop:presentationIndex`.
      const frameA = fx.store.getBlock(fx.frameA)!.model;
      const frameB = fx.store.getBlock(fx.frameB)!.model;
      const frameCId = fx.store.addBlock(
        "myoxus:frame",
        {
          title: new Text("Legacy 3"),
          xywh: "[2000,0,800,600]",
        } as never,
        surface.id,
      );
      frameA.yBlock.delete("prop:presentationIndex");
      frameB.yBlock.delete("prop:presentationIndex");
      fx.store
        .getBlock(frameCId)!
        .model.yBlock.delete("prop:presentationIndex");

      const legacyUpdate = Y.encodeStateAsUpdate(fx.store.spaceDoc);

      // Hydrate a brand-new Store from the persisted legacy Yjs update.
      const fx2 = createFixture("edgeless", [BookmarkBlockSchemaExtension]);
      try {
        const freshDoc = fx2.workspace.createDoc("legacy-rehydrated");
        Y.applyUpdate(freshDoc.spaceDoc, legacyUpdate);
        freshDoc.load();
        const freshStore = freshDoc.getStore();
        const hydratedFrames = freshStore
          .getBlocksByFlavour("myoxus:frame")
          .map((b) => b.model as FrameBlockModel);
        expect(hydratedFrames).toHaveLength(3);
        for (const f of hydratedFrames) {
          expect(f.props.presentationIndex).toBeUndefined();
          expect(f.yBlock.get("prop:presentationIndex")).toBeUndefined();
        }

        // Setting morphKey/deckRole on non-core GfxCompatible blocks (`myoxus:bookmark`) must persist to Yjs.
        const freshSurface =
          freshStore.getBlocksByFlavour("myoxus:surface")[0]!.model;
        const bookmarkId = freshStore.addBlock(
          "myoxus:bookmark",
          { url: "https://myoxus.example", xywh: "[0,0,300,120]" } as never,
          freshSurface.id,
        );
        const bookmark = freshStore.getBlock(bookmarkId)!.model as unknown as {
          morphKey?: string;
          deckRole?: string;
          yBlock: Y.Map<unknown>;
        };
        freshStore.updateBlock(
          bookmark as never,
          {
            morphKey: "bm-hero",
            deckRole: "master-chrome",
          } as never,
        );
        expect(bookmark.yBlock.get("prop:morphKey")).toBe("bm-hero");
        expect(bookmark.yBlock.get("prop:deckRole")).toBe("master-chrome");
      } finally {
        fx2.workspace.dispose();
      }

      // Reordering a legacy deck must persist `prop:presentationIndex` on Slide 1 as well.
      const controller = new FrameNavigatorController(fx.editor);
      controller.reorderFrames([frameCId], 1);
      for (const id of [fx.frameA, frameCId, fx.frameB]) {
        const persisted = fx.store
          .getBlock(id)!
          .model.yBlock.get("prop:presentationIndex");
        expect(typeof persisted).toBe("string");
      }

      // Cross-bucket overlay group + chrome-before-backdrop ordering + connector-to-group.
      const applied = controller.applyPresentationTemplate({
        deckMeta: {
          templateId: "cross-bucket-zorder",
          templateVersion: "1.0.0",
          aspectRatio: "16:9",
        },
        layouts: [
          {
            id: "default",
            role: "content",
            title: "Cross Bucket",
            width: 800,
            height: 600,
            background: "#ffffff",
            elements: [
              // Chrome intentionally listed BEFORE backdrop in raw array.
              {
                id: "chrome-bar",
                kind: "surface-element",
                type: "shape",
                deckRole: "master-chrome",
                relativeRect: [0, 0, 800, 20],
                props: {
                  shapeType: "rect",
                  fillColor: "#2563eb",
                  filled: true,
                },
              },
              {
                id: "chrome-group",
                kind: "surface-element",
                type: "group",
                deckRole: "master-chrome",
                relativeRect: [0, 0, 800, 20],
                props: {},
                groupChildIds: ["chrome-bar"],
              },
              {
                id: "group-conn",
                kind: "surface-element",
                type: "connector",
                deckRole: "master-chrome",
                relativeRect: [0, 20, 100, 10],
                props: { strokeColor: "#2563eb" },
                connectorEndpoints: {
                  sourceId: "chrome-group",
                  sourcePosition: [0.5, 1],
                  targetPosition: [400, 80],
                },
              },
              {
                id: "backdrop-fill",
                kind: "surface-element",
                type: "shape",
                deckRole: "master-backdrop",
                relativeRect: [0, 0, 800, 600],
                props: {
                  shapeType: "rect",
                  fillColor: "#f8fafc",
                  filled: true,
                },
              },
              {
                id: "footer-pill",
                kind: "surface-element",
                type: "shape",
                deckRole: "master-chrome",
                relativeRect: [720, 560, 60, 24],
                props: {
                  shapeType: "rect",
                  fillColor: "#e2e8f0",
                  filled: true,
                },
              },
              {
                id: "overlay-num-group",
                kind: "surface-element",
                type: "group",
                deckRole: "slide-number",
                relativeRect: [720, 560, 60, 24],
                props: {},
                groupChildIds: ["footer-pill"],
              },
            ],
          },
        ],
      });
      expect(applied).toBe(true);

      const frameAModel = fx.store.getBlock(fx.frameA)!
        .model as FrameBlockModel;
      const frameAChildren = frameAModel.props.childElementIds ?? {};
      const els = surface.elementModels;
      const backdropEl = els.find(
        (el) => el.deckRole === "master-backdrop" && frameAChildren[el.id],
      );
      const chromeGrp = els.find(
        (el) =>
          el.type === "group" &&
          el.deckRole === "master-chrome" &&
          frameAChildren[el.id],
      );
      const groupConn = els.find(
        (el) => el.type === "connector" && frameAChildren[el.id],
      );
      const overlayGrp = els.find(
        (el) =>
          el.type === "group" &&
          el.deckRole === "slide-number" &&
          frameAChildren[el.id],
      );

      expect(backdropEl).toBeDefined();
      expect(chromeGrp).toBeDefined();
      expect(groupConn).toBeDefined();
      expect(overlayGrp).toBeDefined();
      // Backdrop must sort strictly below chrome regardless of input array order.
      expect(backdropEl!.index < chromeGrp!.index).toBe(true);
      // Connector attached to chrome group resolved its remapped target ID.
      expect(groupConn!.source?.id).toBe(chromeGrp!.id);
      // Overlay group retained its cross-bucket child and did NOT duplicate it on the frame.
      const overlayChildIds = Array.from(overlayGrp!.children?.keys() ?? []);
      expect(overlayChildIds).toHaveLength(1);
      expect(frameAChildren[overlayChildIds[0]!]).toBeUndefined();
    } finally {
      fx.workspace.dispose();
    }
  });

  test("ignores unsupported surface element types and wraps nested frame/callout Text props safely", () => {
    const fx = createFixture("edgeless");
    try {
      const ctrl = new FrameNavigatorController(fx.editor);
      const surface = fx.store.getBlock(fx.surfaceId)!.model as any;

      const createdFrame = ctrl.createSlideFromLayout(
        {
          id: "layout-safe",
          title: "Safe Layout",
          role: "content",
          width: 1280,
          height: 720,
          background: "#ffffff",
          elements: [
            {
              id: "bad-surface",
              kind: "surface-element",
              type: "mindmap",
              deckRole: "master-chrome",
              relativeRect: [0, 0, 200, 100],
              props: {},
            },
            {
              id: "nested-frame",
              kind: "block",
              type: "myoxus:frame",
              deckRole: "master-chrome",
              relativeRect: [100, 100, 300, 200],
              props: {
                title: "Nested Box",
                notes: "Nested Notes",
                childElementIds: { "stale-id": true },
              },
            },
          ],
        },
        "layout-safe",
      );

      expect(createdFrame).not.toBeNull();
      expect(
        surface.elementModels.some((el: any) => el.type === "mindmap"),
      ).toBe(false);
      const nestedFrame = Object.keys(createdFrame!.props.childElementIds ?? {})
        .map((id) => fx.store.getBlock(id)?.model)
        .find((m) => m?.flavour === "myoxus:frame") as
        FrameBlockModel | undefined;
      expect(nestedFrame).toBeDefined();
      expect(nestedFrame!.props.title?.toString()).toBe("Nested Box");
      expect(nestedFrame!.props.notes?.toString()).toBe("Nested Notes");
      expect(Object.keys(nestedFrame!.props.childElementIds ?? {})).toEqual([]);
    } finally {
      fx.workspace.dispose();
    }
  });

  test("applyPresentationTemplate adapts text contrast against opaque master-chrome panels under each element", () => {
    const fx = createFixture();
    try {
      const surface = fx.store.getBlocksByFlavour("myoxus:surface")[0]
        .model as any;
      const frame = fx.store.getBlock(fx.frameA)!.model as FrameBlockModel;
      const [fx0, fy0] = JSON.parse(frame.xywh) as [
        number,
        number,
        number,
        number,
      ];

      const leftTextId = surface.addElement({
        type: "text",
        xywh: JSON.stringify([fx0 + 40, fy0 + 160, 220, 60]),
        text: new Y.Text("Over Dark Panel"),
        color: "#111827",
      });
      const rightTextId = surface.addElement({
        type: "text",
        xywh: JSON.stringify([fx0 + 440, fy0 + 160, 220, 60]),
        text: new Y.Text("Over Light Canvas"),
        color: "#111827",
      });
      fx.store.updateBlock(frame, {
        childElementIds: {
          ...frame.props.childElementIds,
          [leftTextId]: true,
          [rightTextId]: true,
        },
      });

      const controller = new FrameNavigatorController(fx.editor);
      const applied = controller.applyPresentationTemplate({
        deckMeta: {
          templateId: "split-panel-contrast",
          templateVersion: "1.0.0",
          aspectRatio: "16:9",
          theme: {
            backgroundColor: "#ffffff",
            textColor: "#111827",
          },
        },
        layouts: [
          {
            id: "title",
            role: "title",
            title: "Title Slide",
            width: 800,
            height: 600,
            background: "#ffffff",
            elements: [
              {
                id: "dark-left-panel",
                kind: "surface-element",
                type: "shape",
                deckRole: "master-chrome",
                relativeRect: [0, 0, 320, 600],
                props: {
                  shapeType: "rect",
                  filled: true,
                  fillColor: "#1f3a52",
                },
              },
            ],
          },
        ],
      });

      expect(applied).toBe(true);
      const leftEl = surface.getElementById(leftTextId) as { color?: string };
      const rightEl = surface.getElementById(rightTextId) as { color?: string };
      // Text sitting over the dark #1f3a52 master panel must flip to light ink,
      // while text sitting over the white #ffffff canvas stays dark.
      expect(leftEl.color).toBe("#f8fafc");
      expect(rightEl.color).toBe("#111827");
    } finally {
      fx.workspace.dispose();
    }
  });
});
