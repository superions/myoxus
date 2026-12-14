// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { effect } from "@preact/signals-core";
import { withoutEdgelessTextInlineReset } from "@virgultum/editor/blocks/edgeless-text";
import {
  EdgelessFrameManagerIdentifier,
  isFrameBlock,
} from "@virgultum/editor/blocks/frame";
import { addImages } from "@virgultum/editor/blocks/image";
import {
  dedentBlock,
  indentBlock,
  updateBlockType,
} from "@virgultum/editor/blocks/note";
import {
  CanvasElementType,
  DefaultTool,
  EdgelessCRUDIdentifier,
  EdgelessLegacySlotIdentifier,
  TextUtils,
  getSurfaceBlock,
  updateXYWH,
} from "@virgultum/editor/blocks/surface";
import { TableDataManager } from "@virgultum/editor/blocks/table";
import {
  createGroupFromSelectedCommand,
  ungroupCommand,
} from "@virgultum/editor/gfx/group";
import { PanTool } from "@virgultum/editor/gfx/pointer";
import { DisposableGroup } from "@virgultum/editor/global/disposable";
import { Bound } from "@virgultum/editor/global/gfx";
import {
  formatBlockCommand,
  formatTextCommand,
} from "@virgultum/editor/inlines/preset";
import {
  ConnectorElementModel,
  ConnectorMode,
  DefaultTheme,
  EdgelessTextBlockModel,
  FontFamily,
  FontStyle,
  FontWeight,
  FrameBlockModel,
  GroupElementModel,
  ImageBlockModel,
  ListBlockModel,
  type ListBulletStyle,
  ParagraphBlockModel,
  PointStyle,
  ShapeElementModel,
  ShapeStyle,
  ShapeType,
  StrokeStyle,
  TableBlockModel,
  TableModelFlavour,
  TextAlign,
  TextElementModel,
  TextVerticalAlign,
  resolveColor,
} from "@virgultum/editor/model";
import { selectTextModel } from "@virgultum/editor/rich-text";
import { ThemeProvider } from "@virgultum/editor/shared/services";
import type { MyoxusTextAttributes } from "@virgultum/editor/shared/types";
import {
  type ReorderingType,
  getImageFilesFromLocal,
} from "@virgultum/editor/shared/utils";
import {
  BlockSelection,
  type EditorHost,
  TextSelection,
} from "@virgultum/editor/std";
import {
  GfxControllerIdentifier,
  type GfxModel,
  type PresentationDeckMeta,
  generateKeyBetweenV2,
} from "@virgultum/editor/std/gfx";
import { Text } from "@virgultum/editor/store";

export type PresentationShapePreset =
  "rect" | "roundedRect" | "ellipse" | "triangle" | "diamond";

export type PresentationConnectorPreset = "arrow" | "line";

export type PresentationAlignAction =
  "left" | "center-x" | "right" | "top" | "center-y" | "bottom";

export const PRESENTATION_FONT_SIZES = [
  10, 12, 14, 16, 18, 20, 24, 28, 32, 36, 44, 54, 64, 72, 96, 128,
] as const;

export const PRESENTATION_STROKE_WIDTHS = [1, 2, 4, 6, 8] as const;

export const PRESENTATION_STANDARD_COLORS = [
  "#0F172A",
  "#334155",
  "#64748B",
  "#CBD5E1",
  "#F8FAFC",
  "#FFFFFF",
  "#2563EB",
  "#0284C7",
  "#0D9488",
  "#16A34A",
  "#CA8A04",
  "#EA580C",
  "#DC2626",
  "#DB2777",
  "#7C3AED",
  "#4F46E5",
] as const;

export const PRESENTATION_SLIDE_BG_COLORS = [
  "#FFFFFF",
  "#F8FAFC",
  "#F1F5F9",
  "#FEFCE8",
  "#EFF6FF",
  "#ECFDF5",
  "#FDF2F8",
  "#F5F3FF",
  "#0F172A",
  "#1E293B",
  "#18181B",
  "#172554",
  "#14532D",
  "#3B0764",
  "#450A0A",
  "#000000",
] as const;

export const PRESENTATION_HIGHLIGHT_COLORS = [
  "#FEF08A",
  "#BBF7D0",
  "#A5F3FC",
  "#FBCFE8",
  "#FED7AA",
  "#DDD6FE",
  "#BFDBFE",
  "#FECACA",
] as const;

export interface PresentationSlideSummary {
  readonly id: string;
  readonly index: number;
  readonly title: string;
  readonly xywh: string;
}

export interface PresentationTextState {
  readonly supported: boolean;
  readonly fontFamily: string;
  readonly fontSize: number | null;
  readonly bold: boolean;
  readonly italic: boolean;
  readonly underline: boolean;
  readonly strike: boolean;
  readonly textColor: string | null;
  readonly highlightColor: string | null;
  readonly textAlign: TextAlign;
  readonly verticalAlign: TextVerticalAlign;
  readonly supportsVerticalAlign: boolean;
  readonly listType: "bulleted" | "numbered" | "todo" | null;
  readonly bulletStyle: string | null;
  readonly supportsList: boolean;
  readonly canIndent: boolean;
}

export interface PresentationStyleState {
  readonly supportsFill: boolean;
  readonly fillColor: string | null;
  readonly supportsStroke: boolean;
  readonly strokeColor: string | null;
  readonly strokeWidth: number;
  readonly strokeStyle: StrokeStyle;
  readonly isConnector: boolean;
  readonly connectorMode: ConnectorMode;
  readonly rearEndpointStyle: PointStyle;
}

export type FormatPainterMode = "off" | "once" | "locked";

export interface PresentationAuthoringSnapshot {
  readonly connected: boolean;
  readonly readonly: boolean;
  readonly isPresentMode: boolean;
  readonly activeTool: string;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly formatPainterMode: FormatPainterMode;
  readonly canPickFormatPainter: boolean;
  readonly slides: readonly PresentationSlideSummary[];
  readonly activeSlideId: string | null;
  readonly activeSlideIndex: number;
  readonly activeSlideBackground: string | null;
  readonly deckMeta?: PresentationDeckMeta;
  readonly deckPalette: readonly string[];
  readonly selectionCount: number;
  readonly canArrange: boolean;
  readonly canAlign: boolean;
  readonly canDistribute: boolean;
  readonly canGroup: boolean;
  readonly canUngroup: boolean;
  readonly canRotate: boolean;
  readonly canLock: boolean;
  readonly isLocked: boolean;
  readonly canDuplicate: boolean;
  readonly canDelete: boolean;
  readonly text: PresentationTextState;
  readonly style: PresentationStyleState;
}

const SLIDE_FIT_PADDING: [number, number, number, number] = [28, 36, 68, 36];
const SLIDE_EDGE_MARGIN = 64;
const SLIDE_GAP = 160;
const MASTER_BACKDROP_ROLE = "master-backdrop";

const EMPTY_TEXT_STATE: PresentationTextState = {
  supported: false,
  fontFamily: "Inter",
  fontSize: null,
  bold: false,
  italic: false,
  underline: false,
  strike: false,
  textColor: null,
  highlightColor: null,
  textAlign: TextAlign.Left,
  verticalAlign: TextVerticalAlign.Center,
  supportsVerticalAlign: false,
  listType: null,
  bulletStyle: null,
  supportsList: false,
  canIndent: false,
};

const EMPTY_STYLE_STATE: PresentationStyleState = {
  supportsFill: false,
  fillColor: null,
  supportsStroke: false,
  strokeColor: null,
  strokeWidth: 2,
  strokeStyle: StrokeStyle.Solid,
  isConnector: false,
  connectorMode: ConnectorMode.Straight,
  rearEndpointStyle: PointStyle.Arrow,
};

const EMPTY_SNAPSHOT: PresentationAuthoringSnapshot = {
  connected: false,
  readonly: true,
  isPresentMode: false,
  activeTool: "default",
  canUndo: false,
  canRedo: false,
  formatPainterMode: "off",
  canPickFormatPainter: false,
  slides: [],
  activeSlideId: null,
  activeSlideIndex: -1,
  activeSlideBackground: null,
  deckMeta: undefined,
  deckPalette: [],
  selectionCount: 0,
  canArrange: false,
  canAlign: false,
  canDistribute: false,
  canGroup: false,
  canUngroup: false,
  canRotate: false,
  canLock: false,
  isLocked: false,
  canDuplicate: false,
  canDelete: false,
  text: EMPTY_TEXT_STATE,
  style: EMPTY_STYLE_STATE,
};

function parseHexRgb(
  raw: string | null | undefined,
): [number, number, number] | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(trimmed);
  if (hex) {
    const d = hex[1];
    if (d.length === 3) {
      return [
        Number.parseInt(d[0] + d[0], 16),
        Number.parseInt(d[1] + d[1], 16),
        Number.parseInt(d[2] + d[2], 16),
      ];
    }
    return [
      Number.parseInt(d.slice(0, 2), 16),
      Number.parseInt(d.slice(2, 4), 16),
      Number.parseInt(d.slice(4, 6), 16),
    ];
  }
  const rgb = /^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i.exec(trimmed);
  if (rgb) {
    return [
      Math.min(255, Number(rgb[1])),
      Math.min(255, Number(rgb[2])),
      Math.min(255, Number(rgb[3])),
    ];
  }
  return null;
}

function relativeLuminance([r, g, b]: readonly [
  number,
  number,
  number,
]): number {
  const toLinear = (channel: number) => {
    const s = channel / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * toLinear(r) + 0.7152 * toLinear(g) + 0.0722 * toLinear(b);
}

function contrastRatio(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): number {
  const la = relativeLuminance(a);
  const lb = relativeLuminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function pickContrastingColor(
  bgHex: string | null | undefined,
  candidates: readonly (string | undefined)[],
  lightFallback = "#F8FAFC",
  darkFallback = "#0F172A",
): string {
  const bgRgb = parseHexRgb(bgHex);
  if (!bgRgb) {
    return (
      candidates.find((c): c is string => Boolean(c && parseHexRgb(c))) ??
      darkFallback
    );
  }
  for (const candidate of candidates) {
    const rgb = parseHexRgb(candidate);
    if (rgb && contrastRatio(bgRgb, rgb) >= 4.5) {
      return candidate!;
    }
  }
  return relativeLuminance(bgRgb) < 0.35 ? lightFallback : darkFallback;
}

function normalizeColorString(host: EditorHost, value: unknown): string | null {
  if (value == null) return null;
  const themeProvider = host.std.getOptional(ThemeProvider);
  const scheme = themeProvider?.edgeless$.peek();
  if (themeProvider && scheme) {
    try {
      const resolved = resolveColor(value as never, scheme);
      if (resolved && resolved !== DefaultTheme.transparent) {
        const css = themeProvider.getColorValue(
          resolved as never,
          undefined,
          true,
        );
        if (css && css !== "transparent" && css !== DefaultTheme.transparent) {
          return css;
        }
        if (resolved.startsWith("#") || resolved.startsWith("rgb")) {
          return resolved;
        }
      }
    } catch {
      // Fall through to direct parsing.
    }
  }
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (
      !trimmed ||
      trimmed === "transparent" ||
      trimmed === DefaultTheme.transparent
    ) {
      return null;
    }
    return trimmed;
  }
  if (typeof value === "object") {
    const rec = value as Record<string, unknown>;
    const pick = rec.normal ?? rec.light ?? rec.dark;
    if (typeof pick === "string" && pick !== "transparent") {
      return pick;
    }
  }
  return null;
}

function collectDeckPalette(
  deckMeta?: PresentationDeckMeta,
): readonly string[] {
  const theme = deckMeta?.theme;
  if (!theme) return [];
  const raw = [
    theme.primaryColor,
    theme.accentColor,
    theme.textColor,
    theme.backgroundColor,
  ];
  const seen = new Set<string>();
  const result: string[] = [];
  for (const entry of raw) {
    if (typeof entry !== "string") continue;
    const trimmed = entry.trim();
    if (!parseHexRgb(trimmed)) continue;
    const key = trimmed.toUpperCase();
    if (seen.has(key)) continue;
    seen.add(key);
    result.push(trimmed);
  }
  return result;
}

function isMasterBackdropElement(el: GfxModel): el is ShapeElementModel {
  return (
    el instanceof ShapeElementModel &&
    (el as unknown as { deckRole?: string }).deckRole === MASTER_BACKDROP_ROLE
  );
}

function getInlineTextBlocks(
  models: readonly EdgelessTextBlockModel[],
): (ParagraphBlockModel | ListBlockModel)[] {
  const out: (ParagraphBlockModel | ListBlockModel)[] = [];
  for (const model of models) {
    for (const child of model.children) {
      if (
        child instanceof ParagraphBlockModel ||
        child instanceof ListBlockModel
      ) {
        out.push(child);
      }
    }
  }
  return out;
}

function readDominantDeltaNumber(
  blocks: readonly (ParagraphBlockModel | ListBlockModel)[],
  attr: string,
): number | null {
  const counts = new Map<number, number>();
  for (const block of blocks) {
    for (const op of block.props.text.toDelta()) {
      const value = (op.attributes as Record<string, unknown> | undefined)?.[
        attr
      ];
      if (typeof value === "number" && Number.isFinite(value)) {
        const weight =
          typeof op.insert === "string" ? Math.max(1, op.insert.length) : 1;
        counts.set(value, (counts.get(value) ?? 0) + weight);
      }
    }
  }
  let best: number | null = null;
  let bestWeight = 0;
  for (const [val, w] of counts) {
    if (w > bestWeight) {
      best = val;
      bestWeight = w;
    }
  }
  return best;
}

function readDominantDeltaString(
  blocks: readonly (ParagraphBlockModel | ListBlockModel)[],
  attr: string,
): string | null {
  const counts = new Map<string, number>();
  for (const block of blocks) {
    for (const op of block.props.text.toDelta()) {
      const value = (op.attributes as Record<string, unknown> | undefined)?.[
        attr
      ];
      if (typeof value === "string" && value.trim().length > 0) {
        const weight =
          typeof op.insert === "string" ? Math.max(1, op.insert.length) : 1;
        counts.set(value, (counts.get(value) ?? 0) + weight);
      }
    }
  }
  let best: string | null = null;
  let bestWeight = 0;
  for (const [val, w] of counts) {
    if (w > bestWeight) {
      best = val;
      bestWeight = w;
    }
  }
  return best;
}

function isDeltaBoolActiveOnBlocks(
  blocks: readonly (ParagraphBlockModel | ListBlockModel)[],
  attr: "bold" | "italic" | "underline" | "strike",
): boolean {
  let sawText = false;
  for (const block of blocks) {
    if (block.props.text.length === 0) continue;
    sawText = true;
    const ops = block.props.text.toDelta();
    if (
      !ops.every((op) =>
        Boolean((op.attributes as Record<string, unknown> | undefined)?.[attr]),
      )
    ) {
      return false;
    }
  }
  return sawText;
}

function safeIndexBetween(a: string | null, b: string | null): string {
  try {
    return generateKeyBetweenV2(a, b);
  } catch {
    try {
      return generateKeyBetweenV2(a, null);
    } catch {
      return generateKeyBetweenV2(null, null);
    }
  }
}

/**
 * Authoritative controller for the Presentation Authoring Ribbon.
 *
 * Bridges Virgultum's canvas selection, inline text selection, slide frame
 * geometry, deck theme metadata, and undo/redo history into a reactive snapshot
 * plus PowerPoint/Keynote-grade slide authoring commands.
 */
type CopiedFormatBundle = {
  fontFamily: string;
  fontSize: number | null;
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
  textColor: string | null;
  highlightColor: string | null;
  textAlign: TextAlign;
  verticalAlign: TextVerticalAlign;
  hasFill: boolean;
  fillColor: string | null;
  hasStroke: boolean;
  strokeColor: string | null;
  strokeWidth: number;
  strokeStyle: StrokeStyle;
};

export class PresentationAuthoringController {
  private _host: EditorHost | null = null;
  private _disposables = new DisposableGroup();
  private _listeners = new Set<() => void>();
  private _snapshot: PresentationAuthoringSnapshot = EMPTY_SNAPSHOT;
  private _refreshRaf: number | null = null;
  private _insertStagger = 0;
  private _formatPainterMode: FormatPainterMode = "off";
  private _formatPainterData: CopiedFormatBundle | null = null;
  private _formatPainterSourceSig = "";
  private _applyingFormatPainter = false;

  constructor(host: EditorHost | null = null) {
    if (host) {
      this.setHost(host);
    }
  }

  get host(): EditorHost | null {
    return this._host;
  }

  getSnapshot = (): PresentationAuthoringSnapshot => this._snapshot;

  subscribe = (listener: () => void): (() => void) => {
    this._listeners.add(listener);
    return () => {
      this._listeners.delete(listener);
    };
  };

  setHost(host: EditorHost | null): void {
    if (this._host === host) return;
    this._teardown();
    this._host = host;
    this._insertStagger = 0;
    if (!host) {
      this._publish(EMPTY_SNAPSHOT);
      return;
    }
    this._bindHost(host);
    this._recompute();
  }

  dispose(): void {
    this._teardown();
    this._host = null;
    this._listeners.clear();
  }

  private _teardown(): void {
    if (
      this._refreshRaf !== null &&
      typeof cancelAnimationFrame === "function"
    ) {
      cancelAnimationFrame(this._refreshRaf);
      this._refreshRaf = null;
    }
    this._disposables.dispose();
    this._disposables = new DisposableGroup();
  }

  private _scheduleRecompute = (): void => {
    if (typeof requestAnimationFrame !== "function") {
      this._recompute();
      return;
    }
    if (this._refreshRaf !== null) return;
    this._refreshRaf = requestAnimationFrame(() => {
      this._refreshRaf = null;
      this._recompute();
    });
  };

  private _bindHost(host: EditorHost): void {
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const legacySlots = host.std.getOptional(EdgelessLegacySlotIdentifier);
    const surface = getSurfaceBlock(host.store);

    this._disposables.add(
      host.store.slots.blockUpdated.subscribe(this._scheduleRecompute),
    );
    this._disposables.add(
      host.std.selection.slots.changed.subscribe(this._scheduleRecompute),
    );
    this._disposables.add(
      effect(() => {
        void host.store.readonly$.value;
        this._scheduleRecompute();
      }),
    );

    if (gfx) {
      this._disposables.add(
        gfx.selection.slots.updated.subscribe(this._scheduleRecompute),
      );
      this._disposables.add(
        gfx.viewport.viewportUpdated.subscribe(this._scheduleRecompute),
      );
      this._disposables.add(
        effect(() => {
          void gfx.tool.currentToolName$.value;
          void gfx.tool.currentToolOption$.value;
          this._scheduleRecompute();
        }),
      );
    }

    if (legacySlots) {
      this._disposables.add(
        legacySlots.readonlyUpdated.subscribe(this._scheduleRecompute),
      );
    }

    if (surface) {
      this._disposables.add(
        surface.elementAdded.subscribe(this._scheduleRecompute),
      );
      this._disposables.add(
        surface.elementUpdated.subscribe(this._scheduleRecompute),
      );
      this._disposables.add(
        surface.elementRemoved.subscribe(this._scheduleRecompute),
      );
    }

    const undoManager = (
      host.store.history as unknown as {
        undoManager?: {
          on?: (event: string, fn: () => void) => void;
          off?: (event: string, fn: () => void) => void;
        };
      }
    )?.undoManager;
    if (undoManager?.on && undoManager?.off) {
      const onHistory = () => this._scheduleRecompute();
      undoManager.on("stack-item-added", onHistory);
      undoManager.on("stack-item-popped", onHistory);
      undoManager.on("stack-cleared", onHistory);
      this._disposables.add(() => {
        undoManager.off?.("stack-item-added", onHistory);
        undoManager.off?.("stack-item-popped", onHistory);
        undoManager.off?.("stack-cleared", onHistory);
      });
    }
  }

  private _publish(next: PresentationAuthoringSnapshot): void {
    this._snapshot = next;
    for (const listener of this._listeners) {
      listener();
    }
  }

  private _getSortedFrames(host: EditorHost): FrameBlockModel[] {
    const manager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    if (manager) {
      return [...manager.frames];
    }
    const frames = host.store
      .getBlocksByFlavour("myoxus:frame")
      .map((entry) => entry.model)
      .filter(
        (model): model is FrameBlockModel => model instanceof FrameBlockModel,
      );
    return frames.sort((a, b) =>
      (a.props.presentationIndex ?? "").localeCompare(
        b.props.presentationIndex ?? "",
      ),
    );
  }

  private _resolveActiveFrame(
    host: EditorHost,
    frames: readonly FrameBlockModel[],
  ): FrameBlockModel | null {
    if (frames.length === 0) return null;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const selected = gfx?.selection.selectedElements ?? [];

    // 1. Directly selected slide frame.
    const selectedFrame = selected.find((el): el is FrameBlockModel =>
      isFrameBlock(el),
    );
    if (selectedFrame) return selectedFrame;

    // 2. Slide owning the active inline text selection.
    const textSel = host.std.selection.find(TextSelection);
    if (textSel) {
      let cur = host.store.getBlock(textSel.from.blockId)?.model ?? null;
      while (cur) {
        if (cur instanceof EdgelessTextBlockModel) {
          const owner = this._findOwningFrame(cur, frames);
          if (owner) return owner;
          break;
        }
        cur = host.store.getParent(cur);
      }
    }

    // 3. Slide owning the first selected canvas element.
    if (selected.length > 0) {
      const owner = this._findOwningFrame(selected[0], frames);
      if (owner) return owner;
    }

    // 4. Slide closest to the current viewport center.
    if (gfx && gfx.viewport.width > 0 && gfx.viewport.height > 0) {
      const { x: cx, y: cy } = gfx.viewport.center;
      let bestFrame = frames[0];
      let bestDist = Number.POSITIVE_INFINITY;
      for (const frame of frames) {
        const b = Bound.deserialize(frame.xywh);
        if (cx >= b.x && cx <= b.x + b.w && cy >= b.y && cy <= b.y + b.h) {
          return frame;
        }
        const fx = b.x + b.w / 2;
        const fy = b.y + b.h / 2;
        const dist = (fx - cx) * (fx - cx) + (fy - cy) * (fy - cy);
        if (dist < bestDist) {
          bestDist = dist;
          bestFrame = frame;
        }
      }
      return bestFrame;
    }

    return frames[0];
  }

  private _findOwningFrame(
    el: GfxModel,
    frames: readonly FrameBlockModel[],
  ): FrameBlockModel | null {
    for (const frame of frames) {
      if (frame.props.childElementIds?.[el.id]) {
        return frame;
      }
    }
    const b = el.elementBound;
    const cx = b.x + b.w / 2;
    const cy = b.y + b.h / 2;
    for (const frame of frames) {
      const fb = Bound.deserialize(frame.xywh);
      if (cx >= fb.x && cx <= fb.x + fb.w && cy >= fb.y && cy <= fb.y + fb.h) {
        return frame;
      }
    }
    return null;
  }

  private _findMasterBackdropOnFrame(
    host: EditorHost,
    frame: FrameBlockModel,
  ): ShapeElementModel | null {
    const surface = getSurfaceBlock(host.store);
    if (!surface) return null;
    const frameBound = Bound.deserialize(frame.xywh);
    for (const el of surface.elementModels) {
      if (!isMasterBackdropElement(el)) continue;
      if (frame.props.childElementIds?.[el.id]) return el;
      const b = el.elementBound;
      const cx = b.x + b.w / 2;
      const cy = b.y + b.h / 2;
      if (
        cx >= frameBound.x &&
        cx <= frameBound.x + frameBound.w &&
        cy >= frameBound.y &&
        cy <= frameBound.y + frameBound.h
      ) {
        return el;
      }
    }
    return null;
  }

  private _resolveFrameBackground(
    host: EditorHost,
    frame: FrameBlockModel | null,
  ): string | null {
    if (!frame) return null;
    const backdrop = this._findMasterBackdropOnFrame(host, frame);
    if (backdrop && backdrop.filled) {
      const resolved = normalizeColorString(host, backdrop.fillColor);
      if (resolved) return resolved;
    }
    return normalizeColorString(host, frame.props.background);
  }

  private _getInlineSelectionTargets(host: EditorHost): {
    textSelection: TextSelection | null;
    blocks: (ParagraphBlockModel | ListBlockModel)[];
    edgelessText: EdgelessTextBlockModel | null;
  } {
    const textSelection = host.std.selection.find(TextSelection) ?? null;
    const blockSelections = host.std.selection.filter(BlockSelection);
    const blocks: (ParagraphBlockModel | ListBlockModel)[] = [];

    if (textSelection) {
      const fromModel = host.store.getBlock(textSelection.from.blockId)?.model;
      const toModel = textSelection.to
        ? host.store.getBlock(textSelection.to.blockId)?.model
        : fromModel;
      const parent = fromModel ? host.store.getParent(fromModel) : null;
      if (parent && fromModel && toModel && fromModel !== toModel) {
        const siblings = parent.children;
        const startIdx = siblings.indexOf(fromModel);
        const endIdx = siblings.indexOf(toModel);
        if (startIdx !== -1 && endIdx !== -1) {
          const lo = Math.min(startIdx, endIdx);
          const hi = Math.max(startIdx, endIdx);
          for (let i = lo; i <= hi; i++) {
            const m = siblings[i];
            if (
              m instanceof ParagraphBlockModel ||
              m instanceof ListBlockModel
            ) {
              blocks.push(m);
            }
          }
        }
      }
      if (
        blocks.length === 0 &&
        (fromModel instanceof ParagraphBlockModel ||
          fromModel instanceof ListBlockModel)
      ) {
        blocks.push(fromModel);
      }
    } else {
      for (const sel of blockSelections) {
        const m = host.store.getBlock(sel.blockId)?.model;
        if (m instanceof ParagraphBlockModel || m instanceof ListBlockModel) {
          blocks.push(m);
        }
      }
    }

    let edgelessText: EdgelessTextBlockModel | null = null;
    if (blocks.length > 0) {
      let cur = host.store.getParent(blocks[0]);
      while (cur) {
        if (cur instanceof EdgelessTextBlockModel) {
          edgelessText = cur;
          break;
        }
        cur = host.store.getParent(cur);
      }
    }

    return { textSelection, blocks, edgelessText };
  }

  private _computeTextState(
    host: EditorHost,
    selected: readonly GfxModel[],
  ): PresentationTextState {
    // 1. Active inline text cursor / block selection inside an edgeless-text / note.
    const inline = this._getInlineSelectionTargets(host);
    if (inline.blocks.length > 0) {
      const { textSelection, blocks, edgelessText } = inline;
      const containerFont = edgelessText
        ? TextUtils.getFontFamilyName(edgelessText.props.fontFamily)
        : FontFamily.Inter;
      const containerColor = edgelessText
        ? normalizeColorString(host, edgelessText.props.color)
        : null;
      const containerBold = edgelessText
        ? Number(edgelessText.props.fontWeight) >= Number(FontWeight.SemiBold)
        : false;
      const containerItalic = edgelessText
        ? edgelessText.props.fontStyle === FontStyle.Italic
        : false;

      let deltaFont: string | null = null;
      let deltaSize: number | null = null;
      let deltaColor: string | null = null;
      let bold = containerBold;
      let italic = containerItalic;
      let underline = false;
      let strike = false;

      if (
        textSelection &&
        !textSelection.isCollapsed() &&
        blocks.length === 1
      ) {
        const yText = blocks[0].props.text.yText;
        const start = textSelection.from.index;
        const end = start + textSelection.from.length;
        const ops = yText.toDelta() as Array<{
          insert?: unknown;
          attributes?: Record<string, unknown>;
        }>;
        let offset = 0;
        let covered = 0;
        let allBold = true;
        let allItalic = true;
        let allUnderline = true;
        let allStrike = true;
        for (const op of ops) {
          const len = typeof op.insert === "string" ? op.insert.length : 1;
          const opStart = offset;
          const opEnd = offset + len;
          offset = opEnd;
          if (opEnd <= start || opStart >= end) continue;
          covered++;
          const attrs = op.attributes ?? {};
          if (!attrs.bold && !containerBold) allBold = false;
          if (!attrs.italic && !containerItalic) allItalic = false;
          if (!attrs.underline) allUnderline = false;
          if (!attrs.strike) allStrike = false;
          if (!deltaFont && typeof attrs.fontFamily === "string") {
            deltaFont = attrs.fontFamily;
          }
          if (deltaSize === null && typeof attrs.fontSize === "number") {
            deltaSize = attrs.fontSize;
          }
          if (!deltaColor && typeof attrs.color === "string") {
            deltaColor = attrs.color;
          }
        }
        if (covered > 0) {
          bold = allBold;
          italic = allItalic;
          underline = allUnderline;
          strike = allStrike;
        }
      } else {
        deltaFont = readDominantDeltaString(blocks, "fontFamily");
        deltaSize = readDominantDeltaNumber(blocks, "fontSize");
        deltaColor = readDominantDeltaString(blocks, "color");
        bold = containerBold || isDeltaBoolActiveOnBlocks(blocks, "bold");
        italic = containerItalic || isDeltaBoolActiveOnBlocks(blocks, "italic");
        underline = isDeltaBoolActiveOnBlocks(blocks, "underline");
        strike = isDeltaBoolActiveOnBlocks(blocks, "strike");
      }

      const allBulleted = blocks.every(
        (b) => b instanceof ListBlockModel && b.props.type === "bulleted",
      );
      const allNumbered = blocks.every(
        (b) => b instanceof ListBlockModel && b.props.type === "numbered",
      );
      const allTodo = blocks.every(
        (b) => b instanceof ListBlockModel && b.props.type === "todo",
      );
      const deltaHighlight = readDominantDeltaString(blocks, "background");
      const firstList = blocks.find(
        (b): b is ListBlockModel => b instanceof ListBlockModel,
      );
      const firstAlign =
        (blocks[0].props as { textAlign?: TextAlign }).textAlign ??
        edgelessText?.props.textAlign ??
        TextAlign.Left;

      return {
        supported: true,
        fontFamily: deltaFont
          ? TextUtils.getFontFamilyName(deltaFont)
          : containerFont,
        fontSize: deltaSize ?? 16,
        bold,
        italic,
        underline,
        strike,
        textColor:
          (deltaColor ? normalizeColorString(host, deltaColor) : null) ??
          containerColor,
        highlightColor: deltaHighlight
          ? normalizeColorString(host, deltaHighlight)
          : null,
        textAlign: firstAlign,
        verticalAlign: TextVerticalAlign.Center,
        supportsVerticalAlign: false,
        listType: allBulleted
          ? "bulleted"
          : allNumbered
            ? "numbered"
            : allTodo
              ? "todo"
              : null,
        bulletStyle: firstList?.props.bulletStyle ?? null,
        supportsList: true,
        canIndent: true,
      };
    }

    // 2. Canvas selection of EdgelessTextBlockModel(s).
    const edgelessTexts = selected.filter(
      (el): el is EdgelessTextBlockModel =>
        el instanceof EdgelessTextBlockModel,
    );
    if (edgelessTexts.length > 0) {
      const blocks = getInlineTextBlocks(edgelessTexts);
      const head = edgelessTexts[0];
      const deltaFont = readDominantDeltaString(blocks, "fontFamily");
      const deltaSize = readDominantDeltaNumber(blocks, "fontSize");
      const deltaColor = readDominantDeltaString(blocks, "color");
      const deltaHighlight = readDominantDeltaString(blocks, "background");
      const containerBold =
        Number(head.props.fontWeight) >= Number(FontWeight.SemiBold);
      const containerItalic = head.props.fontStyle === FontStyle.Italic;
      const allBulleted =
        blocks.length > 0 &&
        blocks.every(
          (b) => b instanceof ListBlockModel && b.props.type === "bulleted",
        );
      const allNumbered =
        blocks.length > 0 &&
        blocks.every(
          (b) => b instanceof ListBlockModel && b.props.type === "numbered",
        );
      const allTodo =
        blocks.length > 0 &&
        blocks.every(
          (b) => b instanceof ListBlockModel && b.props.type === "todo",
        );
      const firstList = blocks.find(
        (b): b is ListBlockModel => b instanceof ListBlockModel,
      );
      return {
        supported: true,
        fontFamily: deltaFont
          ? TextUtils.getFontFamilyName(deltaFont)
          : TextUtils.getFontFamilyName(head.props.fontFamily),
        fontSize: deltaSize ?? 16,
        bold: containerBold || isDeltaBoolActiveOnBlocks(blocks, "bold"),
        italic: containerItalic || isDeltaBoolActiveOnBlocks(blocks, "italic"),
        underline: isDeltaBoolActiveOnBlocks(blocks, "underline"),
        strike: isDeltaBoolActiveOnBlocks(blocks, "strike"),
        textColor:
          (deltaColor ? normalizeColorString(host, deltaColor) : null) ??
          normalizeColorString(host, head.props.color),
        highlightColor: deltaHighlight
          ? normalizeColorString(host, deltaHighlight)
          : null,
        textAlign: head.props.textAlign ?? TextAlign.Left,
        verticalAlign: TextVerticalAlign.Center,
        supportsVerticalAlign: false,
        listType: allBulleted
          ? "bulleted"
          : allNumbered
            ? "numbered"
            : allTodo
              ? "todo"
              : null,
        bulletStyle: firstList?.props.bulletStyle ?? null,
        supportsList: blocks.length > 0,
        canIndent: blocks.length > 0,
      };
    }

    // 3. Canvas selection of TextElementModel(s) or ShapeElementModel(s).
    const surfaceTextEls = selected.filter(
      (el): el is TextElementModel | ShapeElementModel =>
        el instanceof TextElementModel || el instanceof ShapeElementModel,
    );
    if (surfaceTextEls.length > 0) {
      const head = surfaceTextEls[0];
      const isShape = head instanceof ShapeElementModel;
      return {
        supported: true,
        fontFamily: TextUtils.getFontFamilyName(
          head.fontFamily ?? FontFamily.Inter,
        ),
        fontSize: typeof head.fontSize === "number" ? head.fontSize : 20,
        bold: Number(head.fontWeight) >= Number(FontWeight.SemiBold),
        italic: head.fontStyle === FontStyle.Italic,
        underline: isShape && head.textDecoration === "underline",
        strike: false,
        textColor: normalizeColorString(host, head.color),
        highlightColor: null,
        textAlign:
          head.textAlign ?? (isShape ? TextAlign.Center : TextAlign.Left),
        verticalAlign: isShape
          ? (head.textVerticalAlign ?? TextVerticalAlign.Center)
          : TextVerticalAlign.Center,
        supportsVerticalAlign: isShape,
        listType: null,
        bulletStyle: null,
        supportsList: false,
        canIndent: false,
      };
    }

    return EMPTY_TEXT_STATE;
  }

  private _computeStyleState(
    host: EditorHost,
    selected: readonly GfxModel[],
  ): PresentationStyleState {
    const shapes = selected.filter(
      (el): el is ShapeElementModel => el instanceof ShapeElementModel,
    );
    const connectors = selected.filter(
      (el): el is ConnectorElementModel => el instanceof ConnectorElementModel,
    );

    if (shapes.length > 0) {
      const head = shapes[0];
      return {
        supportsFill: true,
        fillColor: head.filled
          ? normalizeColorString(host, head.fillColor)
          : null,
        supportsStroke: true,
        strokeColor:
          head.strokeStyle === StrokeStyle.None
            ? null
            : normalizeColorString(host, head.strokeColor),
        strokeWidth: head.strokeWidth ?? 2,
        strokeStyle: head.strokeStyle ?? StrokeStyle.Solid,
        isConnector: false,
        connectorMode: ConnectorMode.Straight,
        rearEndpointStyle: PointStyle.Arrow,
      };
    }

    if (connectors.length > 0) {
      const head = connectors[0];
      return {
        supportsFill: false,
        fillColor: null,
        supportsStroke: true,
        strokeColor: normalizeColorString(host, head.stroke),
        strokeWidth: head.strokeWidth ?? 2,
        strokeStyle: head.strokeStyle ?? StrokeStyle.Solid,
        isConnector: true,
        connectorMode: head.mode ?? ConnectorMode.Straight,
        rearEndpointStyle: head.rearEndpointStyle ?? PointStyle.Arrow,
      };
    }

    return EMPTY_STYLE_STATE;
  }

  private _recompute(): void {
    const host = this._host;
    if (!host) {
      this._publish(EMPTY_SNAPSHOT);
      return;
    }

    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const surface = getSurfaceBlock(host.store);
    const frames = this._getSortedFrames(host);
    const activeFrame = this._resolveActiveFrame(host, frames);
    const activeSlideIndex = activeFrame ? frames.indexOf(activeFrame) : -1;

    const currentToolName = gfx?.tool.currentToolName$.peek() ?? "default";
    const currentToolOption = gfx?.tool.currentToolOption$.peek();
    const isTempPresentPan =
      currentToolOption?.toolType?.toolName === "pan" &&
      (currentToolOption.options as { returnToTool?: string } | undefined)
        ?.returnToTool === "frameNavigator";
    const isPresentMode =
      currentToolName === "frameNavigator" ||
      currentToolOption?.toolType?.toolName === "frameNavigator" ||
      isTempPresentPan;

    const selected = gfx?.selection.selectedElements ?? [];
    const nonFrameSelected = selected.filter((el) => !isFrameBlock(el));
    const deckMeta = surface?.props.presentationDeckMeta;

    // Auto-apply Format Painter when the user selects a new target element.
    if (
      this._formatPainterMode !== "off" &&
      this._formatPainterData &&
      !this._applyingFormatPainter &&
      !host.store.readonly &&
      nonFrameSelected.length > 0
    ) {
      const targetSig = nonFrameSelected
        .map((e) => e.id)
        .sort()
        .join(",");
      if (targetSig && targetSig !== this._formatPainterSourceSig) {
        this._applyingFormatPainter = true;
        try {
          this._applyCopiedFormat(
            host,
            nonFrameSelected,
            this._formatPainterData,
          );
          if (this._formatPainterMode === "once") {
            this._formatPainterMode = "off";
            this._formatPainterData = null;
            this._formatPainterSourceSig = "";
          } else {
            this._formatPainterSourceSig = targetSig;
          }
        } finally {
          this._applyingFormatPainter = false;
        }
      }
    }

    const textState = this._computeTextState(host, selected);
    const styleState = this._computeStyleState(host, selected);
    const canRotate = nonFrameSelected.some(
      (el) =>
        el instanceof ShapeElementModel ||
        el instanceof TextElementModel ||
        el instanceof EdgelessTextBlockModel ||
        el instanceof ImageBlockModel,
    );
    const isLocked =
      nonFrameSelected.length > 0 &&
      nonFrameSelected.every((el) => Boolean(el.lockedBySelf));

    const snapshot: PresentationAuthoringSnapshot = {
      connected: true,
      readonly: host.store.readonly,
      isPresentMode,
      activeTool: currentToolName,
      canUndo: host.store.canUndo,
      canRedo: host.store.canRedo,
      formatPainterMode: this._formatPainterMode,
      canPickFormatPainter: textState.supported || styleState.supportsStroke,
      slides: frames.map((frame, index) => ({
        id: frame.id,
        index,
        title: frame.props.title.toString(),
        xywh: frame.xywh,
      })),
      activeSlideId: activeFrame?.id ?? null,
      activeSlideIndex,
      activeSlideBackground: this._resolveFrameBackground(host, activeFrame),
      deckMeta,
      deckPalette: collectDeckPalette(deckMeta),
      selectionCount: selected.length,
      canArrange: nonFrameSelected.length >= 1,
      canAlign:
        nonFrameSelected.length >= 2 ||
        (nonFrameSelected.length === 1 && activeFrame !== null),
      canDistribute: nonFrameSelected.length >= 3,
      canGroup: nonFrameSelected.length >= 2,
      canUngroup: nonFrameSelected.some(
        (el) => el instanceof GroupElementModel,
      ),
      canRotate,
      canLock: nonFrameSelected.length >= 1,
      isLocked,
      canDuplicate: nonFrameSelected.length >= 1,
      canDelete: selected.length >= 1,
      text: textState,
      style: styleState,
    };

    this._publish(snapshot);
  }

  // ── History & Canvas Tool ──────────────────────────────────────────────────

  undo = (): void => {
    const host = this._host;
    if (!host || host.store.readonly || !host.store.canUndo) return;
    host.store.undo();
    this._recompute();
  };

  redo = (): void => {
    const host = this._host;
    if (!host || host.store.readonly || !host.store.canRedo) return;
    host.store.redo();
    this._recompute();
  };

  setCanvasTool = (tool: "default" | "pan"): void => {
    const host = this._host;
    const gfx = host?.std.getOptional(GfxControllerIdentifier);
    if (!gfx) return;
    if (tool === "pan") {
      gfx.tool.setTool(PanTool, { panning: false });
    } else {
      gfx.tool.setTool(DefaultTool);
    }
    this._recompute();
  };

  // ── Slide Navigation & Slide Operations ────────────────────────────────────

  fitSlide = (frameId?: string, animate = true): boolean => {
    const host = this._host;
    if (!host) return false;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!gfx || gfx.viewport.width <= 0 || gfx.viewport.height <= 0) {
      return false;
    }
    const frames = this._getSortedFrames(host);
    const target = frameId
      ? frames.find((f) => f.id === frameId)
      : this._resolveActiveFrame(host, frames);
    if (!target) return false;
    gfx.viewport.setViewportByBound(
      Bound.deserialize(target.xywh),
      SLIDE_FIT_PADDING,
      animate,
    );
    this._recompute();
    return true;
  };

  stepSlide = (delta: -1 | 1): void => {
    const host = this._host;
    if (!host) return;
    const frames = this._getSortedFrames(host);
    if (frames.length === 0) return;
    const active = this._resolveActiveFrame(host, frames);
    const currentIndex = active ? frames.indexOf(active) : 0;
    const nextIndex = Math.max(
      0,
      Math.min(frames.length - 1, currentIndex + delta),
    );
    const nextFrame = frames[nextIndex];
    if (!nextFrame) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    gfx?.selection.set({ elements: [], editing: false });
    this.fitSlide(nextFrame.id, true);
  };

  setSlideBackground = (color: string): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const frames = this._getSortedFrames(host);
    const frame = this._resolveActiveFrame(host, frames);
    if (!frame) return;

    host.store.captureSync();
    host.store.updateBlock(frame, { background: color });
    const backdrop = this._findMasterBackdropOnFrame(host, frame);
    if (backdrop) {
      const crud = host.std.get(EdgelessCRUDIdentifier);
      crud.updateElement(backdrop.id, {
        filled: true,
        fillColor: color,
      });
    }
    host.store.captureSync();
    this._recompute();
  };

  duplicateActiveSlide = (): string | null => {
    const host = this._host;
    if (!host || host.store.readonly) return null;
    const surface = getSurfaceBlock(host.store);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    if (!surface || !crud || !gfx) return null;

    const frames = this._getSortedFrames(host);
    const source = this._resolveActiveFrame(host, frames);
    if (!source) return null;

    const sourceIndex = frames.indexOf(source);
    const nextFrame = frames[sourceIndex + 1] ?? null;
    const srcBound = Bound.deserialize(source.xywh);

    // Place the duplicated slide cleanly to the right of all existing frames
    // so it never overlaps another slide, while inserting immediately after
    // the source slide in `presentationIndex` order.
    let maxRight = srcBound.x + srcBound.w;
    for (const f of frames) {
      const b = Bound.deserialize(f.xywh);
      if (b.x + b.w > maxRight) maxRight = b.x + b.w;
    }
    const targetX = maxRight + SLIDE_GAP;
    const targetY = srcBound.y;
    const dx = targetX - srcBound.x;
    const dy = targetY - srcBound.y;
    const presentationIndex = safeIndexBetween(
      source.props.presentationIndex ?? null,
      nextFrame?.props.presentationIndex ?? null,
    );

    host.store.captureSync();

    const newFrameId = host.store.addBlock(
      "myoxus:frame",
      {
        title: new Text(`${source.props.title.toString()} (Copy)`),
        background: source.props.background,
        xywh: new Bound(targetX, targetY, srcBound.w, srcBound.h).serialize(),
        presentationIndex,
        slideLayout: source.props.slideLayout,
        transition: source.props.transition,
      },
      surface.id,
    );

    const newFrame = host.store.getBlock(newFrameId)?.model as
      FrameBlockModel | undefined;

    if (newFrame) {
      const childModels = this._collectSlideElements(host, source);
      const cloned: GfxModel[] = [];
      for (const el of childModels) {
        const clone = this._cloneSingleElement(host, el, dx, dy);
        if (clone) cloned.push(clone);
      }
      if (frameManager && cloned.length > 0) {
        frameManager.addElementsToFrame(newFrame, cloned);
      }
    }

    host.store.captureSync();
    gfx.selection.set({ elements: [], editing: false });
    this.fitSlide(newFrameId, true);
    return newFrameId;
  };

  deleteActiveSlide = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const frames = this._getSortedFrames(host);
    if (frames.length <= 1) return;
    const target = this._resolveActiveFrame(host, frames);
    if (!target) return;

    const idx = frames.indexOf(target);
    const neighbor = frames[idx + 1] ?? frames[idx - 1] ?? null;
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const children = this._collectSlideElements(host, target);

    host.store.captureSync();
    for (const child of children) {
      if (crud) crud.removeElement(child.id);
    }
    host.store.deleteBlock(target);
    host.store.captureSync();

    if (neighbor) {
      this.fitSlide(neighbor.id, true);
    } else {
      this._recompute();
    }
  };

  // ── 1-Click Slide-Aware Insertion ──────────────────────────────────────────

  private _computeInsertBound(
    host: EditorHost,
    width: number,
    height: number,
  ): { bound: Bound; frame: FrameBlockModel | null; bgHex: string | null } {
    const frames = this._getSortedFrames(host);
    const frame = this._resolveActiveFrame(host, frames);
    const bgHex = this._resolveFrameBackground(host, frame);
    const step = this._insertStagger % 5;
    this._insertStagger += 1;
    const stagger = step * 28;

    if (frame) {
      const fb = Bound.deserialize(frame.xywh);
      const clampedW = Math.min(
        width,
        Math.max(120, fb.w - SLIDE_EDGE_MARGIN * 2),
      );
      const clampedH = Math.min(
        height,
        Math.max(48, fb.h - SLIDE_EDGE_MARGIN * 2),
      );
      const clampX = (val: number) =>
        Math.max(
          fb.x + SLIDE_EDGE_MARGIN,
          Math.min(fb.x + fb.w - SLIDE_EDGE_MARGIN - clampedW, val),
        );
      const clampY = (val: number) =>
        Math.max(
          fb.y + SLIDE_EDGE_MARGIN,
          Math.min(fb.y + fb.h - SLIDE_EDGE_MARGIN - clampedH, val),
        );

      const centerX = fb.x + (fb.w - clampedW) / 2;
      const centerY = fb.y + (fb.h - clampedH) / 2;
      const existingBounds = this._collectSlideElements(host, frame)
        .filter((el) => !isMasterBackdropElement(el) && Boolean(el.xywh))
        .map((el) => Bound.deserialize(el.xywh));

      // Prefer a non-overlapping candidate slot inside the slide before falling back to stagger.
      const maxExistingBottom = existingBounds.reduce(
        (acc, b) => Math.max(acc, b.maxY),
        fb.y + SLIDE_EDGE_MARGIN,
      );
      const candidates: Array<[number, number]> = [
        [clampX(centerX + stagger - 56), clampY(centerY + stagger - 56)],
        [clampX(centerX), clampY(maxExistingBottom + 28)],
        [clampX(fb.x + SLIDE_EDGE_MARGIN), clampY(maxExistingBottom + 28)],
        [clampX(centerX - 240), clampY(centerY + 180)],
        [clampX(centerX + 240), clampY(centerY + 180)],
        [clampX(centerX), clampY(fb.y + SLIDE_EDGE_MARGIN)],
      ];

      const overlapsAny = (cand: Bound) =>
        existingBounds.some(
          (b) =>
            cand.x < b.maxX - 8 &&
            cand.x + cand.w > b.minX + 8 &&
            cand.y < b.maxY - 8 &&
            cand.y + cand.h > b.minY + 8,
        );

      for (const [cx, cy] of candidates) {
        const candidate = new Bound(cx, cy, clampedW, clampedH);
        if (!overlapsAny(candidate)) {
          return { bound: candidate, frame, bgHex };
        }
      }

      const [fallbackX, fallbackY] = candidates[0];
      return {
        bound: new Bound(fallbackX, fallbackY, clampedW, clampedH),
        frame,
        bgHex,
      };
    }

    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const center = gfx?.viewport.center;
    const cx = center?.x ?? 0;
    const cy = center?.y ?? 0;
    return {
      bound: new Bound(
        cx - width / 2 + stagger,
        cy - height / 2 + stagger,
        width,
        height,
      ),
      frame: null,
      bgHex,
    };
  }

  private _attachToFrame(
    host: EditorHost,
    frame: FrameBlockModel | null,
    elementId: string,
  ): void {
    if (!frame) return;
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const model = gfx?.getElementById(elementId);
    if (frameManager && model && "elementBound" in model) {
      frameManager.addElementsToFrame(frame, [model]);
    }
  }

  private _resolveThemeInkColor(
    host: EditorHost,
    bgHex: string | null,
  ): string {
    const theme = getSurfaceBlock(host.store)?.props.presentationDeckMeta
      ?.theme;
    return pickContrastingColor(bgHex, [theme?.textColor, theme?.primaryColor]);
  }

  private _resolveThemeAccentColor(
    host: EditorHost,
    bgHex: string | null,
  ): string {
    const theme = getSurfaceBlock(host.store)?.props.presentationDeckMeta
      ?.theme;
    return pickContrastingColor(
      bgHex,
      [theme?.accentColor, theme?.primaryColor],
      "#38BDF8",
      "#2563EB",
    );
  }

  insertTextBox = (
    initialList?: "bulleted" | "numbered" | "todo",
    placeholder = "Text",
  ): string | null => {
    const host = this._host;
    if (!host || host.store.readonly) return null;
    const surface = getSurfaceBlock(host.store);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!surface || !crud || !gfx) return null;

    const { bound, frame, bgHex } = this._computeInsertBound(
      host,
      initialList ? 600 : 540,
      initialList ? 120 : 88,
    );
    const inkColor = this._resolveThemeInkColor(host, bgHex);
    const theme = surface.props.presentationDeckMeta?.theme;
    const bodyFont = theme?.bodyFont || FontFamily.Inter;

    host.store.captureSync();
    const textId = crud.addBlock(
      "myoxus:edgeless-text",
      {
        xywh: bound.serialize(),
        color: inkColor,
        fontFamily: bodyFont,
        hasMaxWidth: true,
      },
      surface.id,
    );

    const fontSize = initialList ? 22 : 24;
    const childId = initialList
      ? host.store.addBlock(
          "myoxus:list",
          {
            type: initialList,
            text: new Text(placeholder),
          },
          textId,
        )
      : host.store.addBlock(
          "myoxus:paragraph",
          {
            type: "text",
            text: new Text(placeholder),
          },
          textId,
        );
    const childModel = host.store.getBlock(childId)?.model as
      ParagraphBlockModel | ListBlockModel | undefined;
    if (childModel && placeholder.length > 0) {
      childModel.props.text.format(0, placeholder.length, {
        fontSize,
        color: inkColor,
      } as MyoxusTextAttributes);
    }

    this._attachToFrame(host, frame, textId);
    host.store.captureSync();

    gfx.tool.setTool(DefaultTool);
    gfx.selection.set({ elements: [textId], editing: true });

    void host.updateComplete
      .then(() => {
        if (!host.isConnected) return;
        host.std.event.active = true;
        selectTextModel(host.std, childId, 0, placeholder.length);
      })
      .catch(() => {});

    this._recompute();
    return textId;
  };

  insertShape = (preset: PresentationShapePreset): string | null => {
    const host = this._host;
    if (!host || host.store.readonly) return null;
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!crud || !gfx) return null;

    const isSquareLike =
      preset === "ellipse" || preset === "triangle" || preset === "diamond";
    const { bound, frame, bgHex } = this._computeInsertBound(
      host,
      isSquareLike ? 200 : 280,
      isSquareLike ? 200 : 156,
    );
    const fill = this._resolveThemeAccentColor(host, bgHex);
    const textColor = pickContrastingColor(fill, ["#FFFFFF", "#0F172A"]);
    const shapeTypeMap: Record<PresentationShapePreset, ShapeType> = {
      rect: ShapeType.Rect,
      roundedRect: ShapeType.Rect,
      ellipse: ShapeType.Ellipse,
      triangle: ShapeType.Triangle,
      diamond: ShapeType.Diamond,
    };

    host.store.captureSync();
    const id = crud.addElement(CanvasElementType.SHAPE, {
      shapeType: shapeTypeMap[preset],
      shapeStyle: ShapeStyle.General,
      radius: preset === "roundedRect" ? 0.14 : 0,
      xywh: bound.serialize(),
      filled: true,
      fillColor: fill,
      strokeColor: fill,
      strokeWidth: 2,
      strokeStyle: StrokeStyle.Solid,
      color: textColor,
      fontSize: 22,
      fontFamily: FontFamily.Inter,
      textAlign: TextAlign.Center,
    });
    if (id) {
      this._attachToFrame(host, frame, id);
      gfx.tool.setTool(DefaultTool);
      gfx.selection.set({ elements: [id], editing: false });
    }
    host.store.captureSync();
    this._recompute();
    return id ?? null;
  };

  insertConnector = (preset: PresentationConnectorPreset): string | null => {
    const host = this._host;
    if (!host || host.store.readonly) return null;
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!crud || !gfx) return null;

    const { bound, frame, bgHex } = this._computeInsertBound(host, 320, 40);
    const stroke = this._resolveThemeAccentColor(host, bgHex);
    const midY = bound.y + bound.h / 2;

    host.store.captureSync();
    const id = crud.addElement(CanvasElementType.CONNECTOR, {
      mode: ConnectorMode.Straight,
      stroke,
      strokeWidth: 3,
      strokeStyle: StrokeStyle.Solid,
      rough: false,
      frontEndpointStyle: PointStyle.None,
      rearEndpointStyle:
        preset === "arrow" ? PointStyle.Arrow : PointStyle.None,
      source: { position: [bound.x, midY] },
      target: { position: [bound.x + bound.w, midY] },
    });
    if (id) {
      this._attachToFrame(host, frame, id);
      gfx.tool.setTool(DefaultTool);
      gfx.selection.set({ elements: [id], editing: false });
    }
    host.store.captureSync();
    this._recompute();
    return id ?? null;
  };

  insertTable = (rows = 3, cols = 3): string | null => {
    const host = this._host;
    if (!host || host.store.readonly) return null;
    const surface = getSurfaceBlock(host.store);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!surface || !crud || !gfx) return null;

    const safeRows = Math.max(1, Math.min(8, Math.round(rows)));
    const safeCols = Math.max(1, Math.min(8, Math.round(cols)));
    const tableWidth = Math.min(960, Math.max(460, safeCols * 220));
    const tableHeight = Math.min(540, Math.max(160, safeRows * 72));

    const { bound, frame, bgHex } = this._computeInsertBound(
      host,
      tableWidth,
      tableHeight,
    );
    const inkColor = this._resolveThemeInkColor(host, bgHex);

    host.store.captureSync();
    const containerId = crud.addBlock(
      "myoxus:edgeless-text",
      {
        xywh: bound.serialize(),
        color: inkColor,
        hasMaxWidth: true,
      },
      surface.id,
    );
    const tableId = host.store.addBlock(
      TableModelFlavour,
      { headerRows: 1 },
      containerId,
    );
    const tableModel = host.store.getBlock(tableId)?.model as
      TableBlockModel | undefined;
    if (tableModel) {
      const dm = new TableDataManager(tableModel);
      dm.addNRow(safeRows);
      dm.addNColumn(safeCols);
      const colIds = Object.keys(tableModel.props.columns);
      const rowEntries = Object.entries(tableModel.props.rows).sort(
        ([, a], [, b]) => a.order.localeCompare(b.order),
      );
      const bgRgb = parseHexRgb(bgHex);
      const isDarkSlide = Boolean(bgRgb && relativeLuminance(bgRgb) < 0.35);
      const headerFill = isDarkSlide ? "#334155" : "#F1F5F9";
      const patch: Record<string, unknown> = {};
      if (colIds.length > 0) {
        const colWidth = Math.max(
          100,
          Math.floor((bound.w - 8) / colIds.length),
        );
        const nextColumns = { ...tableModel.props.columns };
        for (const colId of colIds) {
          nextColumns[colId] = {
            ...nextColumns[colId],
            width: colWidth,
          };
        }
        patch.columns = nextColumns;
      }
      if (rowEntries.length > 0) {
        const [headerRowId, headerRow] = rowEntries[0];
        patch.rows = {
          ...tableModel.props.rows,
          [headerRowId]: {
            ...headerRow,
            backgroundColor: headerFill,
          },
        };
      }
      if (Object.keys(patch).length > 0) {
        host.store.updateBlock(tableModel, patch);
      }
    }

    this._attachToFrame(host, frame, containerId);
    host.store.captureSync();
    gfx.tool.setTool(DefaultTool);
    gfx.selection.set({ elements: [containerId], editing: false });
    this._recompute();
    return containerId;
  };

  insertImage = async (): Promise<readonly string[]> => {
    const host = this._host;
    if (!host || host.store.readonly) return [];
    const files = await getImageFilesFromLocal();
    if (!files || files.length === 0) return [];
    if (!host.isConnected || host.store.readonly) return [];

    const { bound, frame } = this._computeInsertBound(host, 560, 360);
    const center: [number, number] = [
      bound.x + bound.w / 2,
      bound.y + bound.h / 2,
    ];
    const ids = await addImages(host.std, files, {
      point: center,
      maxWidth: bound.w,
    });
    if (ids.length > 0) {
      for (const id of ids) {
        this._attachToFrame(host, frame, id);
      }
      const gfx = host.std.getOptional(GfxControllerIdentifier);
      gfx?.tool.setTool(DefaultTool);
      gfx?.selection.set({ elements: ids, editing: false });
    }
    this._recompute();
    return ids;
  };

  // ── Typography & Paragraph Formatting ──────────────────────────────────────

  private _applyInlineStyleToTarget(
    host: EditorHost,
    attrs: MyoxusTextAttributes,
    edgelessPropUpdate?: Record<string, unknown>,
    surfacePropUpdate?: Record<string, unknown>,
  ): void {
    if (host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const inline = this._getInlineSelectionTargets(host);

    // 1. Active inline text selection or cursor inside a text block.
    if (inline.blocks.length > 0) {
      host.store.captureSync();
      const { textSelection, blocks } = inline;
      if (textSelection && !textSelection.isCollapsed()) {
        host.std.command.exec(formatTextCommand, {
          textSelection,
          styles: attrs,
        });
      } else {
        const blockSelections = blocks.map((b) =>
          host.std.selection.create(BlockSelection, { blockId: b.id }),
        );
        host.std.command.exec(formatBlockCommand, {
          blockSelections,
          styles: attrs,
        });
      }
      host.store.captureSync();
      this._recompute();
      return;
    }

    const selected = gfx?.selection.selectedElements ?? [];
    if (selected.length === 0) return;

    host.store.captureSync();

    // 2. Selected EdgelessTextBlockModel(s): update container props without
    // wiping unrelated inline attributes, and apply inline delta cleanly so
    // template/PPTX styled runs respond immediately.
    const edgelessTexts = selected.filter(
      (el): el is EdgelessTextBlockModel =>
        el instanceof EdgelessTextBlockModel,
    );
    if (edgelessTexts.length > 0) {
      withoutEdgelessTextInlineReset(host.store, () => {
        if (edgelessPropUpdate) {
          for (const model of edgelessTexts) {
            host.store.updateBlock(model, edgelessPropUpdate);
          }
        }
        const childBlocks = getInlineTextBlocks(edgelessTexts);
        for (const block of childBlocks) {
          if (block.props.text.length > 0) {
            block.props.text.format(0, block.props.text.length, attrs);
          }
        }
      });
    }

    // 3. Selected ShapeElementModel(s) / TextElementModel(s).
    if (crud && surfacePropUpdate) {
      for (const el of selected) {
        if (el instanceof TextElementModel || el instanceof ShapeElementModel) {
          crud.updateElement(el.id, surfacePropUpdate);
        }
      }
    }

    host.store.captureSync();
    this._recompute();
  }

  setFontFamily = (family: string): void => {
    const host = this._host;
    if (!host) return;
    this._applyInlineStyleToTarget(
      host,
      { fontFamily: family },
      { fontFamily: family as FontFamily },
      { fontFamily: family as FontFamily },
    );
  };

  setFontSize = (size: number): void => {
    const host = this._host;
    if (!host) return;
    const clamped = Math.max(8, Math.min(200, Math.round(size)));
    this._applyInlineStyleToTarget(host, { fontSize: clamped }, undefined, {
      fontSize: clamped,
    });
  };

  stepFontSize = (delta: 1 | -1): void => {
    const current = this._snapshot.text.fontSize ?? 20;
    const sizes = PRESENTATION_FONT_SIZES;
    if (delta > 0) {
      const next = sizes.find((s) => s > current) ?? sizes[sizes.length - 1];
      this.setFontSize(next);
    } else {
      const prev = [...sizes].reverse().find((s) => s < current) ?? sizes[0];
      this.setFontSize(prev);
    }
  };

  toggleBold = (): void => {
    const host = this._host;
    if (!host) return;
    const nextBold = !this._snapshot.text.bold;
    this._applyInlineStyleToTarget(
      host,
      { bold: nextBold ? true : null },
      { fontWeight: nextBold ? FontWeight.Bold : FontWeight.Regular },
      { fontWeight: nextBold ? FontWeight.Bold : FontWeight.Regular },
    );
  };

  toggleItalic = (): void => {
    const host = this._host;
    if (!host) return;
    const nextItalic = !this._snapshot.text.italic;
    this._applyInlineStyleToTarget(
      host,
      { italic: nextItalic ? true : null },
      { fontStyle: nextItalic ? FontStyle.Italic : FontStyle.Normal },
      { fontStyle: nextItalic ? FontStyle.Italic : FontStyle.Normal },
    );
  };

  toggleUnderline = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const nextUnderline = !this._snapshot.text.underline;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const inline = this._getInlineSelectionTargets(host);
    const selected = gfx?.selection.selectedElements ?? [];

    if (
      inline.blocks.length === 0 &&
      selected.length > 0 &&
      selected.every((el) => el instanceof ShapeElementModel) &&
      crud
    ) {
      host.store.captureSync();
      for (const el of selected) {
        crud.updateElement(el.id, {
          textDecoration: nextUnderline ? "underline" : "none",
        });
      }
      host.store.captureSync();
      this._recompute();
      return;
    }

    this._applyInlineStyleToTarget(
      host,
      { underline: nextUnderline ? true : null },
      undefined,
      undefined,
    );
  };

  toggleStrike = (): void => {
    const host = this._host;
    if (!host) return;
    const nextStrike = !this._snapshot.text.strike;
    this._applyInlineStyleToTarget(
      host,
      { strike: nextStrike ? true : null },
      undefined,
      undefined,
    );
  };

  setTextColor = (color: string): void => {
    const host = this._host;
    if (!host) return;
    const inline = this._getInlineSelectionTargets(host);
    if (
      inline.edgelessText &&
      (!inline.textSelection || inline.textSelection.isCollapsed())
    ) {
      // Keep the container color aligned with inline text color so list bullet
      // markers and numbers adopt the chosen color instead of staying dark.
      withoutEdgelessTextInlineReset(host.store, () => {
        host.store.updateBlock(inline.edgelessText!, { color });
      });
    }
    this._applyInlineStyleToTarget(host, { color }, { color }, { color });
  };

  selectActiveSlideFrame = (): string | null => {
    const host = this._host;
    if (!host) return null;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!gfx) return null;
    const frames = this._getSortedFrames(host);
    const active = this._resolveActiveFrame(host, frames);
    if (!active) return null;
    gfx.selection.set({ elements: [active.id], editing: false });
    this._recompute();
    return active.id;
  };

  setTextHighlight = (color: string | null): void => {
    const host = this._host;
    if (!host) return;
    if (color !== null) {
      // Ensure high-contrast ink over pastel highlight swatches on both light
      // and dark slides (e.g. dark ink over yellow on Midnight Dark decks).
      const highlightInk = pickContrastingColor(
        color,
        ["#0F172A", "#FFFFFF"],
        "#FFFFFF",
        "#0F172A",
      );
      this._applyInlineStyleToTarget(
        host,
        { background: color, color: highlightInk },
        undefined,
        undefined,
      );
      return;
    }
    const frames = this._getSortedFrames(host);
    const activeFrame = this._resolveActiveFrame(host, frames);
    const bgHex = this._resolveFrameBackground(host, activeFrame);
    const slideInk = this._resolveThemeInkColor(host, bgHex);
    this._applyInlineStyleToTarget(
      host,
      { background: null, color: slideInk },
      undefined,
      undefined,
    );
  };

  clearFormatting = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const frames = this._getSortedFrames(host);
    const activeFrame = this._resolveActiveFrame(host, frames);
    const bgHex = this._resolveFrameBackground(host, activeFrame);
    const slideInk = this._resolveThemeInkColor(host, bgHex);
    this._applyInlineStyleToTarget(
      host,
      {
        bold: null,
        italic: null,
        underline: null,
        strike: null,
        background: null,
        fontFamily: null,
        color: slideInk,
      },
      {
        fontWeight: FontWeight.Regular,
        fontStyle: FontStyle.Normal,
        color: slideInk,
      },
      {
        fontWeight: FontWeight.Regular,
        fontStyle: FontStyle.Normal,
        textDecoration: "none",
      },
    );
  };

  setTextVerticalAlign = (align: TextVerticalAlign): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;
    host.store.captureSync();
    for (const el of gfx.selection.selectedElements) {
      if (el instanceof ShapeElementModel) {
        crud.updateElement(el.id, { textVerticalAlign: align });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  setListBulletStyle = (style: ListBulletStyle): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const inline = this._getInlineSelectionTargets(host);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const selected = gfx?.selection.selectedElements ?? [];
    const edgelessTexts = selected.filter(
      (el): el is EdgelessTextBlockModel =>
        el instanceof EdgelessTextBlockModel,
    );
    const targetBlocks =
      inline.blocks.length > 0
        ? inline.blocks
        : getInlineTextBlocks(edgelessTexts);
    const isNumberedScheme =
      style === "decimal" ||
      style === "decimal-paren" ||
      style === "upper-alpha" ||
      style === "lower-alpha" ||
      style === "lower-alpha-paren" ||
      style === "upper-roman" ||
      style === "lower-roman";
    const listKind = isNumberedScheme ? "numbered" : "bulleted";
    if (targetBlocks.length === 0) {
      const textId = this.insertTextBox(listKind);
      if (textId) {
        const container = host.store.getBlock(textId)?.model as
          EdgelessTextBlockModel | undefined;
        const first = container?.children[0];
        if (first instanceof ListBlockModel) {
          host.store.updateBlock(first, { bulletStyle: style });
        }
      }
      this._recompute();
      return;
    }

    host.store.captureSync();
    const listBlocks = targetBlocks.filter(
      (b): b is ListBlockModel => b instanceof ListBlockModel,
    );
    if (listBlocks.length !== targetBlocks.length) {
      this.toggleList(listKind);
    }
    const refreshedInline =
      inline.blocks.length > 0
        ? this._getInlineSelectionTargets(host).blocks
        : [];
    const refreshed =
      refreshedInline.length > 0
        ? refreshedInline
        : inline.edgelessText
          ? getInlineTextBlocks([inline.edgelessText])
          : getInlineTextBlocks(edgelessTexts);
    for (const block of refreshed) {
      if (block instanceof ListBlockModel) {
        host.store.updateBlock(block, {
          type: listKind,
          bulletStyle: style,
        });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  indent = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const inline = this._getInlineSelectionTargets(host);
    const blockId = inline.blocks[0]?.id;
    host.store.captureSync();
    host.std.command.exec(indentBlock, blockId ? { blockId } : {});
    host.store.captureSync();
    this._recompute();
  };

  outdent = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const inline = this._getInlineSelectionTargets(host);
    const blockId = inline.blocks[0]?.id;
    host.store.captureSync();
    host.std.command.exec(dedentBlock, blockId ? { blockId } : {});
    host.store.captureSync();
    this._recompute();
  };

  setTextAlign = (align: TextAlign): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const inline = this._getInlineSelectionTargets(host);

    host.store.captureSync();
    if (inline.blocks.length > 0) {
      for (const block of inline.blocks) {
        host.store.updateBlock(block, { textAlign: align });
      }
      if (inline.edgelessText) {
        host.store.updateBlock(inline.edgelessText, { textAlign: align });
      }
    } else {
      const selected = gfx?.selection.selectedElements ?? [];
      for (const el of selected) {
        if (el instanceof EdgelessTextBlockModel) {
          host.store.updateBlock(el, { textAlign: align });
          for (const child of getInlineTextBlocks([el])) {
            host.store.updateBlock(child, { textAlign: align });
          }
        } else if (
          crud &&
          (el instanceof TextElementModel || el instanceof ShapeElementModel)
        ) {
          crud.updateElement(el.id, { textAlign: align });
        }
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  toggleList = (
    kind: "bulleted" | "numbered" | "todo",
    placeholder = "List item",
  ): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;

    const inline = this._getInlineSelectionTargets(host);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const selected = gfx?.selection.selectedElements ?? [];
    const edgelessTexts = selected.filter(
      (el): el is EdgelessTextBlockModel =>
        el instanceof EdgelessTextBlockModel,
    );

    const targetBlocks =
      inline.blocks.length > 0
        ? inline.blocks
        : getInlineTextBlocks(edgelessTexts);

    // When no text block is selected, immediately insert a new list box on the active slide.
    if (targetBlocks.length === 0) {
      this.insertTextBox(kind, placeholder);
      return;
    }

    const alreadyKind = targetBlocks.every(
      (b) => b instanceof ListBlockModel && b.props.type === kind,
    );
    const targetFlavour = alreadyKind ? "myoxus:paragraph" : "myoxus:list";
    const targetProps = alreadyKind ? { type: "text" } : { type: kind };

    const mountedBlocks = targetBlocks
      .map((b) => host.view.getBlock(b.id))
      .filter((b): b is NonNullable<typeof b> => b != null);

    host.store.captureSync();
    if (mountedBlocks.length === targetBlocks.length) {
      host.std.command.exec(updateBlockType, {
        selectedBlocks: mountedBlocks,
        flavour: targetFlavour,
        props: targetProps,
      });
    } else {
      // Headless / test fallback when block components are not DOM-mounted.
      for (const block of targetBlocks) {
        const parent = host.store.getParent(block);
        if (!parent) continue;
        const idx = parent.children.indexOf(block);
        const delta = block.props.text.toDelta();
        const nextId = host.store.addBlock(
          targetFlavour as never,
          {
            ...targetProps,
            text: new Text(),
          },
          parent.id,
          idx,
        );
        const created = host.store.getBlock(nextId)?.model as
          ParagraphBlockModel | ListBlockModel | undefined;
        if (created && delta.length > 0) {
          created.props.text.applyDelta(delta);
        }
        host.store.deleteBlock(block);
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  // ── Shape & Connector Styling ──────────────────────────────────────────────

  setFillColor = (color: string | null): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;
    const shapes = gfx.selection.selectedElements.filter(
      (el): el is ShapeElementModel => el instanceof ShapeElementModel,
    );
    if (shapes.length === 0) return;

    host.store.captureSync();
    for (const shape of shapes) {
      if (color === null) {
        crud.updateElement(shape.id, { filled: false });
      } else {
        crud.updateElement(shape.id, { filled: true, fillColor: color });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  setStrokeColor = (color: string | null): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;
    const selected = gfx.selection.selectedElements;

    host.store.captureSync();
    for (const el of selected) {
      if (el instanceof ShapeElementModel) {
        if (color === null) {
          crud.updateElement(el.id, { strokeStyle: StrokeStyle.None });
        } else {
          crud.updateElement(el.id, {
            strokeColor: color,
            ...(el.strokeStyle === StrokeStyle.None
              ? { strokeStyle: StrokeStyle.Solid }
              : {}),
          });
        }
      } else if (el instanceof ConnectorElementModel && color !== null) {
        crud.updateElement(el.id, { stroke: color });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  setStrokeWidth = (width: number): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;

    host.store.captureSync();
    for (const el of gfx.selection.selectedElements) {
      if (
        el instanceof ShapeElementModel ||
        el instanceof ConnectorElementModel
      ) {
        crud.updateElement(el.id, { strokeWidth: width });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  setStrokeStyle = (style: StrokeStyle): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;

    host.store.captureSync();
    for (const el of gfx.selection.selectedElements) {
      if (
        el instanceof ShapeElementModel ||
        el instanceof ConnectorElementModel
      ) {
        crud.updateElement(el.id, { strokeStyle: style });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  setConnectorMode = (mode: ConnectorMode): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;
    host.store.captureSync();
    for (const el of gfx.selection.selectedElements) {
      if (el instanceof ConnectorElementModel) {
        crud.updateElement(el.id, { mode });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  toggleConnectorArrow = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;
    const next =
      this._snapshot.style.rearEndpointStyle === PointStyle.None
        ? PointStyle.Arrow
        : PointStyle.None;
    host.store.captureSync();
    for (const el of gfx.selection.selectedElements) {
      if (el instanceof ConnectorElementModel) {
        crud.updateElement(el.id, { rearEndpointStyle: next });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  flipConnector = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;
    host.store.captureSync();
    for (const el of gfx.selection.selectedElements) {
      if (el instanceof ConnectorElementModel) {
        crud.updateElement(el.id, {
          frontEndpointStyle: el.rearEndpointStyle,
          rearEndpointStyle: el.frontEndpointStyle,
        });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  // ── Format Painter, Rotate & Lock ──────────────────────────────────────────

  pickFormatPainter = (locked = false): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const snap = this._snapshot;
    if (!snap.canPickFormatPainter) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const nonFrame = (gfx?.selection.selectedElements ?? []).filter(
      (el) => !isFrameBlock(el),
    );
    this._formatPainterData = {
      fontFamily: snap.text.fontFamily,
      fontSize: snap.text.fontSize,
      bold: snap.text.bold,
      italic: snap.text.italic,
      underline: snap.text.underline,
      strike: snap.text.strike,
      textColor: snap.text.textColor,
      highlightColor: snap.text.highlightColor,
      textAlign: snap.text.textAlign,
      verticalAlign: snap.text.verticalAlign,
      hasFill: snap.style.supportsFill,
      fillColor: snap.style.fillColor,
      hasStroke: snap.style.supportsStroke,
      strokeColor: snap.style.strokeColor,
      strokeWidth: snap.style.strokeWidth,
      strokeStyle: snap.style.strokeStyle,
    };
    this._formatPainterMode = locked ? "locked" : "once";
    this._formatPainterSourceSig = nonFrame
      .map((e) => e.id)
      .sort()
      .join(",");
    this._recompute();
  };

  cancelFormatPainter = (): void => {
    if (this._formatPainterMode === "off") return;
    this._formatPainterMode = "off";
    this._formatPainterData = null;
    this._formatPainterSourceSig = "";
    this._recompute();
  };

  private _applyCopiedFormat(
    host: EditorHost,
    targets: readonly GfxModel[],
    copied: CopiedFormatBundle,
  ): void {
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!crud) return;
    const fontWeight = copied.bold ? FontWeight.Bold : FontWeight.Regular;
    const fontStyle = copied.italic ? FontStyle.Italic : FontStyle.Normal;

    host.store.captureSync();
    for (const el of targets) {
      if (el instanceof EdgelessTextBlockModel) {
        withoutEdgelessTextInlineReset(host.store, () => {
          host.store.updateBlock(el, {
            fontFamily: copied.fontFamily as FontFamily,
            fontWeight,
            fontStyle,
            textAlign: copied.textAlign,
            ...(copied.textColor ? { color: copied.textColor } : {}),
          });
          for (const child of getInlineTextBlocks([el])) {
            host.store.updateBlock(child, { textAlign: copied.textAlign });
            if (child.props.text.length > 0) {
              child.props.text.format(0, child.props.text.length, {
                fontFamily: copied.fontFamily,
                ...(copied.fontSize ? { fontSize: copied.fontSize } : {}),
                bold: copied.bold ? true : null,
                italic: copied.italic ? true : null,
                underline: copied.underline ? true : null,
                strike: copied.strike ? true : null,
                ...(copied.textColor ? { color: copied.textColor } : {}),
                background: copied.highlightColor,
              });
            }
          }
        });
      } else if (el instanceof ShapeElementModel) {
        crud.updateElement(el.id, {
          fontFamily: copied.fontFamily as FontFamily,
          ...(copied.fontSize ? { fontSize: copied.fontSize } : {}),
          fontWeight,
          fontStyle,
          textDecoration: copied.underline ? "underline" : "none",
          textAlign: copied.textAlign,
          textVerticalAlign: copied.verticalAlign,
          ...(copied.textColor ? { color: copied.textColor } : {}),
          ...(copied.hasFill
            ? copied.fillColor
              ? { filled: true, fillColor: copied.fillColor }
              : { filled: false }
            : {}),
          ...(copied.hasStroke
            ? {
                strokeWidth: copied.strokeWidth,
                strokeStyle: copied.strokeStyle,
                ...(copied.strokeColor
                  ? { strokeColor: copied.strokeColor }
                  : {}),
              }
            : {}),
        });
      } else if (el instanceof TextElementModel) {
        crud.updateElement(el.id, {
          fontFamily: copied.fontFamily as FontFamily,
          ...(copied.fontSize ? { fontSize: copied.fontSize } : {}),
          fontWeight,
          fontStyle,
          textAlign: copied.textAlign,
          ...(copied.textColor ? { color: copied.textColor } : {}),
        });
      } else if (el instanceof ConnectorElementModel && copied.hasStroke) {
        crud.updateElement(el.id, {
          strokeWidth: copied.strokeWidth,
          strokeStyle: copied.strokeStyle,
          ...(copied.strokeColor ? { stroke: copied.strokeColor } : {}),
        });
      }
    }
    host.store.captureSync();
  }

  rotateSelection = (deltaDeg = 90): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;
    const targets = gfx.selection.selectedElements.filter(
      (el) => !isFrameBlock(el),
    );
    if (targets.length === 0) return;

    host.store.captureSync();
    for (const el of targets) {
      if (el instanceof ShapeElementModel || el instanceof TextElementModel) {
        const nextRotate = ((el.rotate ?? 0) + deltaDeg) % 360;
        crud.updateElement(el.id, { rotate: nextRotate });
      } else if (
        el instanceof EdgelessTextBlockModel ||
        el instanceof ImageBlockModel
      ) {
        const nextRotate = ((el.props.rotate ?? 0) + deltaDeg) % 360;
        host.store.updateBlock(el, { rotate: nextRotate });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  toggleLock = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;
    const targets = gfx.selection.selectedElements.filter(
      (el) => !isFrameBlock(el),
    );
    if (targets.length === 0) return;

    const nextLocked = !this._snapshot.isLocked;
    host.store.captureSync();
    for (const el of targets) {
      if ("flavour" in el) {
        host.store.updateBlock(el as never, { lockedBySelf: nextLocked });
      } else {
        crud.updateElement(el.id, { lockedBySelf: nextLocked });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  // ── Arrange, Align, Group, Duplicate & Delete ──────────────────────────────

  reorder = (direction: ReorderingType): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;

    const targets = gfx.selection.selectedElements.filter(
      (el) => !isFrameBlock(el),
    );
    if (targets.length === 0) return;

    const frames = this._getSortedFrames(host);
    const activeFrame = this._resolveActiveFrame(host, frames);
    const backdrop = activeFrame
      ? this._findMasterBackdropOnFrame(host, activeFrame)
      : null;

    host.store.captureSync();
    for (const el of targets) {
      let nextIndex = gfx.layer.getReorderedIndex(el, direction);
      if (
        direction === "back" &&
        backdrop &&
        el.id !== backdrop.id &&
        nextIndex <= backdrop.index
      ) {
        nextIndex = safeIndexBetween(
          backdrop.index,
          el.index > backdrop.index ? el.index : null,
        );
      }
      if ("flavour" in el) {
        host.store.updateBlock(el as never, { index: nextIndex });
      } else {
        crud.updateElement(el.id, { index: nextIndex });
      }
    }
    host.store.captureSync();
    this._recompute();
  };

  align = (mode: PresentationAlignAction): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;

    const targets = gfx.selection.selectedElements.filter(
      (el) => !isFrameBlock(el),
    );
    if (targets.length === 0) return;

    const axis: "x" | "y" =
      mode === "left" || mode === "center-x" || mode === "right" ? "x" : "y";
    const edge: "min" | "mid" | "max" =
      mode === "left" || mode === "top"
        ? "min"
        : mode === "center-x" || mode === "center-y"
          ? "mid"
          : "max";

    let refMin: number;
    let refMax: number;

    if (targets.length === 1) {
      const frames = this._getSortedFrames(host);
      const owner =
        this._findOwningFrame(targets[0], frames) ??
        this._resolveActiveFrame(host, frames);
      if (!owner) return;
      const fb = Bound.deserialize(owner.xywh);
      const inset = edge === "mid" ? 0 : SLIDE_EDGE_MARGIN;
      refMin = (axis === "x" ? fb.x : fb.y) + inset;
      refMax = (axis === "x" ? fb.x + fb.w : fb.y + fb.h) - inset;
    } else {
      const bounds = targets.map((m) => m.elementBound);
      refMin = Math.min(...bounds.map((b) => (axis === "x" ? b.minX : b.minY)));
      refMax = Math.max(...bounds.map((b) => (axis === "x" ? b.maxX : b.maxY)));
    }
    const refMid = (refMin + refMax) / 2;

    host.store.captureSync();
    for (const model of targets) {
      const outer = model.elementBound;
      const box = Bound.deserialize(model.xywh);
      const oStart = axis === "x" ? outer.minX : outer.minY;
      const oEnd = axis === "x" ? outer.maxX : outer.maxY;
      const iStart = axis === "x" ? box.x : box.y;
      const iSize = axis === "x" ? box.w : box.h;
      const iEnd = iStart + iSize;

      let nextCoord: number;
      if (edge === "min") {
        nextCoord = refMin + (iStart - oStart);
      } else if (edge === "mid") {
        nextCoord = refMid - iSize / 2;
      } else {
        nextCoord = refMax - iSize + (iEnd - oEnd);
      }
      if (axis === "x") box.x = nextCoord;
      else box.y = nextCoord;

      updateXYWH(model, box, crud.updateElement, host.store.updateBlock);
    }
    host.store.captureSync();
    this._recompute();
  };

  distribute = (axis: "x" | "y"): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;

    const targets = gfx.selection.selectedElements.filter(
      (el) => !isFrameBlock(el),
    );
    if (targets.length < 3) return;

    const read = (b: Bound) =>
      axis === "x"
        ? { start: b.minX, end: b.maxX, size: b.w }
        : { start: b.minY, end: b.maxY, size: b.h };

    const ordered = [...targets].sort(
      (a, b) => read(a.elementBound).start - read(b.elementBound).start,
    );
    const spans = ordered.map((m) => read(m.elementBound));
    const totalOccupied = spans.reduce((acc, s) => acc + s.size, 0);
    const gap =
      (spans[spans.length - 1].end - spans[0].start - totalOccupied) /
      (ordered.length - 1);

    host.store.captureSync();
    let cursor = spans[0].end + gap;
    for (let i = 1; i < ordered.length - 1; i++) {
      const box = Bound.deserialize(ordered[i].xywh);
      const centered =
        cursor + spans[i].size / 2 - (axis === "x" ? box.w : box.h) / 2;
      if (axis === "x") box.x = centered;
      else box.y = centered;
      updateXYWH(ordered[i], box, crud.updateElement, host.store.updateBlock);
      cursor += spans[i].size + gap;
    }
    host.store.captureSync();
    this._recompute();
  };

  group = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    host.store.captureSync();
    host.std.command.exec(createGroupFromSelectedCommand);
    host.store.captureSync();
    this._recompute();
  };

  ungroup = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!gfx) return;
    const groups = gfx.selection.selectedElements.filter(
      (el): el is GroupElementModel => el instanceof GroupElementModel,
    );
    if (groups.length === 0) return;

    host.store.captureSync();
    for (const g of groups) {
      host.std.command.exec(ungroupCommand, { group: g });
    }
    host.store.captureSync();
    this._recompute();
  };

  duplicateSelection = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!gfx) return;

    const targets = gfx.selection.selectedElements.filter(
      (el) => !isFrameBlock(el),
    );
    if (targets.length === 0) return;

    const frames = this._getSortedFrames(host);
    const activeFrame = this._resolveActiveFrame(host, frames);
    const clonedIds: string[] = [];

    host.store.captureSync();
    for (const el of targets) {
      const clone = this._cloneSingleElement(host, el, 24, 24);
      if (clone) {
        clonedIds.push(clone.id);
        this._attachToFrame(host, activeFrame, clone.id);
      }
    }
    host.store.captureSync();

    if (clonedIds.length > 0) {
      gfx.selection.set({ elements: clonedIds, editing: false });
    }
    this._recompute();
  };

  deleteSelection = (): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    if (!gfx || !crud) return;

    const selected = [...gfx.selection.selectedElements];
    if (selected.length === 0) return;

    host.store.captureSync();
    for (const el of selected) {
      if (isFrameBlock(el)) {
        host.store.deleteBlock(el);
      } else {
        crud.removeElement(el.id);
      }
    }
    gfx.selection.set({ elements: [], editing: false });
    host.store.captureSync();
    this._recompute();
  };

  // ── Internal Cloning Helpers ───────────────────────────────────────────────

  private _collectSlideElements(
    host: EditorHost,
    frame: FrameBlockModel,
  ): GfxModel[] {
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    const surface = getSurfaceBlock(host.store);
    if (!gfx || !surface) return [];

    const seen = new Set<string>();
    const result: GfxModel[] = [];
    const frameBound = Bound.deserialize(frame.xywh);

    const addIfOwned = (el: GfxModel | null | undefined) => {
      if (!el || isFrameBlock(el) || seen.has(el.id)) return;
      seen.add(el.id);
      result.push(el);
    };

    for (const childId of Object.keys(frame.props.childElementIds ?? {})) {
      const candidate = gfx.getElementById(childId);
      if (candidate && "elementBound" in candidate) {
        addIfOwned(candidate);
      }
    }

    for (const el of surface.elementModels) {
      if (seen.has(el.id)) continue;
      const b = el.elementBound;
      const cx = b.x + b.w / 2;
      const cy = b.y + b.h / 2;
      if (
        cx >= frameBound.x &&
        cx <= frameBound.x + frameBound.w &&
        cy >= frameBound.y &&
        cy <= frameBound.y + frameBound.h
      ) {
        addIfOwned(el);
      }
    }

    for (const child of surface.children) {
      if (isFrameBlock(child) || seen.has(child.id)) continue;
      const model = gfx.getElementById(child.id);
      if (!model || !("elementBound" in model)) continue;
      const b = model.elementBound;
      const cx = b.x + b.w / 2;
      const cy = b.y + b.h / 2;
      if (
        cx >= frameBound.x &&
        cx <= frameBound.x + frameBound.w &&
        cy >= frameBound.y &&
        cy <= frameBound.y + frameBound.h
      ) {
        addIfOwned(model);
      }
    }

    return result;
  }

  private _cloneSingleElement(
    host: EditorHost,
    el: GfxModel,
    dx: number,
    dy: number,
  ): GfxModel | null {
    const surface = getSurfaceBlock(host.store);
    const crud = host.std.getOptional(EdgelessCRUDIdentifier);
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!surface || !crud || !gfx) return null;

    if (el instanceof ShapeElementModel) {
      const b = Bound.deserialize(el.xywh);
      const nextBound = new Bound(b.x + dx, b.y + dy, b.w, b.h);
      const shapeDelta = el.text ? el.text.toDelta() : null;
      const id = crud.addElement(CanvasElementType.SHAPE, {
        shapeType: el.shapeType,
        shapeStyle: el.shapeStyle,
        radius: el.radius,
        xywh: nextBound.serialize(),
        filled: el.filled,
        fillColor: el.fillColor,
        strokeColor: el.strokeColor,
        strokeWidth: el.strokeWidth,
        strokeStyle: el.strokeStyle,
        color: el.color,
        fontSize: el.fontSize,
        fontFamily: el.fontFamily,
        fontWeight: el.fontWeight,
        fontStyle: el.fontStyle,
        textAlign: el.textAlign,
        textDecoration: el.textDecoration,
        rotate: el.rotate,
        deckRole: (el as unknown as { deckRole?: string }).deckRole,
        ...(shapeDelta ? { text: new Text() } : {}),
      });
      const created = id ? gfx.getElementById(id) : null;
      if (
        created instanceof ShapeElementModel &&
        created.text &&
        shapeDelta &&
        shapeDelta.length > 0
      ) {
        created.text.applyDelta(shapeDelta);
      }
      return created && "elementBound" in created ? created : null;
    }

    if (el instanceof TextElementModel) {
      const b = Bound.deserialize(el.xywh);
      const nextBound = new Bound(b.x + dx, b.y + dy, b.w, b.h);
      const textDelta = el.text.toDelta();
      const id = crud.addElement(CanvasElementType.TEXT, {
        xywh: nextBound.serialize(),
        text: new Text(),
        color: el.color,
        fontSize: el.fontSize,
        fontFamily: el.fontFamily,
        fontWeight: el.fontWeight,
        fontStyle: el.fontStyle,
        textAlign: el.textAlign,
        hasMaxWidth: el.hasMaxWidth,
        rotate: el.rotate,
      });
      const created = id ? gfx.getElementById(id) : null;
      if (created instanceof TextElementModel && textDelta.length > 0) {
        created.text.applyDelta(textDelta);
      }
      return created && "elementBound" in created ? created : null;
    }

    if (el instanceof ConnectorElementModel) {
      const srcPos = el.source.position;
      const tgtPos = el.target.position;
      if (!srcPos || !tgtPos) return null;
      const id = crud.addElement(CanvasElementType.CONNECTOR, {
        mode: el.mode,
        stroke: el.stroke,
        strokeWidth: el.strokeWidth,
        strokeStyle: el.strokeStyle,
        rough: el.rough,
        frontEndpointStyle: el.frontEndpointStyle,
        rearEndpointStyle: el.rearEndpointStyle,
        source: { position: [srcPos[0] + dx, srcPos[1] + dy] },
        target: { position: [tgtPos[0] + dx, tgtPos[1] + dy] },
      });
      const created = id ? gfx.getElementById(id) : null;
      return created && "elementBound" in created ? created : null;
    }

    if (el instanceof EdgelessTextBlockModel) {
      const b = Bound.deserialize(el.xywh);
      const nextBound = new Bound(b.x + dx, b.y + dy, b.w, b.h);
      const newId = crud.addBlock(
        "myoxus:edgeless-text",
        {
          xywh: nextBound.serialize(),
          color: el.props.color,
          fontFamily: el.props.fontFamily,
          fontStyle: el.props.fontStyle,
          fontWeight: el.props.fontWeight,
          textAlign: el.props.textAlign,
          hasMaxWidth: el.props.hasMaxWidth,
          rotate: el.props.rotate,
          scale: el.props.scale,
          deckRole: el.props.deckRole,
        },
        surface.id,
      );
      for (const child of el.children) {
        if (child instanceof ParagraphBlockModel) {
          const delta = child.props.text.toDelta();
          const cId = host.store.addBlock(
            "myoxus:paragraph",
            {
              type: child.props.type,
              textAlign: child.props.textAlign,
              text: new Text(),
            },
            newId,
          );
          const createdChild = host.store.getBlock(cId)?.model as
            ParagraphBlockModel | undefined;
          if (createdChild && delta.length > 0) {
            createdChild.props.text.applyDelta(delta);
          }
        } else if (child instanceof ListBlockModel) {
          const delta = child.props.text.toDelta();
          const cId = host.store.addBlock(
            "myoxus:list",
            {
              type: child.props.type,
              bulletStyle: child.props.bulletStyle,
              checked: child.props.checked,
              textAlign: child.props.textAlign,
              text: new Text(),
            },
            newId,
          );
          const createdChild = host.store.getBlock(cId)?.model as
            ListBlockModel | undefined;
          if (createdChild && delta.length > 0) {
            createdChild.props.text.applyDelta(delta);
          }
        }
      }
      const created = gfx.getElementById(newId);
      return created && "elementBound" in created ? created : null;
    }

    if (el instanceof ImageBlockModel) {
      const b = Bound.deserialize(el.xywh);
      const nextBound = new Bound(b.x + dx, b.y + dy, b.w, b.h);
      const newId = crud.addBlock(
        "myoxus:image",
        {
          xywh: nextBound.serialize(),
          sourceId: el.props.sourceId,
          width: el.props.width,
          height: el.props.height,
          caption: el.props.caption,
          rotate: el.props.rotate,
        },
        surface.id,
      );
      const created = gfx.getElementById(newId);
      return created && "elementBound" in created ? created : null;
    }

    return null;
  }
}
