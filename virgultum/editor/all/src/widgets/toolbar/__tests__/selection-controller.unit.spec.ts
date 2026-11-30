// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
/** @vitest-environment happy-dom */

import { describe, expect, it, vi } from "vitest";

import { Bound } from "@virgultum/core/primitives/gfx";
import type { NativeEditorWidget } from "@virgultum/core/runtime";
import { type GfxController, type GfxModel } from "@virgultum/core/runtime/gfx";
import {
  combine,
  Flags,
  ToolbarContext,
  ToolbarFlag,
  type ToolbarGenericAction,
} from "@virgultum/core/services";
import { signal } from "@preact/signals-core";

import { mountDragPreviewBadge } from "../../drag-handle/drop-commit";
import { isEventInsideDragHandle } from "../../drag-handle/overlay-host";

import {
  MERMAID_NOTICE_SELECTOR,
  expandRectForOverlayNotices,
  resolveMermaidOwnerToolbarReference,
  resolveSurfaceSideInsets,
} from "../anchor-geometry";
import { SelectionToolbarController } from "../controller";

function createMermaidChildModel(id: string, role = "mermaid-node"): GfxModel {
  return {
    id,
    x: 100,
    y: 120,
    w: 80,
    h: 40,
    xywh: "[100, 120, 80, 40]",
    rotate: 0,
    elementBound: new Bound(100, 120, 80, 40),
    isLocked: () => false,
    props: { mermaidRole: role },
  } as unknown as GfxModel;
}

describe("widgets/toolbar anchor geometry & Mermaid clearance", () => {
  it("resolves the owning myoxus:mermaid block when all selected elements belong to it", () => {
    const childA = createMermaidChildModel("node-a");
    const childB = createMermaidChildModel("node-b", "mermaid-edge");
    const owner = {
      id: "mermaid-owner-1",
      xywh: "[50, 80, 400, 260]",
      rotate: 0,
      elementBound: new Bound(50, 80, 400, 260),
      childIds: ["node-a", "node-b"],
      isLocked: () => false,
    } as unknown as GfxModel;

    const gfx = {
      doc: {
        getBlocksByFlavour: vi.fn(() => [{ model: owner }]),
      },
    } as unknown as GfxController;

    expect(resolveMermaidOwnerToolbarReference(gfx, [childA, childB])).toEqual([
      owner,
    ]);

    const ordinaryShape = {
      id: "shape-1",
      props: {},
      isLocked: () => false,
    } as unknown as GfxModel;
    expect(
      resolveMermaidOwnerToolbarReference(gfx, [childA, ordinaryShape]),
    ).toBeNull();
  });

  it("expands the projected DOMRect top upward to clear a rendered mermaid notice banner", () => {
    const ownerView = document.createElement("div");
    const notice = document.createElement("div");
    notice.setAttribute("data-myoxus-ui-role", "mermaid-editor-notice");
    notice.getBoundingClientRect = () => new DOMRect(60, 42, 320, 28);
    ownerView.append(notice);
    expect(ownerView.querySelector(MERMAID_NOTICE_SELECTOR)).toBe(notice);

    const owner = { id: "mermaid-owner-1" } as unknown as GfxModel;
    const gfx = {
      view: {
        get: (id: string) => (id === "mermaid-owner-1" ? ownerView : null),
      },
    } as unknown as GfxController;

    const expanded = expandRectForOverlayNotices(
      gfx,
      [owner],
      new DOMRect(50, 80, 400, 260),
    );
    expect(expanded.left).toBe(50);
    expect(expanded.top).toBe(42);
    expect(expanded.width).toBe(400);
    expect(expanded.bottom).toBe(340);
    expect(expanded.height).toBe(298);
  });

  it("computes side handle insets for single shape, frame, group, and locked states", () => {
    const dummy = { id: "el-1" } as unknown as GfxModel;
    expect(
      resolveSurfaceSideInsets([["myoxus:surface:shape", [dummy]]], false),
    ).toEqual({ top: 26, bottom: -26 });
    expect(
      resolveSurfaceSideInsets([["myoxus:surface:shape", [dummy]]], true),
    ).toBeNull();
    expect(
      resolveSurfaceSideInsets([["myoxus:surface:frame", [dummy]]], false),
    ).toEqual({ top: 28 });
    expect(
      resolveSurfaceSideInsets([["myoxus:surface:group", [dummy]]], false),
    ).toEqual({ top: 20 });
  });

  it("anchors updateWithSurface on the Mermaid owner and clears its notice banner", () => {
    const child = createMermaidChildModel("mermaid-child-1");
    const owner = {
      id: "mermaid-owner-1",
      x: 50,
      y: 100,
      w: 300,
      h: 200,
      xywh: "[50, 100, 300, 200]",
      rotate: 0,
      elementBound: new Bound(50, 100, 300, 200),
      childIds: ["mermaid-child-1"],
      isLocked: () => false,
    } as unknown as GfxModel;

    const ownerView = document.createElement("div");
    const notice = document.createElement("div");
    notice.setAttribute("data-myoxus-ui-role", "mermaid-editor-notice");
    notice.getBoundingClientRect = () => new DOMRect(50, 64, 300, 30);
    ownerView.append(notice);

    const gfx = {
      surface: { flavour: "myoxus:surface" },
      doc: {
        getBlocksByFlavour: () => [{ model: owner }],
      },
      getElementById: (id: string) => (id === child.id ? child : null),
      view: {
        get: (id: string) => (id === owner.id ? ownerView : null),
      },
      viewport: {
        toViewBound: (bound: Bound) => bound,
      },
    } as unknown as GfxController;

    const widget = {
      getBoundingClientRect: () => new DOMRect(0, 0, 1440, 900),
      handleEvent: vi.fn(),
    } as unknown as NativeEditorWidget;

    const controller = new SelectionToolbarController(widget);
    const flags = new Flags();
    const flavour$ = signal("myoxus:note");
    const placement$ = signal<"top" | "top-start" | "inner">("top");
    const elementsMap$ = signal(new Map<string, GfxModel[]>());

    const ctx = {
      gfx,
      flags,
      flavour$,
      placement$,
      elementsMap$,
    } as unknown as ToolbarContext;

    controller.updateWithSurface(ctx, true, [child.id]);

    expect(flags.check(ToolbarFlag.Surface)).toBe(true);
    expect(placement$.peek()).toBe("top-start");

    const ref = controller.referenceElement$.peek()?.();
    expect(ref).toBeTruthy();
    const rect = ref!.getBoundingClientRect();
    expect(rect.top).toBe(64);
    expect(rect.bottom).toBe(300);
  });

  it("replaces non-array object slots and preserves primitive arrays in mergeEntryObjects", () => {
    const base = {
      id: "shared-action",
      label: "Base",
      extraObj: { staleKey: "should-not-leak", kept: 1 },
      tags: ["a", "b"],
    } as unknown as ToolbarGenericAction;
    const override = {
      id: "shared-action",
      label: "Override",
      extraObj: { freshKey: 2 },
      tags: ["x", "y", "z"],
    } as unknown as ToolbarGenericAction;

    const merged = combine([base, override], {} as ToolbarContext);
    expect(merged).toHaveLength(1);
    const entry = merged[0] as unknown as {
      extraObj: Record<string, unknown>;
      tags: string[];
    };
    expect(entry.extraObj).toEqual({ freshKey: 2 });
    expect("staleKey" in entry.extraObj).toBe(false);
    expect(entry.tags).toEqual(["x", "y", "z"]);
  });

  it("detects Shadow-DOM drag-handle events via composedPath and renders real block drag preview", () => {
    const widget = document.createElement("div");
    const container = document.createElement("div");
    container.className = "myoxus-drag-handle-container";
    const inner = document.createElement("div");
    container.append(inner);

    const syntheticEvent = new Event("pointermove") as Event & {
      composedPath: () => EventTarget[];
    };
    syntheticEvent.composedPath = () => [inner, container, widget, document];
    expect(isEventInsideDragHandle(syntheticEvent, widget, container)).toBe(
      true,
    );

    const outsideEvent = new Event("pointermove") as Event & {
      composedPath: () => EventTarget[];
    };
    outsideEvent.composedPath = () => [document.body, document];
    expect(isEventInsideDragHandle(outsideEvent, widget, container)).toBe(
      false,
    );

    const previewBox = document.createElement("div");
    const std = { getOptional: () => undefined } as never;
    mountDragPreviewBadge(
      std,
      {
        type: "slice",
        pageId: "doc-1",
        pageVersion: 1,
        workspaceVersion: 1,
        workspaceId: "ws-1",
        content: [
          {
            type: "block",
            id: "b1",
            flavour: "myoxus:paragraph",
            props: { text: { delta: [{ insert: "Dragged paragraph text" }] } },
            children: [],
          },
          {
            type: "block",
            id: "b2",
            flavour: "myoxus:paragraph",
            props: {},
            children: [],
          },
        ],
      } as never,
      previewBox,
      "block",
    );
    expect(previewBox.textContent).toContain("Dragged paragraph text");
    expect(previewBox.textContent).toContain("2");
    expect(previewBox.textContent).not.toContain("Edgeless shape");
  });
});
