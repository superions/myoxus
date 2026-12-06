// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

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
  DefaultTheme,
  type FrameBlockModel,
  FrameBlockSchemaExtension,
  RootBlockSchemaExtension,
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

import { FrameNavigatorController } from "../frame-navigator-controller";

function createFixture(mode: "page" | "edgeless" = "edgeless") {
  const workspace = new TestWorkspace();
  workspace.storeExtensions = [
    RootBlockSchemaExtension,
    SurfaceBlockSchemaExtension,
    FrameBlockSchemaExtension,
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
});
