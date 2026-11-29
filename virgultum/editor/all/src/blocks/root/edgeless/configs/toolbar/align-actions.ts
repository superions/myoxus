// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { MyoxusIconExportName } from "@myoxus/icons/names";
import {
  EdgelessCRUDIdentifier,
  autoArrangeElementsCommand,
  autoResizeElementsCommand,
  updateXYWH,
} from "@virgultum/canvas-runtime/surface";
import { Bound } from "@virgultum/core/primitives/gfx";
import type { GfxModel } from "@virgultum/core/runtime/gfx";
import {
  type ToolbarContext,
  type ToolbarControl,
  editorMessage,
} from "@virgultum/core/services";

type GeometryStrategy =
  | { kind: "edge"; axis: "x" | "y"; edge: "min" | "mid" | "max" }
  | { kind: "distribute"; axis: "x" | "y" }
  | { kind: "command"; command: "arrange" | "resize" };

type AlignMenuEntry = readonly [
  id: string,
  i18nKey: string,
  fallback: string,
  icon: MyoxusIconExportName,
  strategy: GeometryStrategy,
];

const MENU_ROWS: readonly (readonly AlignMenuEntry[])[] = [
  [
    [
      "left",
      "com.myoxus.keyboardShortcuts.alignLeft",
      "Align left",
      "AlignLeftIcon",
      { kind: "edge", axis: "x", edge: "min" },
    ],
    [
      "center-x",
      "com.myoxus.editor.align.horizontal",
      "Align horizontally",
      "AlignHorizontalCenterIcon",
      { kind: "edge", axis: "x", edge: "mid" },
    ],
    [
      "right",
      "com.myoxus.keyboardShortcuts.alignRight",
      "Align right",
      "AlignRightIcon",
      { kind: "edge", axis: "x", edge: "max" },
    ],
    [
      "distribute-x",
      "com.myoxus.editor.align.distribute-horizontal",
      "Distribute horizontally",
      "DistributeHorizontalIcon",
      { kind: "distribute", axis: "x" },
    ],
  ],
  [
    [
      "top",
      "com.myoxus.editor.align.top",
      "Align top",
      "AlignTopIcon",
      { kind: "edge", axis: "y", edge: "min" },
    ],
    [
      "center-y",
      "com.myoxus.editor.align.vertical",
      "Align vertically",
      "AlignVerticalCenterIcon",
      { kind: "edge", axis: "y", edge: "mid" },
    ],
    [
      "bottom",
      "com.myoxus.editor.align.bottom",
      "Align bottom",
      "AlignBottomIcon",
      { kind: "edge", axis: "y", edge: "max" },
    ],
    [
      "distribute-y",
      "com.myoxus.editor.align.distribute-vertical",
      "Distribute vertically",
      "DistributeVerticalIcon",
      { kind: "distribute", axis: "y" },
    ],
  ],
  [
    [
      "auto-arrange",
      "com.myoxus.editor.align.auto-arrange",
      "Auto arrange",
      "AutoTidyUpIcon",
      { kind: "command", command: "arrange" },
    ],
    [
      "auto-resize",
      "com.myoxus.editor.align.resize",
      "Resize & Align",
      "ResizeTidyUpIcon",
      { kind: "command", command: "resize" },
    ],
  ],
];

function writeModelGeometry(
  ctx: ToolbarContext,
  model: GfxModel,
  nextBound: Bound,
): void {
  const crud = ctx.std.get(EdgelessCRUDIdentifier);
  updateXYWH(model, nextBound, crud.updateElement, ctx.store.updateBlock);
}

function readAxisSpan(bound: Bound, axis: "x" | "y") {
  return axis === "x"
    ? { start: bound.minX, end: bound.maxX, size: bound.w }
    : { start: bound.minY, end: bound.maxY, size: bound.h };
}

function applyEdgeAlignment(
  ctx: ToolbarContext,
  models: GfxModel[],
  axis: "x" | "y",
  edge: "min" | "mid" | "max",
): void {
  const spans = models.map((m) => readAxisSpan(m.elementBound, axis));
  const minVal = Math.min(...spans.map((s) => s.start));
  const maxVal = Math.max(...spans.map((s) => s.end));
  const midVal = (minVal + maxVal) / 2;

  models.forEach((model, idx) => {
    const outer = spans[idx];
    const box = Bound.deserialize(model.xywh);
    const inner = readAxisSpan(box, axis);

    let nextCoord: number;
    if (edge === "min") {
      nextCoord = minVal + (inner.start - outer.start);
    } else if (edge === "mid") {
      nextCoord = midVal - inner.size / 2;
    } else {
      nextCoord = maxVal - inner.size + (inner.end - outer.end);
    }

    if (axis === "x") box.x = nextCoord;
    else box.y = nextCoord;
    writeModelGeometry(ctx, model, box);
  });
}

function applyEvenDistribution(
  ctx: ToolbarContext,
  models: GfxModel[],
  axis: "x" | "y",
): void {
  if (models.length < 3) return;
  const ordered = [...models].sort(
    (a, b) =>
      readAxisSpan(a.elementBound, axis).start -
      readAxisSpan(b.elementBound, axis).start,
  );
  const spans = ordered.map((m) => readAxisSpan(m.elementBound, axis));
  const totalOccupied = spans.reduce((acc, s) => acc + s.size, 0);
  const gap =
    (spans[spans.length - 1].end - spans[0].start - totalOccupied) /
    (ordered.length - 1);

  let cursor = spans[0].end + gap;
  for (let i = 1; i < ordered.length - 1; i++) {
    const box = Bound.deserialize(ordered[i].xywh);
    const centered =
      cursor + spans[i].size / 2 - (axis === "x" ? box.w : box.h) / 2;
    if (axis === "x") box.x = centered;
    else box.y = centered;
    cursor += gap + spans[i].size;
    writeModelGeometry(ctx, ordered[i], box);
  }
}

function executeStrategy(
  ctx: ToolbarContext,
  models: GfxModel[],
  strategy: GeometryStrategy,
): void {
  if (strategy.kind === "edge") {
    applyEdgeAlignment(ctx, models, strategy.axis, strategy.edge);
  } else if (strategy.kind === "distribute") {
    applyEvenDistribution(ctx, models, strategy.axis);
  } else if (strategy.command === "arrange") {
    ctx.command.exec(autoArrangeElementsCommand);
  } else {
    ctx.command.exec(autoResizeElementsCommand);
  }
}

/** Builds the canvas multi-element alignment menu control. */
export function buildAlignmentMenuControl(
  ctx: ToolbarContext,
  models: GfxModel[],
): ToolbarControl {
  return {
    type: "menu",
    items: MENU_ROWS.map((entries, groupIdx) => ({
      id: String(groupIdx),
      actions: entries.map(([id, i18nKey, fallback, icon, strategy]) => ({
        id,
        icon,
        label: editorMessage(i18nKey, fallback),
        run: () => executeStrategy(ctx, models, strategy),
      })),
    })),
  };
}
