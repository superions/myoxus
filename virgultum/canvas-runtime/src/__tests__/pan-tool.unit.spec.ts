import { EdgelessLegacySlotIdentifier } from "@virgultum/canvas-runtime/surface";
import { MouseButton } from "@virgultum/core/runtime/gfx";
import { afterEach, describe, expect, test, vi } from "vitest";

import { PanTool } from "../tools/pan-tool.js";
import { wheelCanvas } from "../tool/panning-utils.js";

type PointerDownHandler = (event: {
  raw: {
    button: number;
    preventDefault: () => void;
  };
}) => unknown;

const mockRaf = () => {
  let callback: FrameRequestCallback | undefined;
  const requestAnimationFrameMock = vi
    .fn()
    .mockImplementation((cb: FrameRequestCallback) => {
      callback = cb;
      return 1;
    });
  const cancelAnimationFrameMock = vi.fn();

  vi.stubGlobal("requestAnimationFrame", requestAnimationFrameMock);
  vi.stubGlobal("cancelAnimationFrame", cancelAnimationFrameMock);

  return {
    getCallback: () => callback,
    requestAnimationFrameMock,
    cancelAnimationFrameMock,
  };
};

const createToolFixture = (options?: {
  currentToolName?: string;
  currentToolOptions?: Record<string, unknown>;
}) => {
  const applyDeltaCenter = vi.fn();
  const selectionSet = vi.fn();
  let activeTool: unknown = null;
  const setTool = vi.fn().mockImplementation((toolCtor: unknown) => {
    activeTool = toolCtor === PanTool ? tool : null;
  });
  const navigatorSettingUpdated = {
    next: vi.fn(),
  };
  const currentToolName = options?.currentToolName;
  const currentToolOption = {
    toolType: currentToolName
      ? ({
          toolName: currentToolName,
        } as any)
      : undefined,
    options: options?.currentToolOptions,
  };

  const gfx = {
    viewport: {
      zoom: 2,
      applyDeltaCenter,
    },
    selection: {
      surfaceSelections: [{ elements: ["shape-1"] }],
      set: selectionSet,
    },
    tool: {
      currentTool$: {
        peek: () => activeTool,
      },
      currentToolOption$: {
        peek: () => currentToolOption,
      },
      setTool,
    },
    std: {
      get: (identifier: unknown) => {
        if (identifier === EdgelessLegacySlotIdentifier) {
          return { navigatorSettingUpdated };
        }
        return null;
      },
    },
    doc: {},
  };

  const tool = new PanTool(gfx as any);

  return {
    applyDeltaCenter,
    navigatorSettingUpdated,
    selectionSet,
    setTool,
    tool,
  };
};

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("PanTool", () => {
  test("flushes accumulated delta on dragEnd", () => {
    mockRaf();
    const { tool, applyDeltaCenter } = createToolFixture();

    tool.dragStart({ x: 100, y: 100 } as any);
    tool.dragMove({ x: 80, y: 60 } as any);
    tool.dragMove({ x: 70, y: 40 } as any);

    expect(applyDeltaCenter).not.toHaveBeenCalled();
    tool.dragEnd({} as any);

    expect(applyDeltaCenter).toHaveBeenCalledTimes(1);
    expect(applyDeltaCenter).toHaveBeenCalledWith(15, 30);
    expect(tool.panning$.value).toBe(false);
  });

  test("cancel in unmounted drops pending deltas", () => {
    mockRaf();
    const { tool, applyDeltaCenter } = createToolFixture();

    tool.dragStart({ x: 100, y: 100 } as any);
    tool.dragMove({ x: 80, y: 60 } as any);
    tool.unmounted();
    tool.dragEnd({} as any);

    expect(applyDeltaCenter).not.toHaveBeenCalled();
  });

  test("middle click temporary pan restores frameNavigator with restoredAfterPan and flushes pending pan delta", () => {
    mockRaf();
    const {
      tool,
      applyDeltaCenter,
      navigatorSettingUpdated,
      selectionSet,
      setTool,
    } = createToolFixture({
      currentToolName: "frameNavigator",
      currentToolOptions: { mode: "fit" },
    });

    const hooks: Partial<Record<"pointerDown", PointerDownHandler>> = {};
    (tool as any).eventTarget = {
      addHook: (eventName: "pointerDown", handler: PointerDownHandler) => {
        hooks[eventName] = handler;
      },
    };

    tool.mounted();

    const preventDefault = vi.fn();
    const pointerDown = hooks.pointerDown!;
    const ret = pointerDown({
      raw: {
        button: MouseButton.MIDDLE,
        preventDefault,
      },
    });

    expect(ret).toBe(false);
    expect(preventDefault).toHaveBeenCalledTimes(1);
    expect(navigatorSettingUpdated.next).not.toHaveBeenCalled();
    expect(setTool).toHaveBeenNthCalledWith(1, PanTool, {
      panning: true,
      returnToTool: "frameNavigator",
    });

    tool.dragStart({ x: 100, y: 100 } as any);
    tool.dragMove({ x: 60, y: 80 } as any);

    document.dispatchEvent(
      new PointerEvent("pointerup", { button: MouseButton.MIDDLE }),
    );

    expect(applyDeltaCenter).toHaveBeenCalledTimes(1);
    expect(applyDeltaCenter).toHaveBeenCalledWith(20, 10);
    expect(selectionSet).toHaveBeenCalledWith([{ elements: ["shape-1"] }]);
    expect(setTool).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({
        toolName: "frameNavigator",
      }),
      {
        mode: "fit",
        restoredAfterPan: true,
      },
    );
  });

  test("wheelCanvas pans horizontally on Shift+Wheel when deltaX is zero and preserves native deltaX", () => {
    const applyDeltaCenter = vi.fn();
    const viewportMoved = { next: vi.fn() };
    const viewport = {
      locked: false,
      zoom: 2,
      applyDeltaCenter,
      viewportMoved,
    } as any;
    const rect = new DOMRect(0, 0, 1000, 800);

    // External mouse Shift+Wheel emits deltaX=0, deltaY=120 -> horizontal pan.
    const extEvent = new WheelEvent("wheel", {
      deltaX: 0,
      deltaY: 120,
      shiftKey: true,
      cancelable: true,
    });
    if (!extEvent.shiftKey) {
      Object.defineProperty(extEvent, "shiftKey", { value: true });
    }
    wheelCanvas(viewport, extEvent, rect, false);
    expect(applyDeltaCenter).toHaveBeenLastCalledWith(60, 0);

    // Native horizontal Shift+Wheel with non-zero deltaX preserves deltaX.
    const nativeEvent = new WheelEvent("wheel", {
      deltaX: 40,
      deltaY: 0,
      shiftKey: true,
      cancelable: true,
    });
    if (!nativeEvent.shiftKey) {
      Object.defineProperty(nativeEvent, "shiftKey", { value: true });
    }
    wheelCanvas(viewport, nativeEvent, rect, false);
    expect(applyDeltaCenter).toHaveBeenLastCalledWith(20, 0);
  });
});
