// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { signal } from "@preact/signals-core";
import { EdgelessFrameManagerIdentifier } from "@virgultum/editor/blocks/frame";
import {
  CanvasElementType,
  EdgelessCRUDIdentifier,
  EdgelessLegacySlotIdentifier,
  SurfaceBlockSchemaExtension,
  getSurfaceBlock,
} from "@virgultum/editor/blocks/surface";
import { Bound } from "@virgultum/editor/global/gfx";
import {
  ConnectorElementModel,
  EdgelessTextBlockModel,
  EdgelessTextBlockSchemaExtension,
  FontStyle,
  FontWeight,
  FrameBlockModel,
  FrameBlockSchemaExtension,
  ListBlockModel,
  ListBlockSchemaExtension,
  ParagraphBlockModel,
  ParagraphBlockSchemaExtension,
  PointStyle,
  RootBlockSchemaExtension,
  ShapeElementModel,
  ShapeStyle,
  ShapeType,
  StrokeStyle,
  TableBlockModel,
  TableBlockSchemaExtension,
  TextAlign,
  TextVerticalAlign,
} from "@virgultum/editor/model";
import type { EditorHost } from "@virgultum/editor/std";
import {
  GfxControllerIdentifier,
  type GfxModel,
} from "@virgultum/editor/std/gfx";
import { Text } from "@virgultum/editor/store";
import { TestWorkspace } from "@virgultum/editor/store/test";
import { Subject } from "rxjs";
import { describe, expect, test, vi } from "vitest";
import { PresentationAuthoringController } from "./controller";

function createTestPresentationHost() {
  const workspace = new TestWorkspace();
  workspace.storeExtensions = [
    RootBlockSchemaExtension,
    SurfaceBlockSchemaExtension,
    FrameBlockSchemaExtension,
    EdgelessTextBlockSchemaExtension,
    ParagraphBlockSchemaExtension,
    ListBlockSchemaExtension,
    TableBlockSchemaExtension,
  ];
  workspace.meta.initialize();
  const doc = workspace.createDoc("presentation-authoring-test");
  doc.load();
  const store = doc.getStore();
  const pageId = store.addBlock("myoxus:page");
  const surfaceId = store.addBlock(
    "myoxus:surface",
    {
      presentationDeckMeta: {
        templateId: "myoxus-clean-16x9",
        theme: {
          primaryColor: "#1D4ED8",
          accentColor: "#0EA5E9",
          backgroundColor: "#FFFFFF",
          textColor: "#0F172A",
          headingFont: "Inter",
          bodyFont: "Inter",
        },
      },
    },
    pageId,
  );
  const frameId = store.addBlock(
    "myoxus:frame",
    {
      title: new Text("Slide 1"),
      background: "#FFFFFF",
      xywh: "[0,0,1600,900]",
      presentationIndex: "a0",
    },
    surfaceId,
  );

  const surface = getSurfaceBlock(store)!;
  const frame = store.getBlock(frameId)!.model as FrameBlockModel;

  // Add a template master-backdrop covering Slide 1 to verify slide background sync.
  const backdropId = surface.addElement({
    type: CanvasElementType.SHAPE,
    shapeType: ShapeType.Rect,
    shapeStyle: ShapeStyle.General,
    xywh: "[0,0,1600,900]",
    filled: true,
    fillColor: "#FFFFFF",
    strokeStyle: StrokeStyle.None,
    deckRole: "master-backdrop",
  });
  store.updateBlock(frame, {
    childElementIds: { [backdropId]: true },
  });

  const selectionUpdated = new Subject<void>();
  const viewportUpdated = new Subject<void>();
  const selectionChanged = new Subject<void>();
  const readonlyUpdated = new Subject<boolean>();
  const currentToolName$ = signal("default");
  const currentToolOption$ = signal<unknown>({
    toolType: { toolName: "default" },
    options: undefined,
  });

  let selectedIds: string[] = [];

  const getElementById = (id: string): GfxModel | null => {
    const surfaceEl = surface.getElementById(id);
    if (surfaceEl) return surfaceEl as unknown as GfxModel;
    const block = store.getBlock(id)?.model;
    return block ? (block as unknown as GfxModel) : null;
  };

  const setViewportByBound = vi.fn();

  const gfx = {
    selection: {
      get selectedIds() {
        return selectedIds;
      },
      get selectedElements(): GfxModel[] {
        return selectedIds
          .map((id) => getElementById(id))
          .filter((el): el is GfxModel => el !== null);
      },
      editing: false,
      slots: { updated: selectionUpdated },
      set: ({
        elements,
        editing,
      }: {
        elements: string[];
        editing?: boolean;
      }) => {
        selectedIds = [...elements];
        gfx.selection.editing = Boolean(editing);
        selectionUpdated.next();
      },
    },
    viewport: {
      width: 1200,
      height: 760,
      center: { x: 800, y: 450 },
      zoom: 0.7,
      viewportUpdated,
      setViewportByBound,
    },
    tool: {
      currentToolName$,
      currentToolOption$,
      setTool: (toolClass: { toolName?: string }) => {
        const name = toolClass?.toolName ?? "default";
        currentToolName$.value = name;
        currentToolOption$.value = { toolType: { toolName: name } };
      },
    },
    layer: {
      getReorderedIndex: (_el: GfxModel, dir: string) => {
        if (dir === "front") return "z9";
        if (dir === "forward") return "m5";
        if (dir === "backward") return "a5";
        return "a0";
      },
    },
    getElementById,
  };

  const crud = {
    addBlock: (
      flavour: string,
      props: Record<string, unknown>,
      parentId?: string,
    ) =>
      store.addBlock(flavour as never, props as never, parentId ?? surfaceId),
    addElement: (type: string, props: Record<string, unknown>) =>
      surface.addElement({ type, ...props } as never),
    updateElement: (id: string, props: Record<string, unknown>) => {
      const surfaceEl = surface.getElementById(id);
      if (surfaceEl) {
        surface.updateElement(id, props as never);
        return;
      }
      const block = store.getBlock(id)?.model;
      if (block) {
        store.updateBlock(block, props);
      }
    },
    removeElement: (id: string) => {
      const surfaceEl = surface.getElementById(id);
      if (surfaceEl) {
        surface.deleteElement(id);
        return;
      }
      const block = store.getBlock(id)?.model;
      if (block) {
        store.deleteBlock(block);
      }
    },
  };

  const frameManager = {
    get frames() {
      return store
        .getBlocksByFlavour("myoxus:frame")
        .map((b) => b.model as FrameBlockModel)
        .sort((a, b) =>
          (a.props.presentationIndex ?? "").localeCompare(
            b.props.presentationIndex ?? "",
          ),
        );
    },
    addElementsToFrame: (
      targetFrame: FrameBlockModel,
      elements: GfxModel[],
    ) => {
      const next = { ...targetFrame.props.childElementIds };
      for (const el of elements) {
        next[el.id] = true;
      }
      store.updateBlock(targetFrame, { childElementIds: next });
    },
  };

  const services = new Map<unknown, unknown>([
    [GfxControllerIdentifier, gfx],
    [EdgelessCRUDIdentifier, crud],
    [EdgelessFrameManagerIdentifier, frameManager],
    [EdgelessLegacySlotIdentifier, { readonlyUpdated }],
  ]);

  const std = {
    store,
    get: (id: unknown) => {
      const svc = services.get(id);
      if (!svc) throw new Error(`Missing service: ${String(id)}`);
      return svc;
    },
    getOptional: (id: unknown) => services.get(id) ?? null,
    selection: {
      slots: { changed: selectionChanged },
      find: () => undefined,
      filter: () => [],
      create: (_ctor: unknown, payload: Record<string, unknown>) => payload,
      setGroup: vi.fn(),
    },
    command: {
      exec: vi.fn(),
    },
    event: { active: false },
  };

  const host = {
    store,
    std,
    isConnected: true,
    updateComplete: Promise.resolve(true),
    view: {
      getBlock: () => null,
    },
  } as unknown as EditorHost;

  return {
    host,
    store,
    surface,
    frame,
    backdropId,
    gfx,
    setViewportByBound,
  };
}

describe("PresentationAuthoringController", () => {
  test("inserts text box onto active slide, formats typography, and toggles bullet/numbered lists", () => {
    const { host, store, frame } = createTestPresentationHost();
    const controller = new PresentationAuthoringController(host);

    const textId = controller.insertTextBox(undefined, "Quarterly Goals");
    expect(textId).not.toBeNull();

    const textBlock = store.getBlock(textId!)!.model as EdgelessTextBlockModel;
    expect(frame.props.childElementIds?.[textId!]).toBe(true);
    expect(controller.getSnapshot().text.supported).toBe(true);
    expect(controller.getSnapshot().text.fontSize).toBe(24);
    expect(controller.getSnapshot().deckPalette).toContain("#1D4ED8");

    // Step & set font size, toggle B/I/U/S, color, font family, and alignment.
    controller.stepFontSize(1);
    expect(controller.getSnapshot().text.fontSize).toBe(28);
    controller.setFontSize(44);
    expect(controller.getSnapshot().text.fontSize).toBe(44);

    controller.toggleBold();
    controller.toggleItalic();
    controller.toggleUnderline();
    controller.toggleStrike();
    controller.setTextColor("#DC2626");
    controller.setFontFamily("Georgia");
    controller.setTextAlign(TextAlign.Center);

    const afterFormat = controller.getSnapshot().text;
    expect(afterFormat.bold).toBe(true);
    expect(afterFormat.italic).toBe(true);
    expect(afterFormat.underline).toBe(true);
    expect(afterFormat.strike).toBe(true);
    expect(afterFormat.textColor).toBe("#DC2626");
    expect(afterFormat.textAlign).toBe(TextAlign.Center);
    expect(textBlock.props.fontWeight).toBe(FontWeight.Bold);
    expect(textBlock.props.fontStyle).toBe(FontStyle.Italic);

    // Toggle paragraph -> bulleted list -> numbered list -> back to paragraph.
    controller.toggleList("bulleted");
    expect(controller.getSnapshot().text.listType).toBe("bulleted");
    expect(textBlock.children[0]).toBeInstanceOf(ListBlockModel);
    expect((textBlock.children[0] as ListBlockModel).props.type).toBe(
      "bulleted",
    );

    controller.toggleList("numbered");
    expect(controller.getSnapshot().text.listType).toBe("numbered");
    expect((textBlock.children[0] as ListBlockModel).props.type).toBe(
      "numbered",
    );

    controller.toggleList("numbered");
    expect(controller.getSnapshot().text.listType).toBeNull();
    expect(textBlock.children[0]).toBeInstanceOf(ParagraphBlockModel);
    expect(
      (textBlock.children[0] as ParagraphBlockModel).props.text.toString(),
    ).toBe("Quarterly Goals");

    controller.dispose();
  });

  test("inserts themed shapes, connectors, and tables, styles fill/border, and centers single element to slide", () => {
    const { host, store, surface, frame } = createTestPresentationHost();
    const controller = new PresentationAuthoringController(host);

    const shapeId = controller.insertShape("roundedRect");
    expect(shapeId).not.toBeNull();
    const shape = surface.getElementById(shapeId!) as ShapeElementModel;
    expect(shape.radius).toBeGreaterThan(0);
    expect(shape.filled).toBe(true);
    expect(frame.props.childElementIds?.[shapeId!]).toBe(true);

    controller.setFillColor("#2563EB");
    controller.setStrokeColor("#0F172A");
    controller.setStrokeWidth(4);
    controller.setStrokeStyle(StrokeStyle.Dash);

    expect(controller.getSnapshot().style.fillColor).toBe("#2563EB");
    expect(controller.getSnapshot().style.strokeColor).toBe("#0F172A");
    expect(controller.getSnapshot().style.strokeWidth).toBe(4);
    expect(controller.getSnapshot().style.strokeStyle).toBe(StrokeStyle.Dash);

    // Single-element alignment centers cleanly against parent 1600x900 slide.
    controller.align("center-x");
    controller.align("center-y");
    const centered = Bound.deserialize(shape.xywh);
    expect(Math.round(centered.x + centered.w / 2)).toBe(800);
    expect(Math.round(centered.y + centered.h / 2)).toBe(450);

    // No-fill clears shape fill cleanly.
    controller.setFillColor(null);
    expect(shape.filled).toBe(false);
    expect(controller.getSnapshot().style.fillColor).toBeNull();

    // Insert arrow connector & 3x3 table onto active slide.
    const arrowId = controller.insertConnector("arrow");
    expect(arrowId).not.toBeNull();
    expect(frame.props.childElementIds?.[arrowId!]).toBe(true);

    const tableHostId = controller.insertTable();
    expect(tableHostId).not.toBeNull();
    const tableHost = store.getBlock(tableHostId!)!
      .model as EdgelessTextBlockModel;
    expect(tableHost.children[0]).toBeInstanceOf(TableBlockModel);

    controller.dispose();
  });

  test("syncs slide background with master-backdrop, duplicates slides cleanly, and steps pager", () => {
    const { host, surface, frame, backdropId, setViewportByBound } =
      createTestPresentationHost();
    const controller = new PresentationAuthoringController(host);

    controller.setSlideBackground("#0F172A");
    expect(frame.props.background).toBe("#0F172A");
    const backdrop = surface.getElementById(backdropId) as ShapeElementModel;
    expect(backdrop.fillColor).toBe("#0F172A");
    expect(controller.getSnapshot().activeSlideBackground).toBe("#0F172A");

    // Duplicate Slide 1 -> produces Slide 2 and fits it into viewport.
    const dupId = controller.duplicateActiveSlide();
    expect(dupId).not.toBeNull();
    expect(controller.getSnapshot().slides).toHaveLength(2);
    expect(setViewportByBound).toHaveBeenCalled();

    // Step backward to Slide 1 and delete Slide 2 cleanly.
    controller.stepSlide(-1);
    controller.deleteActiveSlide();
    expect(controller.getSnapshot().slides).toHaveLength(1);

    // Deleting the sole remaining slide is guarded as a no-op.
    controller.deleteActiveSlide();
    expect(controller.getSnapshot().slides).toHaveLength(1);

    controller.dispose();
  });

  test("supports highlight, clear formatting, bullet styles, vertical align, custom table dimensions, format painter, rotate, lock, and connector flip", async () => {
    const { host, store, surface, gfx } = createTestPresentationHost();
    const controller = new PresentationAuthoringController(host);

    // 1. Dark-slide contrast-safe Highlight + Clear Formatting + To-do list + custom Bullet Style
    controller.setSlideBackground("#0F172A");
    const textId = controller.insertTextBox(undefined, "Executive Summary");
    expect(textId).not.toBeNull();
    expect(controller.getSnapshot().text.textColor).toBe("#F8FAFC");
    controller.toggleBold();
    controller.toggleItalic();
    controller.toggleUnderline();
    controller.setTextHighlight("#FEF08A");
    expect(controller.getSnapshot().text.highlightColor).toBe("#FEF08A");
    // Pastel yellow highlight on dark slide forces dark ink for WCAG AAA readability.
    expect(controller.getSnapshot().text.textColor).toBe("#0F172A");

    controller.clearFormatting();
    const cleared = controller.getSnapshot().text;
    expect(cleared.bold).toBe(false);
    expect(cleared.italic).toBe(false);
    expect(cleared.underline).toBe(false);
    expect(cleared.highlightColor).toBeNull();
    // Clearing formatting restores light ink matching the dark slide background.
    expect(cleared.textColor).toBe("#F8FAFC");

    controller.toggleList("todo");
    expect(controller.getSnapshot().text.listType).toBe("todo");
    controller.setListBulletStyle("arrow");
    expect(controller.getSnapshot().text.listType).toBe("bulleted");
    expect(controller.getSnapshot().text.bulletStyle).toBe("arrow");

    // 2. Shape Vertical Align, Format Painter (pick & auto-apply to target), Rotate 90°, Lock/Unlock
    const sourceShapeId = controller.insertShape("roundedRect");
    expect(sourceShapeId).not.toBeNull();
    controller.setFillColor("#2563EB");
    controller.setStrokeColor("#0F172A");
    controller.setStrokeWidth(4);
    controller.setTextVerticalAlign(TextVerticalAlign.Bottom);
    expect(controller.getSnapshot().text.verticalAlign).toBe(
      TextVerticalAlign.Bottom,
    );

    const targetShapeId = controller.insertShape("ellipse");
    expect(targetShapeId).not.toBeNull();
    const targetShape = surface.getElementById(
      targetShapeId!,
    ) as ShapeElementModel;
    expect(targetShape.fillColor).not.toBe("#2563EB");

    // Select source shape, arm Format Painter (once), then select target shape.
    gfx.selection.set({ elements: [sourceShapeId!], editing: false });
    await Promise.resolve();
    controller.pickFormatPainter(false);
    expect(controller.getSnapshot().formatPainterMode).toBe("once");

    gfx.selection.set({ elements: [targetShapeId!], editing: false });
    await Promise.resolve();
    expect(targetShape.fillColor).toBe("#2563EB");
    expect(targetShape.strokeColor).toBe("#0F172A");
    expect(targetShape.strokeWidth).toBe(4);
    expect(targetShape.textVerticalAlign).toBe(TextVerticalAlign.Bottom);
    expect(controller.getSnapshot().formatPainterMode).toBe("off");

    // Rotate 90° and Lock/Unlock
    const beforeRotate = targetShape.rotate ?? 0;
    controller.rotateSelection(90);
    expect(targetShape.rotate).toBe((beforeRotate + 90) % 360);
    expect(controller.getSnapshot().isLocked).toBe(false);
    controller.toggleLock();
    expect(controller.getSnapshot().isLocked).toBe(true);
    controller.toggleLock();
    expect(controller.getSnapshot().isLocked).toBe(false);

    // 3. Custom Table Grid Dimensions (4 rows x 5 columns) with dark-slide header contrast
    const tableHostId = controller.insertTable(4, 5);
    expect(tableHostId).not.toBeNull();
    const tableHost = store.getBlock(tableHostId!)!
      .model as EdgelessTextBlockModel;
    const table = tableHost.children[0] as TableBlockModel;
    expect(Object.keys(table.props.rows)).toHaveLength(4);
    expect(Object.keys(table.props.columns)).toHaveLength(5);
    const firstRow = Object.values(table.props.rows).sort((a, b) =>
      a.order.localeCompare(b.order),
    )[0];
    expect(firstRow?.backgroundColor).toBe("#334155");

    // 4. Flip Connector Arrow Direction & Active Slide Frame Selection
    const connId = controller.insertConnector("arrow");
    expect(connId).not.toBeNull();
    const conn = surface.getElementById(connId!) as ConnectorElementModel;
    expect(conn.frontEndpointStyle).toBe(PointStyle.None);
    expect(conn.rearEndpointStyle).toBe(PointStyle.Arrow);
    controller.flipConnector();
    expect(conn.frontEndpointStyle).toBe(PointStyle.Arrow);
    expect(conn.rearEndpointStyle).toBe(PointStyle.None);

    const selectedFrameId = controller.selectActiveSlideFrame();
    expect(selectedFrameId).not.toBeNull();
    expect(gfx.selection.selectedIds).toEqual([selectedFrameId]);

    controller.dispose();
  });
});
