import {
  EdgelessFrameManagerIdentifier,
  type FrameBlockComponent,
} from "@virgultum/editor/blocks/frame";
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

  test("applies unified frame containment, exclusive ownership, z-order hit testing, mixed-group framing, and read-safe resolution", async () => {
    const frameManager = edgeless.std.get(EdgelessFrameManagerIdentifier);

    // 1. Unified containment: >=50% / interior-center overhanging element is included,
    //    while border-touching 25% overlap ([500,500,100,100] on [50,50,500,500]) is excluded.
    const frameAId = service.doc.addBlock(
      "myoxus:frame",
      {
        xywh: "[50,50,500,500]",
        title: new Text("Slide A"),
        presentationIndex: "a0",
      },
      service.surface.id,
    );
    const overhangId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[480,100,100,100]", // center [530,150] strictly inside & 70% overlap
      fillColor: "blue",
    })!;
    const borderTouchId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[500,500,100,100]", // center [550,550] on corner, 25% overlap -> excluded
      fillColor: "red",
    })!;
    await flushFrame();

    const frameA = service.crud.getElementById(frameAId) as FrameBlockModel;
    const overhang = service.crud.getElementById(overhangId)!;
    const borderTouch = service.crud.getElementById(borderTouchId)!;

    expect(frameManager.isElementContainedInFrame(frameA, overhang)).toBe(true);
    expect(frameManager.isElementContainedInFrame(frameA, borderTouch)).toBe(
      false,
    );

    // 2. Exclusive single-frame ownership on move from Frame A to Frame B.
    const frameBId = service.doc.addBlock(
      "myoxus:frame",
      {
        xywh: "[700,50,500,500]",
        title: new Text("Slide B"),
        presentationIndex: "a1",
      },
      service.surface.id,
    );
    await flushFrame();
    const frameB = service.crud.getElementById(frameBId) as FrameBlockModel;

    frameManager.addElementsToFrame(frameA, [overhang]);
    expect(frameManager.getParentFrame(overhang)).toBe(frameA);
    expect(frameA.childIds).toContain(overhang.id);

    frameManager.addElementsToFrame(frameB, [overhang]);
    expect(frameManager.getParentFrame(overhang)).toBe(frameB);
    expect(frameB.childIds).toContain(overhang.id);
    expect(frameA.childIds).not.toContain(overhang.id);

    // 3. Nested-frame & visual z-order priority (independent of presentationIndex).
    const outerId = service.doc.addBlock(
      "myoxus:frame",
      {
        xywh: "[1400,50,500,400]",
        title: new Text("Outer"),
        presentationIndex: "a5",
      },
      service.surface.id,
    );
    const innerId = service.doc.addBlock(
      "myoxus:frame",
      {
        xywh: "[1460,110,200,180]",
        title: new Text("Inner"),
        presentationIndex: "a00",
      },
      service.surface.id,
    );
    await flushFrame();
    const outerFrame = service.crud.getElementById(outerId) as FrameBlockModel;
    const innerFrame = service.crud.getElementById(innerId) as FrameBlockModel;
    expect(frameManager.getFrameFromPoint([1520, 180])).toBe(innerFrame);
    expect(frameManager.getFrameFromPoint([1850, 400])).toBe(outerFrame);

    // 4. Mixed-group createFrameOnElements succeeds instead of returning undefined.
    const gChildId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[2100,100,80,80]",
      fillColor: "green",
    })!;
    const groupId = service.crud.addElement("group", {
      children: { [gChildId]: true },
    })!;
    const standaloneId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[2220,100,80,80]",
      fillColor: "yellow",
    })!;
    await flushFrame();
    const gChild = service.crud.getElementById(gChildId)!;
    const group = service.crud.getElementById(groupId)!;
    const standalone = service.crud.getElementById(standaloneId)!;
    const wrapped = frameManager.createFrameOnElements([gChild, standalone]);
    expect(wrapped).toBeDefined();
    expect(wrapped!.childIds).toContain(group.id);
    expect(wrapped!.childIds).toContain(standalone.id);

    // 5. Read-safe spatial resolution when childElementIds is empty/unpopulated (e.g. server import).
    const importedFrameId = service.doc.addBlock(
      "myoxus:frame",
      {
        xywh: "[2600,50,400,300]",
        title: new Text("Imported Slide"),
        childElementIds: {},
      },
      service.surface.id,
    );
    const row2ShapeId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[2640,200,80,40]",
      fillColor: "blue",
    })!;
    const row1RightId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[2800,85,80,40]",
      fillColor: "blue",
    })!;
    const row1LeftId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[2640,80,80,40]",
      fillColor: "blue",
    })!;
    await flushFrame();

    const importedFrame = service.crud.getElementById(
      importedFrameId,
    ) as FrameBlockModel;
    // Reset explicit membership to simulate an imported frame with empty childElementIds.
    frameManager.removeAllChildrenFromFrame(importedFrame);
    expect(Object.keys(importedFrame.props.childElementIds ?? {})).toHaveLength(
      0,
    );

    const resolved = frameManager.resolveFrameContents(importedFrame, {
      recursive: true,
      ordered: true,
    });
    expect(resolved.map((el) => el.id)).toEqual([
      row1LeftId,
      row1RightId,
      row2ShapeId,
    ]);
    // Must remain read-safe without mutating Yjs childElementIds.
    expect(Object.keys(importedFrame.props.childElementIds ?? {})).toHaveLength(
      0,
    );
    // getChildElementsInFrame routes through resolveFrameContents cleanly.
    expect(
      frameManager.getChildElementsInFrame(importedFrame).map((el) => el.id),
    ).toHaveLength(3);
  });

  test("supports DECK-02 slide props, deckRole/morphKey, table inside edgeless-text, and shape opacity/contour", async () => {
    // 1. Frame slide defaults and additive presentation props.
    const defaultFrameId = service.doc.addBlock(
      "myoxus:frame",
      { xywh: "[0,0,960,540]", title: new Text("Default Slide") },
      service.surface.id,
    );
    const richFrameId = service.doc.addBlock(
      "myoxus:frame",
      {
        xywh: "[1040,0,960,540]",
        title: new Text("Speaker Slide"),
        notes: new Text("Speak calmly on Q3 growth"),
        hidden: true,
        slideLayout: "two-column",
        transition: { type: "push", durationMs: 450, direction: "left" },
      },
      service.surface.id,
    );
    service.doc.updateBlock(service.surface, {
      presentationDeckMeta: {
        templateId: "myoxus-clean-16x9",
        templateVersion: "1.0.0",
        aspectRatio: "16:9",
        slideSize: { width: 960, height: 540 },
      },
    });

    // 2. Mount a native myoxus:table directly inside myoxus:edgeless-text.
    const edgelessTextId = service.doc.addBlock(
      "myoxus:edgeless-text",
      {
        xywh: "[40,120,480,220]",
        hasMaxWidth: true,
        deckRole: "master-chrome",
        morphKey: "slide-table-1",
      },
      service.surface.id,
    );
    const tableId = service.doc.addBlock(
      "myoxus:table",
      {
        rows: { r1: { rowId: "r1", order: "a0" } },
        columns: {
          c1: { columnId: "c1", order: "a0" },
          c2: { columnId: "c2", order: "a1" },
        },
        cells: {
          "r1:c1": { text: new Text("Metric") },
          "r1:c2": { text: new Text("42%") },
        },
        headerRows: 1,
      },
      edgelessTextId,
    );

    // 3. ShapeElementModel persisted opacity, contour, deckRole and morphKey.
    const shapeId = service.crud.addElement("shape", {
      shapeType: "rect",
      xywh: "[600,120,180,120]",
      filled: true,
      fillColor: "blue",
      opacity: 0.45,
      contour: [
        [0, 0],
        [0.8, 0],
        [1, 0.5],
        [0.8, 1],
        [0, 1],
      ],
      deckRole: "master-backdrop",
      morphKey: "hero-chevron",
    })!;
    await flushFrame();

    const defaultFrame = service.crud.getElementById(
      defaultFrameId,
    ) as FrameBlockModel;
    const richFrame = service.crud.getElementById(
      richFrameId,
    ) as FrameBlockModel;
    expect(defaultFrame.props.hidden).toBe(false);
    expect(defaultFrame.props.notes).toBeUndefined();
    expect(defaultFrame.normalizedTransition).toBeUndefined();
    expect(richFrame.props.hidden).toBe(true);
    expect(richFrame.props.notes?.toString()).toBe("Speak calmly on Q3 growth");
    expect(richFrame.props.slideLayout).toBe("two-column");
    expect(richFrame.normalizedTransition).toEqual({
      type: "push",
      durationMs: 450,
      direction: "left",
    });
    expect(service.surface.props.presentationDeckMeta?.templateId).toBe(
      "myoxus-clean-16x9",
    );

    const textBlock = service.doc.getBlock(edgelessTextId)!.model as any;
    expect(textBlock.deckRole).toBe("master-chrome");
    expect(textBlock.morphKey).toBe("slide-table-1");
    expect(textBlock.children.map((c: { id: string }) => c.id)).toContain(
      tableId,
    );
    const textEl = service.std.view.getBlock(
      edgelessTextId,
    ) as HTMLElement | null;
    expect(textEl?.querySelector("myoxus-table")).not.toBeNull();

    const shape = service.crud.getElementById(shapeId) as any;
    expect(shape.opacity).toBeCloseTo(0.45, 4);
    expect(shape.contour).toHaveLength(5);
    expect(shape.deckRole).toBe("master-backdrop");
    expect(shape.morphKey).toBe("hero-chevron");
    expect(shape.serialize().deckRole).toBe("master-backdrop");
    expect(shape.serialize().morphKey).toBe("hero-chevron");
  });
});
