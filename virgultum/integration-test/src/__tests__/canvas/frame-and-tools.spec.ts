import type { FrameBlockComponent } from "@virgultum/editor/blocks/frame";
import type { EdgelessRootBlockComponent } from "@virgultum/editor/blocks/root";
import {
  DefaultTool,
  type SurfaceBlockComponent,
} from "@virgultum/editor/blocks/surface";
import { PanTool } from "@virgultum/editor/gfx/pointer";
import { assertType } from "@virgultum/editor/global/utils";
import type { FrameBlockModel } from "@virgultum/editor/model";
import { Text } from "@virgultum/editor/store";
import { QuickToolIdentifier } from "@virgultum/editor/widgets/edgeless-toolbar";
import { beforeEach, describe, expect, test } from "vitest";

import {
  dispatchClick,
  dispatchDrag,
  flushFrame,
} from "../../harness/pointer.js";
import {
  getEdgelessRoot,
  getMountedSurface,
  insertTestNote,
  mountTestSession,
} from "../../harness/session.js";

describe("frame geometry and DefaultTool pointer actions", () => {
  let edgeless!: EdgelessRootBlockComponent;
  let surface!: SurfaceBlockComponent;
  let service!: EdgelessRootBlockComponent["service"];

  beforeEach(async () => {
    const dispose = await mountTestSession("edgeless");
    edgeless = getEdgelessRoot(window.doc, window.editor, "edgeless");
    surface = getMountedSurface(window.doc, window.editor);
    service = edgeless.service;
    edgeless.gfx.tool.setTool(DefaultTool);
    return dispose;
  });

  test("positions top-level and nested <myoxus-frame-title> elements in model space", async () => {
    const outerId = service.doc.addBlock(
      "myoxus:frame",
      { xywh: "[0,0,300,300]", title: new Text("Outer") },
      service.surface.id,
    );
    await flushFrame();

    const findTitle = (id: string) =>
      service.std.view.getBlock(id)?.querySelector("myoxus-frame-title");

    const outerTitle = findTitle(outerId);
    expect(outerTitle).not.toBeNull();
    const outerRect = outerTitle!.getBoundingClientRect();
    expect(outerRect.width).toBeGreaterThan(0);
    expect(outerRect.height).toBeGreaterThan(0);

    const [outerX, outerY] = service.viewport.toModelCoordFromClientCoord([
      outerRect.x,
      outerRect.y,
    ]);
    expect(outerX).toBeCloseTo(0);
    expect(outerY).toBeLessThan(0);

    const innerId = service.doc.addBlock(
      "myoxus:frame",
      { xywh: "[20,20,200,200]", title: new Text("Inner") },
      service.surface.id,
    );
    await flushFrame();

    const innerRect = findTitle(innerId)!.getBoundingClientRect();
    const [innerX, innerY] = service.viewport.toModelCoordFromClientCoord([
      innerRect.x,
      innerRect.y,
    ]);
    expect(innerX).toBeGreaterThan(20);
    expect(innerY).toBeGreaterThan(20);
  });

  test("populates externalXYWH once viewport pans to contain frame", async () => {
    const frameId = service.doc.addBlock(
      "myoxus:frame",
      { xywh: "[1800,1800,200,200]", title: new Text("Far Frame") },
      service.surface.id,
    );
    await flushFrame();

    const block = service.doc.getBlock(frameId);
    expect(block).toBeDefined();
    assertType<FrameBlockComponent>(block);

    service.viewport.setCenter(900, 900);
    expect(block?.model.externalXYWH).toBeDefined();
  });

  test("prevents cyclic frame ancestry via addChild", async () => {
    const frames = [1, 2, 3].map((n) => {
      const id = service.doc.addBlock(
        "myoxus:frame",
        { xywh: "[0,0,300,300]", title: new Text(`Frame ${n}`) },
        service.surface.id,
      );
      return service.doc.getBlock(id)?.model as FrameBlockModel;
    });
    await flushFrame();

    frames[0].addChild(frames[1]);
    frames[1].addChild(frames[2]);
    frames[2].addChild(frames[0]);
    await flushFrame();

    expect(frames[0].descendantElements).toHaveLength(2);
    expect(frames[1].descendantElements).toHaveLength(1);
    expect(frames[2].descendantElements).toHaveLength(0);
  });

  test("selects and drags canvas shapes with DefaultTool", async () => {
    const shapeId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[0,0,100,100]",
      fillColor: "red",
    })!;
    await flushFrame();

    service.viewport.setViewport(1, [
      service.viewport.width / 2,
      service.viewport.height / 2,
    ]);
    await flushFrame();

    dispatchClick(edgeless.host, { x: 0, y: 50 });
    expect(service.selection.surfaceSelections[0].elements).toEqual([shapeId]);

    dispatchDrag(edgeless.host, { x: 0, y: 50 }, { x: 0, y: 150 });
    await flushFrame();
    expect(service.crud.getElementById(shapeId)!.xywh).toBe("[0,100,100,100]");
  });

  test("selects and drags a note block with DefaultTool", async () => {
    const noteId = insertTestNote(doc);
    await flushFrame();

    service.viewport.setViewport(1, [
      surface.renderer.viewport.width / 2,
      surface.renderer.viewport.height / 2,
    ]);
    await flushFrame();

    dispatchClick(edgeless.host, { x: 50, y: 50 });
    expect(service.selection.surfaceSelections[0].elements).toEqual([noteId]);

    dispatchDrag(edgeless.host, { x: 50, y: 50 }, { x: 150, y: 150 });
    await flushFrame();

    const [x, y] = JSON.parse(service.crud.getElementById(noteId)!.xywh);
    expect([x, y]).toEqual([100, 100]);
  });

  test("exposes distinct Select and Hand quick tools with accurate active and icon state", () => {
    const builders = Array.from(
      edgeless.std.provider.getAll(QuickToolIdentifier).values(),
    );
    const resolveActions = () =>
      builders
        .map((builder) =>
          builder({
            block: edgeless,
            gfx: edgeless.gfx,
            closeActivePopover: () => {},
          }),
        )
        .filter((item) => item.content.type === "control")
        .map((item) =>
          item.content.type === "control" ? item.content.controls.action : null,
        );

    edgeless.gfx.tool.setTool(DefaultTool);
    const defaultActions = resolveActions();
    const selectAction = defaultActions.find((a) => a?.id === "canvas-pointer");
    const handAction = defaultActions.find((a) => a?.id === "canvas-hand");
    expect(selectAction).toMatchObject({
      icon: "SelectIcon",
      active: true,
      shortcut: "V",
    });
    expect(handAction).toMatchObject({
      icon: "HandIcon",
      active: false,
      shortcut: "H",
    });

    handAction?.run?.();
    expect(edgeless.gfx.tool.currentToolName$.peek()).toBe("pan");
    const panActions = resolveActions();
    expect(panActions.find((a) => a?.id === "canvas-pointer")).toMatchObject({
      icon: "SelectIcon",
      active: false,
    });
    expect(panActions.find((a) => a?.id === "canvas-hand")).toMatchObject({
      icon: "HandIcon",
      active: true,
    });
  });

  test("pans canvas background, frame and note together with Hand tool and updates grab cursor", async () => {
    const frameId = service.doc.addBlock(
      "myoxus:frame",
      { xywh: "[40,40,320,240]", title: new Text("Canvas Frame") },
      service.surface.id,
    );
    const noteId = insertTestNote(doc);
    await flushFrame();

    service.viewport.setViewport(1, [
      service.viewport.width / 2,
      service.viewport.height / 2,
    ]);
    await flushFrame();

    const frameBeforeXYWH = service.crud.getElementById(frameId)!.xywh;
    const noteBeforeXYWH = service.crud.getElementById(noteId)!.xywh;
    const frameTitle = service.std.view
      .getBlock(frameId)
      ?.querySelector("myoxus-frame-title") as HTMLElement | null;
    const noteEl = service.std.view.getBlock(noteId) as HTMLElement | null;
    expect(frameTitle).not.toBeNull();
    expect(noteEl).not.toBeNull();

    const centerBefore = [service.viewport.centerX, service.viewport.centerY];
    const frameRectBefore = frameTitle!.getBoundingClientRect();
    const noteRectBefore = noteEl!.getBoundingClientRect();

    edgeless.gfx.tool.setTool(PanTool, { panning: false });
    await flushFrame();
    expect(edgeless.gfx.cursor$.value).toBe("grab");

    // Drag across the empty canvas background and verify grabbing cursor mid-drag.
    const hostRect = edgeless.host.getBoundingClientRect();
    edgeless.host.dispatchEvent(
      new PointerEvent("pointerdown", {
        bubbles: true,
        isPrimary: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
        clientX: hostRect.x + 500,
        clientY: hostRect.y + 420,
      }),
    );
    edgeless.host.dispatchEvent(
      new PointerEvent("pointermove", {
        bubbles: true,
        isPrimary: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
        clientX: hostRect.x + 580,
        clientY: hostRect.y + 480,
      }),
    );
    expect(edgeless.gfx.cursor$.value).toBe("grabbing");
    edgeless.host.dispatchEvent(
      new PointerEvent("pointerup", {
        bubbles: true,
        isPrimary: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
        clientX: hostRect.x + 580,
        clientY: hostRect.y + 480,
      }),
    );
    await flushFrame();

    expect(edgeless.gfx.cursor$.value).toBe("grab");
    expect(service.viewport.centerX).toBeCloseTo(centerBefore[0] - 80, 0);
    expect(service.viewport.centerY).toBeCloseTo(centerBefore[1] - 60, 0);

    const frameRectAfter = frameTitle!.getBoundingClientRect();
    const noteRectAfter = noteEl!.getBoundingClientRect();
    expect(frameRectAfter.x - frameRectBefore.x).toBeCloseTo(80, 0);
    expect(frameRectAfter.y - frameRectBefore.y).toBeCloseTo(60, 0);
    expect(noteRectAfter.x - noteRectBefore.x).toBeCloseTo(80, 0);
    expect(noteRectAfter.y - noteRectBefore.y).toBeCloseTo(60, 0);

    // Dragging directly over the frame in Hand mode still pans rather than moving the frame model.
    dispatchDrag(edgeless.host, { x: 180, y: 160 }, { x: 230, y: 190 });
    await flushFrame();
    expect(service.viewport.centerX).toBeCloseTo(centerBefore[0] - 130, 0);
    expect(service.viewport.centerY).toBeCloseTo(centerBefore[1] - 90, 0);
    expect(service.crud.getElementById(frameId)!.xywh).toBe(frameBeforeXYWH);
    expect(service.crud.getElementById(noteId)!.xywh).toBe(noteBeforeXYWH);
  });

  test("supports temporary Space pan with keyup/blur restoration and guards text controls", async () => {
    const shapeId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[60,60,120,100]",
      fillColor: "blue",
    })!;
    await flushFrame();

    service.viewport.setViewport(1, [
      service.viewport.width / 2,
      service.viewport.height / 2,
    ]);
    await flushFrame();

    dispatchClick(edgeless.host, { x: 10, y: 10 });
    service.selection.set({ elements: [shapeId], editing: false });
    const centerBefore = [service.viewport.centerX, service.viewport.centerY];

    // Space activates temporary PanTool and restores DefaultTool + selection on keyup.
    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        code: "Space",
        key: " ",
        bubbles: true,
        cancelable: true,
      }),
    );
    expect(edgeless.gfx.tool.currentToolName$.peek()).toBe("pan");

    dispatchDrag(edgeless.host, { x: 400, y: 300 }, { x: 470, y: 350 });
    await flushFrame();
    expect(service.viewport.centerX).toBeCloseTo(centerBefore[0] - 70, 0);
    expect(service.viewport.centerY).toBeCloseTo(centerBefore[1] - 50, 0);

    document.dispatchEvent(
      new KeyboardEvent("keyup", { code: "Space", key: " ", bubbles: true }),
    );
    expect(edgeless.gfx.tool.currentToolName$.peek()).toBe("default");
    expect(service.selection.surfaceSelections[0]?.elements).toEqual([shapeId]);

    // Window blur while holding Space also restores the previous tool without getting stuck.
    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        code: "Space",
        key: " ",
        bubbles: true,
        cancelable: true,
      }),
    );
    expect(edgeless.gfx.tool.currentToolName$.peek()).toBe("pan");
    window.dispatchEvent(new Event("blur"));
    expect(edgeless.gfx.tool.currentToolName$.peek()).toBe("default");

    // Focused text input must never trigger Space pan.
    const input = document.createElement("input");
    document.body.append(input);
    input.focus();
    try {
      input.dispatchEvent(
        new KeyboardEvent("keydown", {
          code: "Space",
          key: " ",
          bubbles: true,
          cancelable: true,
        }),
      );
      expect(edgeless.gfx.tool.currentToolName$.peek()).toBe("default");
    } finally {
      input.remove();
    }
  });

  test("pans via middle-mouse drag and Shift+Wheel horizontal scroll", async () => {
    service.viewport.setViewport(1, [
      service.viewport.width / 2,
      service.viewport.height / 2,
    ]);
    await flushFrame();

    dispatchClick(edgeless.host, { x: 10, y: 10 });
    const centerBefore = [service.viewport.centerX, service.viewport.centerY];
    const hostRect = edgeless.host.getBoundingClientRect();

    // Middle-mouse drag pans temporarily and returns to DefaultTool.
    edgeless.host.dispatchEvent(
      new PointerEvent("pointerdown", {
        bubbles: true,
        isPrimary: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 1,
        clientX: hostRect.x + 350,
        clientY: hostRect.y + 280,
      }),
    );
    expect(edgeless.gfx.tool.currentToolName$.peek()).toBe("pan");
    edgeless.host.dispatchEvent(
      new PointerEvent("pointermove", {
        bubbles: true,
        isPrimary: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 1,
        clientX: hostRect.x + 410,
        clientY: hostRect.y + 320,
      }),
    );
    document.dispatchEvent(
      new PointerEvent("pointerup", {
        bubbles: true,
        isPrimary: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 1,
        clientX: hostRect.x + 410,
        clientY: hostRect.y + 320,
      }),
    );
    await flushFrame();
    expect(edgeless.gfx.tool.currentToolName$.peek()).toBe("default");
    expect(service.viewport.centerX).toBeCloseTo(centerBefore[0] - 60, 0);
    expect(service.viewport.centerY).toBeCloseTo(centerBefore[1] - 40, 0);

    // Wheel vertical and Shift+Wheel horizontal panning shift viewport center cleanly.
    const afterMiddle = [service.viewport.centerX, service.viewport.centerY];
    edgeless.dispatchEvent(
      new WheelEvent("wheel", {
        bubbles: true,
        cancelable: true,
        deltaX: 0,
        deltaY: 90,
        shiftKey: true,
        clientX: hostRect.x + 300,
        clientY: hostRect.y + 300,
      }),
    );
    await flushFrame();
    expect(service.viewport.centerX).toBeCloseTo(afterMiddle[0] + 90, 0);
    expect(service.viewport.centerY).toBeCloseTo(afterMiddle[1], 0);
  });
});
