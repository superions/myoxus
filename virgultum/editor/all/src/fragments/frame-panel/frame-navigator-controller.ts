// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  computed,
  effect,
  signal,
  type ReadonlySignal,
} from "@preact/signals-core";
import {
  EdgelessFrameManager,
  EdgelessFrameManagerIdentifier,
  PresentTool,
  withoutEdgelessTextInlineReset,
  type NavigatorMode,
} from "@virgultum/canvas/blocks";
import {
  EdgelessLegacySlotIdentifier,
  getSurfaceBlock,
} from "@virgultum/canvas-runtime/surface";
import { ViewExtensionManagerIdentifier } from "@virgultum/core/extensions";
import {
  DefaultTheme,
  normalizeTableHeaderRows,
  type FrameBlockModel,
} from "@virgultum/core/models";
import { DisposableGroup } from "@virgultum/core/primitives/disposable";
import { Bound, deserializeXYWH } from "@virgultum/core/primitives/gfx";
import {
  BlockStdScope,
  LifeCycleWatcher,
  type EditorHost,
} from "@virgultum/core/runtime";
import {
  generateKeyBetweenV2,
  GfxControllerIdentifier,
  normalizeSlideTransition,
  type DeckRole,
  type PresentationDeckMeta,
  type SlideTransition,
} from "@virgultum/core/runtime/gfx";
import * as Y from "yjs";
import {
  DocModeExtension,
  DocModeProvider,
  EditPropsStore,
  ThemeProvider,
  ViewportElementExtension,
} from "@virgultum/core/services";
import {
  hasFixedTextOwner,
  Text,
  type Doc,
  type ExtensionType,
  type Query,
  type Store,
} from "@virgultum/core/store";

export type FrameNavigatorSettings = Readonly<{
  darkBackground: boolean;
  fillScreen: boolean;
  hideToolbar: boolean;
}>;

export type FrameNavigatorItem = Readonly<{
  id: string;
  index: number;
  presentationIndex: string;
  title: string;
  notes: string;
  hidden: boolean;
  selected: boolean;
  xywh: string;
  elementCount: number;
  slideLayout?: string;
  transition?: SlideTransition;
}>;

export type FrameNavigatorState = Readonly<{
  frames: readonly FrameNavigatorItem[];
  selectedIds: readonly string[];
  readonly: boolean;
  settings: FrameNavigatorSettings;
  deckMeta?: PresentationDeckMeta;
}>;

export interface PresentationLayoutRichChildSnapshot {
  readonly flavour: string;
  readonly props: Readonly<Record<string, unknown>>;
  readonly text?: string;
  readonly delta?: readonly Record<string, unknown>[];
  readonly children?: readonly PresentationLayoutRichChildSnapshot[];
  readonly tableCellDeltas?: Readonly<
    Record<string, readonly Record<string, unknown>[]>
  >;
}

export interface PresentationLayoutConnectorEndpoints {
  readonly sourceId?: string;
  readonly sourcePosition?: readonly [number, number];
  readonly targetId?: string;
  readonly targetPosition?: readonly [number, number];
}

export interface PresentationLayoutElementSnapshot {
  readonly id: string;
  readonly kind: "surface-element" | "block";
  readonly type: string;
  readonly relativeRect: readonly [number, number, number, number];
  readonly index?: string;
  readonly deckRole?: DeckRole;
  readonly morphKey?: string;
  readonly props: Readonly<Record<string, unknown>>;
  readonly text?: string;
  readonly delta?: readonly Record<string, unknown>[];
  readonly richChildren?: readonly PresentationLayoutRichChildSnapshot[];
  readonly groupChildIds?: readonly string[];
  readonly connectorEndpoints?: PresentationLayoutConnectorEndpoints;
}

export interface PresentationLayoutSnapshot {
  readonly id: string;
  readonly role: string;
  readonly title: string;
  readonly width: number;
  readonly height: number;
  readonly background?: string;
  readonly elements: readonly PresentationLayoutElementSnapshot[];
}

export interface PresentationTemplateApplyPayload {
  readonly deckMeta: PresentationDeckMeta;
  readonly layouts: readonly PresentationLayoutSnapshot[];
}

export type FrameNavigatorOptions = {
  fitPadding?: readonly number[];
};

export type FramePreviewOptions = {
  width?: number;
  height?: number;
};

const DEFAULT_PREVIEW_WIDTH = 280;
const DEFAULT_PREVIEW_HEIGHT = 166;
const PREVIEW_ZOOM_MIN = 0.02;
const DEFAULT_SLIDE_SIZE: [number, number] = [1600, 900];
const SLIDE_HORIZONTAL_GAP = 160;
const MASTER_DECK_ROLES = new Set<DeckRole>([
  "master-backdrop",
  "master-chrome",
  "slide-number",
]);

function safeGenerateKeyBetween(a: string | null, b: string | null): string {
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

function isMasterDeckRole(role: unknown): role is DeckRole {
  return typeof role === "string" && MASTER_DECK_ROLES.has(role as DeckRole);
}

type ThemeColorResolver = (value: unknown) => string | undefined;

function unwrapCssVarName(raw: string): string {
  const match = /^var\(\s*(--[^,\s)]+)/i.exec(raw.trim());
  return match ? match[1] : raw.trim();
}

const UNRESOLVED_COLOR_FALLBACK = "__myoxus_unresolved_color__";

function createThemeColorResolver(host: EditorHost): ThemeColorResolver {
  const themeProvider = host.std.getOptional(ThemeProvider);
  return (value: unknown): string | undefined => {
    if (value == null) return undefined;
    if (themeProvider) {
      const normalized =
        typeof value === "string" ? unwrapCssVarName(value) : value;
      try {
        // Resolve the symbolic token first with a sentinel fallback so partial
        // `{ light }` / `{ dark }` objects or missing CSS custom properties do
        // not silently collapse to `DefaultTheme.transparent`.
        const symbolic = themeProvider.getColorValue(
          normalized as never,
          UNRESOLVED_COLOR_FALLBACK as never,
          false,
        );
        if (
          typeof symbolic !== "string" ||
          symbolic.trim().length === 0 ||
          symbolic === UNRESOLVED_COLOR_FALLBACK
        ) {
          return undefined;
        }
        const resolved = themeProvider.getColorValue(
          normalized as never,
          UNRESOLVED_COLOR_FALLBACK as never,
          true,
        );
        if (
          typeof resolved !== "string" ||
          resolved.trim().length === 0 ||
          resolved === UNRESOLVED_COLOR_FALLBACK
        ) {
          return undefined;
        }
        const trimmedSymbolic = symbolic.trim().toLowerCase();
        const trimmedResolved = resolved.trim();
        if (
          trimmedSymbolic.startsWith("--") &&
          !trimmedSymbolic.endsWith("transparent") &&
          trimmedResolved.toLowerCase() ===
            String(DefaultTheme.transparent).toLowerCase()
        ) {
          return undefined;
        }
        return trimmedResolved;
      } catch {
        // Fall back to direct string/object parsing below.
      }
    }
    return undefined;
  };
}

function isExplicitlyTransparentColor(
  value: unknown,
  resolveColor?: ThemeColorResolver,
): boolean {
  if (value == null) return false;
  const resolved = resolveColor?.(value);
  const candidate =
    resolved ?? (typeof value === "string" ? value.trim() : undefined);
  if (!candidate) return false;
  const lower = candidate.toLowerCase();
  if (
    lower === "transparent" ||
    lower === String(DefaultTheme.transparent).toLowerCase()
  ) {
    return true;
  }
  const rgba = /^rgba\(\s*\d+\s*,\s*\d+\s*,\s*\d+\s*,\s*([0-9.]+)\s*\)$/i.exec(
    lower,
  );
  if (rgba && Number(rgba[1]) <= 0.01) return true;
  const hex4 = /^#([0-9a-f]{4})$/i.exec(lower);
  if (hex4 && Number.parseInt(hex4[1][3], 16) === 0) return true;
  const hex8 = /^#([0-9a-f]{8})$/i.exec(lower);
  if (hex8 && Number.parseInt(hex8[1].slice(6, 8), 16) === 0) return true;
  return false;
}

function parseColorRgb(
  value: unknown,
  resolveColor?: ThemeColorResolver,
): readonly [number, number, number] | null {
  let raw: string | null = null;
  if (resolveColor) {
    const resolved = resolveColor(value);
    if (resolved) raw = resolved;
  }
  if (!raw && typeof value === "string") {
    raw = value.trim();
  } else if (!raw && value && typeof value === "object") {
    const rec = value as Record<string, unknown>;
    const candidate = rec.normal ?? rec.light ?? rec.dark;
    if (typeof candidate === "string") raw = candidate.trim();
  }
  if (!raw || isExplicitlyTransparentColor(raw)) return null;

  const hex = /^#([0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.exec(raw);
  if (hex) {
    const digits = hex[1];
    if (digits.length === 3 || digits.length === 4) {
      return [
        Number.parseInt(digits[0] + digits[0], 16),
        Number.parseInt(digits[1] + digits[1], 16),
        Number.parseInt(digits[2] + digits[2], 16),
      ];
    }
    return [
      Number.parseInt(digits.slice(0, 2), 16),
      Number.parseInt(digits.slice(2, 4), 16),
      Number.parseInt(digits.slice(4, 6), 16),
    ];
  }

  const rgb = /^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i.exec(raw);
  if (rgb) {
    return [
      Math.min(255, Number(rgb[1])),
      Math.min(255, Number(rgb[2])),
      Math.min(255, Number(rgb[3])),
    ];
  }
  return null;
}

function relativeLuminance(rgb: readonly [number, number, number]): number {
  const [r, g, b] = rgb.map((channel) => {
    const s = channel / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(
  a: readonly [number, number, number],
  b: readonly [number, number, number],
): number {
  const la = relativeLuminance(a);
  const lb = relativeLuminance(b);
  const lighter = Math.max(la, lb);
  const darker = Math.min(la, lb);
  return (lighter + 0.05) / (darker + 0.05);
}

const MIN_WCAG_AA_CONTRAST = 4.5;

function pickContrastingTextColor(
  bgRgb: readonly [number, number, number],
  matchedLayout: PresentationLayoutSnapshot,
  deckMeta: PresentationDeckMeta,
  resolveColor?: ThemeColorResolver,
): string {
  const candidates: string[] = [];
  for (const el of matchedLayout.elements) {
    if (isMasterDeckRole(el.deckRole)) continue;
    const propColor = el.props?.color;
    if (typeof propColor === "string") candidates.push(propColor);
    if (el.richChildren) {
      for (const child of el.richChildren) {
        if (child.delta) {
          for (const op of child.delta) {
            const attrs = op.attributes as Record<string, unknown> | undefined;
            if (typeof attrs?.color === "string") candidates.push(attrs.color);
          }
        }
      }
    }
  }
  if (typeof deckMeta.theme?.textColor === "string") {
    candidates.push(deckMeta.theme.textColor);
  }
  for (const candidate of candidates) {
    const rgb = parseColorRgb(candidate, resolveColor);
    if (rgb && contrastRatio(rgb, bgRgb) >= MIN_WCAG_AA_CONTRAST) {
      return candidate;
    }
  }
  return relativeLuminance(bgRgb) < 0.35 ? "#f8fafc" : "#0f172a";
}

function adaptYTextContrast(
  yText: Y.Text,
  bgRgb: readonly [number, number, number],
  targetColor: string,
  resolveColor?: ThemeColorResolver,
): void {
  if (hasFixedTextOwner(yText)) return;
  const ops = yText.toDelta() as Array<{
    insert?: unknown;
    attributes?: Record<string, unknown>;
  }>;
  let offset = 0;
  for (const op of ops) {
    const len = typeof op.insert === "string" ? op.insert.length : 1;
    const rawColor = op.attributes?.color;
    if (typeof rawColor === "string") {
      const rgb = parseColorRgb(rawColor, resolveColor);
      if (rgb && contrastRatio(rgb, bgRgb) < MIN_WCAG_AA_CONTRAST) {
        yText.format(offset, len, { color: targetColor });
      }
    }
    offset += len;
  }
}

function unflattenTableProps(
  flatProps: Readonly<Record<string, unknown>>,
  tableCellDeltas?: Readonly<
    Record<string, readonly Record<string, unknown>[]>
  >,
): Record<string, unknown> {
  const nested: Record<string, unknown> = {};
  const setPath = (
    root: Record<string, unknown>,
    path: string,
    value: unknown,
  ) => {
    const parts = path.split(".");
    let cursor = root;
    for (let i = 0; i < parts.length - 1; i++) {
      const part = parts[i];
      if (
        !part ||
        part === "__proto__" ||
        part === "constructor" ||
        part === "prototype"
      ) {
        return;
      }
      const existing = Object.hasOwn(cursor, part) ? cursor[part] : undefined;
      if (
        !existing ||
        typeof existing !== "object" ||
        Array.isArray(existing)
      ) {
        cursor[part] = {};
      }
      cursor = cursor[part] as Record<string, unknown>;
    }
    const leaf = parts[parts.length - 1];
    if (
      !leaf ||
      leaf === "__proto__" ||
      leaf === "constructor" ||
      leaf === "prototype"
    ) {
      return;
    }
    cursor[leaf] = value;
  };

  for (const [key, value] of Object.entries(flatProps)) {
    if (key === "__proto__" || key === "constructor" || key === "prototype") {
      continue;
    }
    if (key.includes(".")) {
      if (/^cells\.[^.]+\.text$/.test(key)) {
        const cellKey = key.slice("cells.".length, -".text".length);
        const delta = tableCellDeltas?.[cellKey];
        const cellText =
          delta && delta.length > 0
            ? new Text(delta as never)
            : new Text(typeof value === "string" ? value : "");
        setPath(nested, key, cellText);
      } else {
        setPath(nested, key, value);
      }
    } else if (key === "cells" && value && typeof value === "object") {
      const rebuiltCells: Record<string, unknown> = {};
      for (const [cellKey, rawCell] of Object.entries(
        value as Record<string, unknown>,
      )) {
        if (
          cellKey === "__proto__" ||
          cellKey === "constructor" ||
          cellKey === "prototype"
        ) {
          continue;
        }
        if (!rawCell || typeof rawCell !== "object") continue;
        const cellRecord = { ...(rawCell as Record<string, unknown>) };
        const delta = tableCellDeltas?.[cellKey];
        if (delta && delta.length > 0) {
          cellRecord.text = new Text(delta as never);
        } else if (typeof cellRecord.text === "string") {
          cellRecord.text = new Text(cellRecord.text);
        } else if (cellRecord.text === undefined) {
          cellRecord.text = new Text("");
        }
        rebuiltCells[cellKey] = cellRecord;
      }
      nested.cells = rebuiltCells;
    } else {
      nested[key] = value;
    }
  }
  return nested;
}

const PREVIEW_STYLE_ID = "myoxus-frame-navigator-preview-styles";
const PREVIEW_BACKGROUND_RESET = [
  "[data-frame-preview-viewport] .edgeless-background { background: transparent none; }",
  // Descendant edgeless blocks (e.g. `.myoxus-edgeless-block-child`, notes)
  // declare `pointer-events: all`, which would otherwise intercept clicks and
  // drags on the thumbnail card. Keep the entire readonly preview inert.
  "[data-frame-preview-viewport], [data-frame-preview-viewport] * { pointer-events: none !important; }",
].join("\n");

const PREVIEW_DOC_QUERY: Query = {
  mode: "loose",
  match: [
    {
      flavour: "myoxus:frame",
      viewType: "hidden",
    },
  ],
};

// Ref-count the shared readonly preview store per Doc so unmounting one frame
// thumbnail never disposes the store still used by sibling frame cards.
const previewStoreRefs = new WeakMap<Doc, { count: number; store: Store }>();

function acquirePreviewStore(doc: Doc): Store {
  const existing = previewStoreRefs.get(doc);
  if (existing) {
    existing.count += 1;
    return existing.store;
  }
  const store = doc.getStore({ readonly: true, query: PREVIEW_DOC_QUERY });
  previewStoreRefs.set(doc, { count: 1, store });
  return store;
}

function releasePreviewStore(doc: Doc): void {
  const existing = previewStoreRefs.get(doc);
  if (!existing) return;
  existing.count -= 1;
  if (existing.count <= 0) {
    previewStoreRefs.delete(doc);
    doc.removeStore({ query: PREVIEW_DOC_QUERY });
  }
}

function ensurePreviewStyles(doc: Document): void {
  if (!doc.head || doc.getElementById(PREVIEW_STYLE_ID)) return;
  const style = doc.createElement("style");
  style.id = PREVIEW_STYLE_ID;
  style.textContent = PREVIEW_BACKGROUND_RESET;
  doc.head.append(style);
}

function normalizePadding(
  padding?: readonly number[],
): [number, number, number, number] {
  return [0, 1, 2, 3].map((idx) => {
    const value = padding?.[idx];
    return typeof value === "number" && Number.isFinite(value) ? value : 0;
  }) as [number, number, number, number];
}

function readSettings(host: EditorHost | null): FrameNavigatorSettings {
  if (!host) {
    return {
      darkBackground: true,
      fillScreen: false,
      hideToolbar: false,
    };
  }
  const editProps = host.std.getOptional(EditPropsStore);
  return {
    darkBackground: editProps?.getStorage("presentBlackBackground") ?? true,
    fillScreen: editProps?.getStorage("presentFillScreen") ?? false,
    hideToolbar: editProps?.getStorage("presentHideToolbar") ?? false,
  };
}

/**
 * Signal-driven controller owning the Edgeless frame list, selection sync,
 * presentation ordering, settings, and lightweight thumbnail preview mounts.
 *
 * Designed to stay stable across Page/Edgeless `EditorHost` swaps via
 * {@link setHost} so React consumers do not tear down preview mounts on mode
 * switches.
 */
export class FrameNavigatorController {
  private _host: EditorHost | null;
  private readonly _fitPadding: readonly number[];
  private readonly _revision$ = signal(0);
  private readonly _selected$ = signal<readonly string[]>([]);
  private readonly _settings$ = signal<FrameNavigatorSettings>({
    darkBackground: true,
    fillScreen: false,
    hideToolbar: false,
  });
  private readonly _snapshot: ReadonlySignal<FrameNavigatorState>;

  private _subscribers = 0;
  private _hostDisposables: DisposableGroup | null = null;
  private _titleDisposables: DisposableGroup | null = null;
  private _observedTextNodes = new WeakSet<Y.Text>();
  private _lastDocId: string | null = null;
  private _pendingPresentationStart: {
    readonly docId: string;
    readonly mode: NavigatorMode;
    readonly startFrameId?: string;
  } | null = null;

  constructor(host: EditorHost | null, options: FrameNavigatorOptions = {}) {
    this._host = host;
    this._fitPadding = options.fitPadding ?? [];
    this._settings$.value = readSettings(host);
    this._lastDocId = host?.store.id ?? null;
    this._snapshot = computed(() => this._project());
  }

  get host(): EditorHost | null {
    return this._host;
  }

  /** Rebinds the active EditorHost without resetting controller identity. */
  setHost(host: EditorHost | null): void {
    if (this._host === host) return;
    const prevDocId = this._lastDocId;
    this._host = host;
    this._settings$.value = readSettings(host);

    if (!host) {
      this._selected$.value = [];
      this._lastDocId = null;
      this._pendingPresentationStart = null;
    } else if (prevDocId && prevDocId !== host.store.id) {
      this._selected$.value = [];
      this._lastDocId = host.store.id;
      this._pendingPresentationStart = null;
    } else {
      this._lastDocId = host.store.id;
      const selected = this._selected$.peek();
      if (selected.length > 0) {
        host.std.getOptional(GfxControllerIdentifier)?.selection.set({
          elements: [...selected],
          editing: false,
        });
      }
    }

    if (this._subscribers > 0) {
      this._attachHost();
    }

    if (
      host &&
      this._pendingPresentationStart &&
      this._pendingPresentationStart.docId === host.store.id
    ) {
      const pending = this._pendingPresentationStart;
      if (
        this._tryActivatePresentation(host, pending.mode, pending.startFrameId)
      ) {
        this._pendingPresentationStart = null;
      }
    }

    this._bump();
  }

  getSnapshot = (): FrameNavigatorState => this._snapshot.value;

  subscribe = (listener: () => void): (() => void) => {
    if (this._subscribers++ === 0) {
      this._attachHost();
    }
    const stop = this._snapshot.subscribe(listener);
    return () => {
      stop();
      if (--this._subscribers === 0) {
        this._pendingPresentationStart = null;
        this._detachHost();
      }
    };
  };

  private _bump(): void {
    this._revision$.value = this._revision$.peek() + 1;
  }

  private _getSortedFrames(): FrameBlockModel[] {
    if (!this._host) return [];
    const blocks = this._host.store
      .getBlocksByFlavour("myoxus:frame")
      .map((entry) => entry.model as FrameBlockModel);
    return blocks.sort(EdgelessFrameManager.framePresentationComparator);
  }

  private _project(): FrameNavigatorState {
    void this._revision$.value;
    const settings = this._settings$.value;
    const selectedSet = new Set(this._selected$.value);
    const frames = this._getSortedFrames();
    const frameManager = this._host?.std.getOptional(
      EdgelessFrameManagerIdentifier,
    );
    const validSelected: string[] = [];

    const surface = this._host ? getSurfaceBlock(this._host.store) : null;
    const deckMeta = surface?.props.presentationDeckMeta;
    const deckDefaultTransition = normalizeSlideTransition(
      deckMeta?.defaultTransition,
    );

    const items: FrameNavigatorItem[] = frames.map((frame, index) => {
      const selected = selectedSet.has(frame.id);
      if (selected) validSelected.push(frame.id);
      const elementCount = frameManager
        ? frameManager.resolveFrameContents(frame).length
        : frame.childIds.length;
      const explicitTransition = normalizeSlideTransition(
        frame.props.transition,
      );
      const effectiveTransition = explicitTransition ?? deckDefaultTransition;
      return {
        id: frame.id,
        index,
        presentationIndex:
          frame.props.presentationIndex ?? frame.props.index ?? "",
        title: frame.props.title.toString(),
        notes: frame.props.notes?.toString() ?? "",
        hidden: frame.props.hidden === true,
        selected,
        xywh: frame.xywh,
        elementCount,
        ...(frame.props.slideLayout
          ? { slideLayout: frame.props.slideLayout }
          : {}),
        ...(effectiveTransition && effectiveTransition.type !== "none"
          ? { transition: effectiveTransition }
          : {}),
      };
    });

    return {
      frames: items,
      selectedIds: validSelected,
      readonly: this._host?.store.readonly ?? true,
      settings,
      ...(deckMeta ? { deckMeta } : {}),
    };
  }

  private _syncTitleObservers(): void {
    this._titleDisposables?.dispose();
    this._titleDisposables = null;
    this._observedTextNodes = new WeakSet<Y.Text>();
    if (!this._host || this._subscribers === 0) return;

    const group = new DisposableGroup();
    const onTextChange = () => this._bump();
    for (const frame of this._getSortedFrames()) {
      const titleText = frame.props.title.yText;
      titleText.observe(onTextChange);
      this._observedTextNodes.add(titleText);
      group.add(() => titleText.unobserve(onTextChange));
      const notesText = frame.props.notes?.yText;
      if (notesText) {
        notesText.observe(onTextChange);
        this._observedTextNodes.add(notesText);
        group.add(() => notesText.unobserve(onTextChange));
      }
    }
    this._titleDisposables = group;
  }

  private _hasUnobservedFrameText(): boolean {
    for (const frame of this._getSortedFrames()) {
      if (!this._observedTextNodes.has(frame.props.title.yText)) {
        return true;
      }
      const notesText = frame.props.notes?.yText;
      if (notesText && !this._observedTextNodes.has(notesText)) {
        return true;
      }
    }
    return false;
  }

  private _attachHost(): void {
    this._detachHost();
    const host = this._host;
    if (!host) return;

    const group = new DisposableGroup();
    const syncFrames = () => {
      if (this._host !== host || this._subscribers === 0) return;
      const frameIds = new Set(this._getSortedFrames().map((f) => f.id));
      const pruned = this._selected$.peek().filter((id) => frameIds.has(id));
      if (pruned.length !== this._selected$.peek().length) {
        this._selected$.value = pruned;
      }
      this._syncTitleObservers();
      this._bump();
    };

    let updateRaf: number | null = null;
    const cancelUpdateRaf = () => {
      if (updateRaf !== null) {
        cancelAnimationFrame(updateRaf);
        updateRaf = null;
      }
    };
    const scheduleUpdateBump = () => {
      if (updateRaf !== null) return;
      updateRaf = requestAnimationFrame(() => {
        updateRaf = null;
        if (this._host !== host || this._subscribers === 0) return;
        this._bump();
      });
    };
    group.add(cancelUpdateRaf);

    group.add(
      host.store.slots.blockUpdated.subscribe(({ type, flavour }) => {
        if (flavour !== "myoxus:frame") {
          if (flavour === "myoxus:surface" && type === "update") {
            scheduleUpdateBump();
            return;
          }
          // Keep per-slide `elementCount` live when canvas blocks are added or
          // removed spatially without mutating `frame.props`.
          if (
            (type === "add" || type === "delete") &&
            this._getSortedFrames().length > 0
          ) {
            scheduleUpdateBump();
          }
          return;
        }
        if (type === "update") {
          // Attach observers when a frame receives its initial `notes` Y.Text
          // (locally or from a remote collaborator) without churning during drags.
          if (this._hasUnobservedFrameText()) {
            this._syncTitleObservers();
          }
          // Canvas drag emits `update` on every pointermove; coalesce revision
          // bumps to once per frame without rebuilding Y.Text title observers.
          scheduleUpdateBump();
          return;
        }
        cancelUpdateRaf();
        syncFrames();
        // Store emits `delete` before removing the entry from its flavour index;
        // re-sync on the microtask once the deletion has settled.
        if (type === "delete") {
          queueMicrotask(syncFrames);
        }
      }),
    );

    const surface = getSurfaceBlock(host.store);
    if (surface) {
      const onSurfaceChange = () => {
        if (this._getSortedFrames().length > 0) {
          scheduleUpdateBump();
        }
      };
      group.add(surface.elementAdded.subscribe(onSurfaceChange));
      group.add(surface.elementRemoved.subscribe(onSurfaceChange));
      group.add(surface.elementUpdated.subscribe(onSurfaceChange));
    }

    const legacySlots = host.std.getOptional(EdgelessLegacySlotIdentifier);
    if (legacySlots) {
      const sub = legacySlots.navigatorSettingUpdated.subscribe(
        ({ blackBackground, fillScreen, hideToolbar }) => {
          const prev = this._settings$.peek();
          this._settings$.value = {
            darkBackground: blackBackground ?? prev.darkBackground,
            fillScreen: fillScreen ?? prev.fillScreen,
            hideToolbar: hideToolbar ?? prev.hideToolbar,
          };
        },
      );
      group.add(() => sub.unsubscribe());
    }

    this._hostDisposables = group;
    this._syncTitleObservers();
  }

  private _detachHost(): void {
    this._titleDisposables?.dispose();
    this._titleDisposables = null;
    this._hostDisposables?.dispose();
    this._hostDisposables = null;
  }

  /** Selects or toggles a frame card and mirrors selection onto the canvas. */
  select = (frameId: string, multiselect: boolean): void => {
    const current = this._selected$.peek();
    const alreadySelected = current.includes(frameId);
    let next: string[];

    if (alreadySelected) {
      next = current.filter((id) => id !== frameId);
    } else if (multiselect) {
      next = [...current, frameId];
    } else {
      next = [frameId];
    }

    this._selected$.value = next;
    this._host?.std.getOptional(GfxControllerIdentifier)?.selection.set({
      elements: next,
      editing: false,
    });
  };

  /** Clears card selection and canvas selection. */
  clearSelection = (): void => {
    if (this._selected$.peek().length === 0) return;
    this._selected$.value = [];
    this._host?.std.getOptional(GfxControllerIdentifier)?.selection.set({
      elements: [],
      editing: false,
    });
  };

  /** Centers the Edgeless viewport on the frame, switching from Page mode if needed. */
  fitFrame = (frameId: string): void => {
    const host = this._host;
    if (!host) return;
    const frame = this._getSortedFrames().find((f) => f.id === frameId);
    if (!frame) return;

    const padding = normalizePadding(this._fitPadding);
    const docMode = host.std.get(DocModeProvider);
    if (docMode.getEditorMode() !== "edgeless") {
      host.std.get(EditPropsStore).setStorage("viewport", {
        xywh: frame.xywh,
        referenceId: frame.id,
        padding,
      });
      docMode.setEditorMode("edgeless");
      return;
    }

    host.std
      .get(GfxControllerIdentifier)
      .viewport.setViewportByBound(
        Bound.deserialize(frame.xywh),
        padding,
        true,
      );
  };

  /** Renames a frame's Y.Text title in place when the document is editable. */
  renameFrame = (frameId: string, nextTitle: string): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const frame = this._getSortedFrames().find((f) => f.id === frameId);
    if (!frame) return;

    const currentTitle = frame.props.title.toString();
    if (currentTitle === nextTitle) return;

    host.store.captureSync();
    frame.props.title.replace(0, currentTitle.length, nextTitle);
    host.store.captureSync();
    this._bump();
  };

  /** Updates a frame's collaborative Y.Text speaker notes in place. */
  updateNotes = (frameId: string, nextNotes: string): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const frame = this._getSortedFrames().find((f) => f.id === frameId);
    if (!frame) return;

    const currentNotes = frame.props.notes?.toString() ?? "";
    if (currentNotes === nextNotes) return;

    host.store.captureSync();
    if (frame.props.notes) {
      frame.props.notes.replace(0, currentNotes.length, nextNotes);
    } else {
      host.store.updateBlock(frame, { notes: new Text(nextNotes) });
      this._syncTitleObservers();
    }
    host.store.captureSync();
    this._bump();
  };

  /** Toggles whether a slide is hidden during presentation stepping and re-syncs visible slide numbers. */
  toggleHidden = (frameId: string): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const frame = this._getSortedFrames().find((f) => f.id === frameId);
    if (!frame) return;

    const nextHidden = frame.props.hidden !== true;
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    host.store.captureSync();
    host.store.transact(() => {
      host.store.updateBlock(frame, { hidden: nextHidden });
    });
    EdgelessFrameManager.syncSlideNumberElements(host.store, undefined, {
      resolveFrameElements: frameManager
        ? (f) => frameManager.resolveFrameContents(f, { recursive: false })
        : undefined,
    });
    host.store.captureSync();
    this._bump();
  };

  /** Sets or clears a slide's transition in a single undoable transaction. */
  setTransition = (
    frameId: string,
    transition: SlideTransition | undefined,
  ): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const frame = this._getSortedFrames().find((f) => f.id === frameId);
    if (!frame) return;

    const normalized: SlideTransition =
      transition && transition.type !== "none"
        ? (normalizeSlideTransition(transition) ?? {
            type: "none",
            durationMs: 0,
          })
        : { type: "none", durationMs: 0 };
    host.store.captureSync();
    host.store.transact(() => {
      host.store.updateBlock(frame, { transition: normalized });
    });
    host.store.captureSync();
    this._bump();
  };

  /** Applies a transition to every slide in a single atomic undoable transaction. */
  applyTransitionToAll = (transition: SlideTransition | undefined): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;
    const frames = this._getSortedFrames();
    if (frames.length === 0) return;

    const normalized: SlideTransition =
      transition && transition.type !== "none"
        ? (normalizeSlideTransition(transition) ?? {
            type: "none",
            durationMs: 0,
          })
        : { type: "none", durationMs: 0 };
    host.store.captureSync();
    host.store.transact(() => {
      for (const frame of frames) {
        host.store.updateBlock(frame, { transition: normalized });
      }
    });
    host.store.captureSync();
    this._bump();
  };

  /**
   * Reorders the selected frames to `insertIndex` within the sorted frame list
   * by normalizing any missing or colliding `presentationIndex` keys first and
   * writing strictly monotonic fractional keys against the remaining neighbors
   * in a single Yjs transaction.
   */
  reorderFrames = (
    selectedIds: readonly string[],
    insertIndex: number,
  ): void => {
    const host = this._host;
    if (!host || host.store.readonly) return;

    const allFrames = this._getSortedFrames();
    if (
      allFrames.length <= 1 ||
      insertIndex < 0 ||
      insertIndex > allFrames.length
    ) {
      return;
    }

    const selectedSet = new Set(selectedIds);
    const moving = allFrames.filter((frame) => selectedSet.has(frame.id));
    if (moving.length === 0) return;

    const remaining = allFrames.filter((frame) => !selectedSet.has(frame.id));
    let targetRemainingIndex = 0;
    for (let index = 0; index < insertIndex; index++) {
      if (!selectedSet.has(allFrames[index].id)) {
        targetRemainingIndex++;
      }
    }

    const nextOrder = [
      ...remaining.slice(0, targetRemainingIndex),
      ...moving,
      ...remaining.slice(targetRemainingIndex),
    ];
    const orderChanged = nextOrder.some(
      (frame, index) => frame.id !== allFrames[index]?.id,
    );
    const hasNonMonotonicKeys = allFrames.some((frame, index) => {
      const key = frame.props.presentationIndex;
      if (!key) return true;
      const prev =
        index > 0 ? allFrames[index - 1]?.props.presentationIndex : null;
      return Boolean(prev && key <= prev);
    });
    if (!orderChanged && !hasNonMonotonicKeys) return;

    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    host.store.captureSync();
    host.store.transact(() => {
      // Match `EdgelessFrameManager.refreshLegacyFrameOrder()` so mixed
      // indexed + legacy frames acquire strictly monotonic keys in place
      // before neighbor lookup for fractional key insertion.
      let prevKey: string | null = null;
      const normalizedKeys = new Map<string, string>();
      for (let index = 0; index < allFrames.length; index++) {
        const frame = allFrames[index];
        const currentKey = frame.props.presentationIndex;
        if (currentKey && (prevKey === null || currentKey > prevKey)) {
          prevKey = currentKey;
          normalizedKeys.set(frame.id, currentKey);
          continue;
        }
        let nextKey: string | null = null;
        for (
          let lookahead = index + 1;
          lookahead < allFrames.length;
          lookahead++
        ) {
          const candidate = allFrames[lookahead]?.props.presentationIndex;
          if (candidate && (prevKey === null || candidate > prevKey)) {
            nextKey = candidate;
            break;
          }
        }
        const assigned = generateKeyBetweenV2(prevKey, nextKey);
        host.store.updateBlock(frame, { presentationIndex: assigned });
        prevKey = assigned;
        normalizedKeys.set(frame.id, assigned);
      }

      if (!orderChanged) return;

      let before =
        targetRemainingIndex > 0
          ? (normalizedKeys.get(remaining[targetRemainingIndex - 1].id) ?? null)
          : null;
      const after =
        targetRemainingIndex < remaining.length
          ? (normalizedKeys.get(remaining[targetRemainingIndex].id) ?? null)
          : null;

      for (const frame of moving) {
        const nextKey = generateKeyBetweenV2(before, after);
        host.store.updateBlock(frame, { presentationIndex: nextKey });
        before = nextKey;
      }
    });
    EdgelessFrameManager.syncSlideNumberElements(host.store, undefined, {
      resolveFrameElements: frameManager
        ? (f) => frameManager.resolveFrameContents(f, { recursive: false })
        : undefined,
    });

    host.store.captureSync();
    this._bump();
  };

  /** Synchronizes all visible `deckRole === "slide-number"` elements across frames. */
  syncSlideNumberElements = (): number => {
    const host = this._host;
    if (!host || host.store.readonly) return 0;
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    const updated = EdgelessFrameManager.syncSlideNumberElements(
      host.store,
      this._getSortedFrames(),
      {
        resolveFrameElements: frameManager
          ? (f) => frameManager.resolveFrameContents(f, { recursive: false })
          : undefined,
      },
    );
    if (updated > 0) {
      this._bump();
    }
    return updated;
  };

  /** Persists a presentation setting and broadcasts it through legacy canvas slots. */
  setSetting = <K extends keyof FrameNavigatorSettings>(
    key: K,
    value: FrameNavigatorSettings[K],
  ): void => {
    const host = this._host;
    this._settings$.value = {
      ...this._settings$.peek(),
      [key]: value,
    };
    if (!host) return;

    const editProps = host.std.get(EditPropsStore);
    const slots = host.std.getOptional(EdgelessLegacySlotIdentifier);
    if (key === "fillScreen") {
      editProps.setStorage("presentFillScreen", value);
      slots?.navigatorSettingUpdated.next({ fillScreen: value });
    } else if (key === "darkBackground") {
      editProps.setStorage("presentBlackBackground", value);
      slots?.navigatorSettingUpdated.next({ blackBackground: value });
    } else {
      editProps.setStorage("presentHideToolbar", value);
      slots?.navigatorSettingUpdated.next({ hideToolbar: value });
    }
  };

  /**
   * Creates a standard 16:9 slide frame placed cleanly to the right of all
   * existing slides (matching existing deck dimensions & theme background so
   * slides never overlap), selects and focuses it, and refreshes state.
   * No-op in read-only mode.
   */
  createSlideFrame = (): FrameBlockModel | null => {
    const host = this._host;
    if (!host || host.store.readonly) return null;

    const existing = this._getSortedFrames();
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    if (existing.length === 0 && frameManager) {
      const created =
        frameManager.createFrameOnViewportCenter(DEFAULT_SLIDE_SIZE);
      if (!created) return null;
      this.select(created.id, false);
      this.fitFrame(created.id);
      this._bump();
      return created;
    }

    const surface = getSurfaceBlock(host.store);
    if (!surface) return null;

    const deckMeta = surface.props.presentationDeckMeta;
    const lastFrame =
      existing.length > 0 ? existing[existing.length - 1] : null;
    const lastBound = lastFrame ? Bound.deserialize(lastFrame.xywh) : null;

    const width =
      deckMeta?.slideSize?.width ??
      (lastBound && lastBound.w > 0 ? lastBound.w : DEFAULT_SLIDE_SIZE[0]);
    const height =
      deckMeta?.slideSize?.height ??
      (lastBound && lastBound.h > 0 ? lastBound.h : DEFAULT_SLIDE_SIZE[1]);

    let targetX = 0;
    let targetY = 0;
    if (existing.length > 0 && lastBound) {
      let maxRight = lastBound.x + lastBound.w;
      for (const frame of existing) {
        const b = Bound.deserialize(frame.xywh);
        if (b.x + b.w > maxRight) {
          maxRight = b.x + b.w;
        }
      }
      targetX = maxRight + SLIDE_HORIZONTAL_GAP;
      targetY = lastBound.y;
    }

    const useSlideTitle =
      Boolean(deckMeta) ||
      existing.some((frame) =>
        /^slide\b/i.test(frame.props.title.toString().trim()),
      );
    const title = useSlideTitle
      ? `Slide ${existing.length + 1}`
      : `Frame ${existing.length + 1}`;
    const background =
      deckMeta?.theme?.backgroundColor ??
      lastFrame?.props.background ??
      "#ffffff";

    let frameId = "";
    host.store.captureSync();
    host.store.transact(() => {
      const lastPresentationIndex = this._ensureMonotonicPresentationIndices(
        host,
        existing,
      );
      const presentationIndex = generateKeyBetweenV2(
        lastPresentationIndex,
        null,
      );
      frameId = host.store.addBlock(
        "myoxus:frame",
        {
          title: new Text(title),
          background,
          xywh: new Bound(targetX, targetY, width, height).serialize(),
          presentationIndex,
        },
        surface.id,
      );
    });
    EdgelessFrameManager.syncSlideNumberElements(host.store);
    host.store.captureSync();
    const created =
      (host.store.getBlock(frameId)?.model as FrameBlockModel | undefined) ??
      null;
    if (!created) return null;
    this.select(created.id, false);
    this.fitFrame(created.id);
    this._bump();
    return created;
  };

  private _ensureMonotonicPresentationIndices(
    host: EditorHost,
    orderedFrames: readonly FrameBlockModel[],
  ): string | null {
    let prevKey: string | null = null;
    for (let index = 0; index < orderedFrames.length; index++) {
      const frame = orderedFrames[index];
      const currentKey = frame.props.presentationIndex;
      if (currentKey && (prevKey === null || currentKey > prevKey)) {
        prevKey = currentKey;
        continue;
      }
      let nextKey: string | null = null;
      for (
        let lookahead = index + 1;
        lookahead < orderedFrames.length;
        lookahead++
      ) {
        const candidate = orderedFrames[lookahead]?.props.presentationIndex;
        if (candidate && (prevKey === null || candidate > prevKey)) {
          nextKey = candidate;
          break;
        }
      }
      const assigned = generateKeyBetweenV2(prevKey, nextKey);
      host.store.updateBlock(frame, { presentationIndex: assigned });
      prevKey = assigned;
    }
    return prevKey;
  }

  private static readonly SUPPORTED_SURFACE_ELEMENT_TYPES = new Set([
    "brush",
    "connector",
    "group",
    "highlighter",
    "shape",
    "text",
  ]);

  private _normalizeTemplateBlockProps(
    flavour: string,
    props: Record<string, unknown>,
  ): void {
    if (flavour === "myoxus:mermaid" || flavour === "affine:mermaid") {
      if (typeof props.source === "string") {
        props.source = new Text(props.source);
      }
      if (typeof props.title === "string") {
        props.title = new Text(props.title);
      }
      props.childElementIds = {};
    } else if (flavour === "myoxus:bpmn" || flavour === "affine:bpmn") {
      if (typeof props.title === "string") {
        props.title = new Text(props.title);
      }
    } else if (flavour === "myoxus:callout" || flavour === "affine:callout") {
      if (typeof props.title === "string") {
        props.title = new Text(props.title);
      }
    } else if (flavour === "myoxus:frame" || flavour === "affine:frame") {
      if (typeof props.title === "string") {
        props.title = new Text(props.title);
      }
      if (typeof props.notes === "string") {
        props.notes = new Text(props.notes);
      }
      props.childElementIds = {};
    }
  }

  private _materializeRichChild(
    host: EditorHost,
    child: PresentationLayoutRichChildSnapshot,
    parentId: string,
  ): void {
    const childProps: Record<string, unknown> =
      child.flavour === "myoxus:table"
        ? unflattenTableProps(child.props, child.tableCellDeltas)
        : { ...child.props };
    if (child.flavour !== "myoxus:table") {
      if (child.delta && child.delta.length > 0) {
        childProps.text = new Text(child.delta as never);
      } else if (child.text !== undefined) {
        childProps.text = new Text(child.text);
      }
      this._normalizeTemplateBlockProps(child.flavour, childProps);
    }
    const childId = host.store.addBlock(
      child.flavour as never,
      childProps as never,
      parentId,
    );
    if (child.children && child.children.length > 0) {
      for (const nested of child.children) {
        this._materializeRichChild(host, nested, childId);
      }
    }
  }

  private _materializeLayoutElement(
    host: EditorHost,
    surface: NonNullable<ReturnType<typeof getSurfaceBlock>>,
    element: PresentationLayoutElementSnapshot,
    originX: number,
    originY: number,
    scaleX = 1,
    scaleY = 1,
    indexHint?: string,
    oldToNewIdMap?: ReadonlyMap<string, string>,
  ): string | null {
    const [rx, ry, rw, rh] = element.relativeRect;
    const xywh = new Bound(
      originX + rx * scaleX,
      originY + ry * scaleY,
      rw * scaleX,
      rh * scaleY,
    ).serialize();

    if (element.kind === "surface-element") {
      if (
        !FrameNavigatorController.SUPPORTED_SURFACE_ELEMENT_TYPES.has(
          element.type,
        )
      ) {
        return null;
      }
      if (element.type === "group") {
        const remappedChildren: Record<string, boolean> = {};
        for (const oldChildId of element.groupChildIds ?? []) {
          const newChildId = oldToNewIdMap?.get(oldChildId);
          if (newChildId) {
            remappedChildren[newChildId] = true;
          }
        }
        if (Object.keys(remappedChildren).length === 0) return null;
        const groupProps: Record<string, unknown> = {
          ...element.props,
          type: "group",
          children: new Y.Map(Object.entries(remappedChildren)),
          ...(indexHint ? { index: indexHint } : {}),
          ...(element.deckRole ? { deckRole: element.deckRole } : {}),
          ...(element.morphKey ? { morphKey: element.morphKey } : {}),
        };
        delete groupProps.xywh;
        if (typeof groupProps.title === "string") {
          groupProps.title = new Y.Text(groupProps.title);
        }
        return surface.addElement(groupProps as never);
      }

      const props: Record<string, unknown> = {
        ...element.props,
        type: element.type,
        xywh,
        ...(indexHint ? { index: indexHint } : {}),
        ...(element.deckRole ? { deckRole: element.deckRole } : {}),
        ...(element.morphKey ? { morphKey: element.morphKey } : {}),
      };
      if (element.type === "connector" && element.connectorEndpoints) {
        const ep = element.connectorEndpoints;
        const mapEndpoint = (
          oldId: string | undefined,
          pos: readonly [number, number] | undefined,
        ) => {
          if (oldId) {
            const remapped = oldToNewIdMap?.get(oldId);
            if (!remapped) {
              // Do not fall back to `pos` for an unmapped bound endpoint: bound
              // positions are normalized `[0..1, 0..1]` ratios, not slide coords.
              return undefined;
            }
            return {
              id: remapped,
              ...(pos ? { position: [pos[0], pos[1]] } : {}),
            };
          }
          if (pos) {
            return {
              position: [originX + pos[0] * scaleX, originY + pos[1] * scaleY],
            };
          }
          return undefined;
        };
        const source = mapEndpoint(ep.sourceId, ep.sourcePosition);
        const target = mapEndpoint(ep.targetId, ep.targetPosition);
        if (!source || !target) return null;
        props.source = source;
        props.target = target;
      }
      if (element.delta && element.delta.length > 0) {
        const yText = new Y.Text();
        yText.applyDelta(element.delta as never);
        props.text = yText;
      } else if (element.text !== undefined) {
        props.text = new Y.Text(element.text);
      }
      return surface.addElement(props as never);
    }

    const schema = (
      host.store as {
        schema?: {
          safeValidate?: (flavour: string, parent?: string) => boolean;
        };
      }
    ).schema;
    let parentId: string | null = surface.id;
    if (typeof schema?.safeValidate === "function") {
      if (schema.safeValidate(element.type, surface.flavour)) {
        parentId = surface.id;
      } else if (
        host.store.root &&
        schema.safeValidate(element.type, host.store.root.flavour)
      ) {
        parentId = host.store.root.id;
      } else {
        parentId = null;
      }
    }
    if (!parentId) return null;

    const blockProps: Record<string, unknown> = {
      ...element.props,
      xywh,
      ...(indexHint ? { index: indexHint } : {}),
      ...(element.deckRole ? { deckRole: element.deckRole } : {}),
      ...(element.morphKey ? { morphKey: element.morphKey } : {}),
    };
    this._normalizeTemplateBlockProps(element.type, blockProps);
    const blockId = host.store.addBlock(
      element.type as never,
      blockProps as never,
      parentId,
    );
    if (element.richChildren && element.richChildren.length > 0) {
      for (const child of element.richChildren) {
        this._materializeRichChild(host, child, blockId);
      }
    }
    return blockId;
  }

  private _materializeLayoutElementList(
    host: EditorHost,
    surface: NonNullable<ReturnType<typeof getSurfaceBlock>>,
    elements: readonly PresentationLayoutElementSnapshot[],
    originX: number,
    originY: number,
    scaleX: number,
    scaleY: number,
    allocateIndex: (element: PresentationLayoutElementSnapshot) => string,
  ): string[] {
    const oldToNew = new Map<string, string>();
    const createdIds: string[] = [];
    const indexByElementId = new Map<string, string>();
    for (const el of elements) {
      indexByElementId.set(el.id, allocateIndex(el));
    }

    const deferredConnectors: PresentationLayoutElementSnapshot[] = [];
    const deferredGroups: PresentationLayoutElementSnapshot[] = [];
    for (const el of elements) {
      if (el.kind === "surface-element" && el.type === "group") {
        deferredGroups.push(el);
        continue;
      }
      if (el.kind === "surface-element" && el.type === "connector") {
        deferredConnectors.push(el);
        continue;
      }
      const createdId = this._materializeLayoutElement(
        host,
        surface,
        el,
        originX,
        originY,
        scaleX,
        scaleY,
        indexByElementId.get(el.id),
        oldToNew,
      );
      if (createdId) {
        oldToNew.set(el.id, createdId);
        createdIds.push(createdId);
      }
    }

    // Unified bottom-up DFS across groups and connectors so both connectors
    // inside groups AND connectors attached to groups resolve their targets.
    const dependentById = new Map<string, PresentationLayoutElementSnapshot>();
    for (const conn of deferredConnectors) dependentById.set(conn.id, conn);
    for (const grp of deferredGroups) dependentById.set(grp.id, grp);

    const orderedDependents: PresentationLayoutElementSnapshot[] = [];
    const visitedDeps = new Set<string>();
    const visitingDeps = new Set<string>();
    const visitDependent = (el: PresentationLayoutElementSnapshot) => {
      if (visitedDeps.has(el.id) || visitingDeps.has(el.id)) return;
      visitingDeps.add(el.id);
      if (el.type === "group") {
        for (const oldChildId of el.groupChildIds ?? []) {
          const dep = dependentById.get(oldChildId);
          if (dep) visitDependent(dep);
        }
      } else if (el.type === "connector" && el.connectorEndpoints) {
        const { sourceId, targetId } = el.connectorEndpoints;
        if (sourceId) {
          const dep = dependentById.get(sourceId);
          if (dep) visitDependent(dep);
        }
        if (targetId) {
          const dep = dependentById.get(targetId);
          if (dep) visitDependent(dep);
        }
      }
      visitingDeps.delete(el.id);
      visitedDeps.add(el.id);
      orderedDependents.push(el);
    };
    for (const conn of deferredConnectors) visitDependent(conn);
    for (const grp of deferredGroups) visitDependent(grp);

    const groupedNewChildIds = new Set<string>();
    for (const dep of orderedDependents) {
      const createdId = this._materializeLayoutElement(
        host,
        surface,
        dep,
        originX,
        originY,
        scaleX,
        scaleY,
        indexByElementId.get(dep.id),
        oldToNew,
      );
      if (createdId) {
        oldToNew.set(dep.id, createdId);
        createdIds.push(createdId);
        if (dep.type === "group") {
          for (const oldChildId of dep.groupChildIds ?? []) {
            const newChildId = oldToNew.get(oldChildId);
            if (newChildId) {
              groupedNewChildIds.add(newChildId);
            }
          }
        }
      }
    }

    return createdIds.filter((id) => !groupedNewChildIds.has(id));
  }

  /**
   * Inserts a new slide cloned from an external layout snapshot with sequential
   * `presentationIndex`, complete `childElementIds`, `slideLayout`, live slide
   * number sync, and viewport focus. No-op in read-only mode.
   */
  createSlideFromLayout = (
    layoutSnapshot: PresentationLayoutSnapshot,
    layoutId?: string,
  ): FrameBlockModel | null => {
    const host = this._host;
    if (!host || host.store.readonly) return null;
    const surface = getSurfaceBlock(host.store);
    if (!surface) return null;

    const existing = this._getSortedFrames();
    let maxRight = 0;
    let baseY = 0;
    for (let i = 0; i < existing.length; i++) {
      const frame = existing[i];
      if (frame.xywh) {
        const [fx, fy, fw] = deserializeXYWH(frame.xywh);
        if (i === 0) baseY = fy;
        maxRight = Math.max(maxRight, fx + fw);
      }
    }

    const width =
      layoutSnapshot.width > 0 ? layoutSnapshot.width : DEFAULT_SLIDE_SIZE[0];
    const height =
      layoutSnapshot.height > 0 ? layoutSnapshot.height : DEFAULT_SLIDE_SIZE[1];
    let targetX = 0;
    let targetY = 0;
    if (existing.length > 0) {
      targetX = maxRight + SLIDE_HORIZONTAL_GAP;
      targetY = baseY;
    } else {
      const gfx = host.std.getOptional(GfxControllerIdentifier);
      if (gfx?.viewport?.center) {
        targetX = gfx.viewport.center.x - width / 2;
        targetY = gfx.viewport.center.y - height / 2;
      }
    }

    const resolvedLayoutId = layoutId ?? layoutSnapshot.id;
    const defaultTransition =
      surface.props.presentationDeckMeta?.defaultTransition;
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    let createdFrameId = "";

    host.store.captureSync();
    host.store.transact(() => {
      const lastPresentationIndex = this._ensureMonotonicPresentationIndices(
        host,
        existing,
      );
      const presentationIndex = generateKeyBetweenV2(
        lastPresentationIndex,
        null,
      );
      let lastIndex: string | null = null;
      const createdIds = this._materializeLayoutElementList(
        host,
        surface,
        layoutSnapshot.elements,
        targetX,
        targetY,
        1,
        1,
        () => {
          const next = generateKeyBetweenV2(lastIndex, null);
          lastIndex = next;
          return next;
        },
      );
      const childIds: Record<string, boolean> = {};
      for (const createdId of createdIds) {
        childIds[createdId] = true;
      }
      const frameProps: Record<string, unknown> = {
        title: new Text(layoutSnapshot.title || `Slide ${existing.length + 1}`),
        xywh: new Bound(targetX, targetY, width, height).serialize(),
        presentationIndex,
        slideLayout: resolvedLayoutId,
        childElementIds: childIds,
        ...(layoutSnapshot.background
          ? { background: layoutSnapshot.background }
          : {}),
        ...(defaultTransition ? { transition: defaultTransition } : {}),
      };
      createdFrameId = host.store.addBlock(
        "myoxus:frame",
        frameProps as never,
        surface.id,
      );
    });
    EdgelessFrameManager.syncSlideNumberElements(host.store, undefined, {
      resolveFrameElements: frameManager
        ? (f) => frameManager.resolveFrameContents(f, { recursive: false })
        : undefined,
    });
    host.store.captureSync();

    const created =
      (host.store.getBlock(createdFrameId)?.model as
        FrameBlockModel | undefined) ?? null;
    if (!created) return null;
    this.select(created.id, false);
    this.fitFrame(created.id);
    this._bump();
    return created;
  };

  /**
   * Atomically switches the presentation template design in a single undoable
   * transaction: updates `presentationDeckMeta`, swaps master backdrop/chrome
   * and slide-number elements plus slide backgrounds per frame's `slideLayout`,
   * adapts low-contrast retained user text across light/dark background flips,
   * and re-syncs live slide numbers.
   */
  applyPresentationTemplate = (
    templatePayload: PresentationTemplateApplyPayload,
  ): boolean => {
    const host = this._host;
    if (!host || host.store.readonly) return false;
    const surface = getSurfaceBlock(host.store);
    if (!surface || templatePayload.layouts.length === 0) return false;

    const frames = this._getSortedFrames();
    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    const layoutById = new Map(
      templatePayload.layouts.map((layout) => [
        layout.id.toLowerCase(),
        layout,
      ]),
    );
    const findLayoutByRole = (role: string) =>
      templatePayload.layouts.find(
        (layout) => layout.role.toLowerCase() === role,
      );
    const fallbackTitle =
      findLayoutByRole("title") ?? templatePayload.layouts[0];
    const fallbackContent =
      findLayoutByRole("content") ??
      templatePayload.layouts[1] ??
      templatePayload.layouts[0];

    const resolveColor = createThemeColorResolver(host);
    host.store.captureSync();
    withoutEdgelessTextInlineReset(host.store, () =>
      host.store.transact(() => {
        host.store.updateBlock(surface, {
          presentationDeckMeta: templatePayload.deckMeta,
        });

        for (let frameIdx = 0; frameIdx < frames.length; frameIdx++) {
          const frame = frames[frameIdx];
          const existingLayoutId = frame.props.slideLayout?.toLowerCase();
          const matchedLayout =
            (existingLayoutId ? layoutById.get(existingLayoutId) : undefined) ??
            (frameIdx === 0 ? fallbackTitle : fallbackContent);
          if (!matchedLayout) continue;

          const [fx, fy, fw, fh] = deserializeXYWH(frame.xywh);
          const scaleX = matchedLayout.width > 0 ? fw / matchedLayout.width : 1;
          const scaleY =
            matchedLayout.height > 0 ? fh / matchedLayout.height : 1;

          // Collect all elements owned by this frame (explicit + spatial + nested groups)
          // without crossing into nested `myoxus:frame` subtrees.
          const allFrameMemberIds = new Set<string>();
          const directChildIdSet = new Set<string>(frame.childIds);
          const preservedNestedFrameIds = new Set<string>();
          const addOwnedMember = (id: string) => {
            const candidateBlock = host.store.getBlock(id)?.model;
            if (candidateBlock?.flavour === "myoxus:frame") {
              if (directChildIdSet.has(id)) {
                preservedNestedFrameIds.add(id);
              }
              return;
            }
            allFrameMemberIds.add(id);
          };
          for (const childId of frame.childIds) {
            addOwnedMember(childId);
          }
          if (frameManager) {
            for (const el of frameManager.resolveFrameContents(frame, {
              recursive: false,
            })) {
              addOwnedMember(el.id);
            }
          }
          const readDirectGroupChildIds = (id: string): string[] => {
            const el = surface.getElementById(id) as
              | {
                  type?: string;
                  childIds?: readonly string[];
                  children?: Y.Map<boolean> | Record<string, boolean>;
                }
              | undefined;
            if (el?.type !== "group") return [];
            return Array.isArray(el.childIds) && el.childIds.length > 0
              ? [...el.childIds]
              : el.children instanceof Y.Map
                ? Array.from(el.children.entries())
                    .filter(([, flag]) => Boolean(flag))
                    .map(([childId]) => childId)
                : el.children && typeof el.children === "object"
                  ? Object.entries(el.children)
                      .filter(([, flag]) => Boolean(flag))
                      .map(([childId]) => childId)
                  : [];
          };
          const collectGroupMembers = (id: string) => {
            for (const nestedId of readDirectGroupChildIds(id)) {
              const nestedBlock = host.store.getBlock(nestedId)?.model;
              if (nestedBlock?.flavour === "myoxus:frame") continue;
              if (!allFrameMemberIds.has(nestedId)) {
                allFrameMemberIds.add(nestedId);
                collectGroupMembers(nestedId);
              }
            }
          };
          for (const memberId of Array.from(allFrameMemberIds)) {
            collectGroupMembers(memberId);
          }

          const isProtectedBlock = (
            block: { props?: { textProtection?: unknown } } | undefined,
          ): boolean => {
            if (!block) return false;
            return typeof (
              host.store as { hasFixedText?: (model: unknown) => boolean }
            ).hasFixedText === "function"
              ? (
                  host.store as {
                    hasFixedText: (model: unknown) => boolean;
                  }
                ).hasFixedText(block)
              : block.props?.textProtection === "fixed";
          };
          const collectGroupSubtreeIds = (
            groupId: string,
            out: Set<string>,
          ) => {
            for (const nestedId of readDirectGroupChildIds(groupId)) {
              if (out.has(nestedId)) continue;
              out.add(nestedId);
              collectGroupSubtreeIds(nestedId, out);
            }
          };

          const deletedMasterIds = new Set<string>();
          const retainedAllIds = new Set<string>();
          const retainedChildIds: Record<string, boolean> = {};
          for (const nestedFrameId of preservedNestedFrameIds) {
            retainedChildIds[nestedFrameId] = true;
          }

          for (const memberId of allFrameMemberIds) {
            if (deletedMasterIds.has(memberId)) continue;
            const childBlock = host.store.getBlock(memberId)?.model as
              | { props?: { deckRole?: unknown; textProtection?: unknown } }
              | undefined;
            if (childBlock) {
              if (
                isMasterDeckRole(childBlock.props?.deckRole) &&
                !isProtectedBlock(childBlock)
              ) {
                host.store.deleteBlock(childBlock as never);
                deletedMasterIds.add(memberId);
              } else {
                retainedAllIds.add(memberId);
                if (directChildIdSet.has(memberId)) {
                  retainedChildIds[memberId] = true;
                }
              }
              continue;
            }

            const childEl = surface.getElementById(memberId) as
              | {
                  type?: string;
                  deckRole?: unknown;
                  yMap?: { get?: (key: string) => unknown };
                }
              | undefined;
            if (childEl) {
              const role = childEl.deckRole ?? childEl.yMap?.get?.("deckRole");
              if (isMasterDeckRole(role)) {
                if (childEl.type === "group") {
                  const subtreeIds = new Set<string>();
                  collectGroupSubtreeIds(memberId, subtreeIds);
                  const hasProtectedOrNestedFrame = Array.from(subtreeIds).some(
                    (descId) => {
                      const descBlock = host.store.getBlock(descId)?.model as
                        | {
                            flavour?: string;
                            props?: { textProtection?: unknown };
                          }
                        | undefined;
                      return (
                        descBlock?.flavour === "myoxus:frame" ||
                        isProtectedBlock(descBlock)
                      );
                    },
                  );
                  if (hasProtectedOrNestedFrame) {
                    retainedAllIds.add(memberId);
                    if (directChildIdSet.has(memberId)) {
                      retainedChildIds[memberId] = true;
                    }
                    continue;
                  }
                  // `surface.deleteElement` cascades synchronously to all group
                  // descendants inside the open Yjs transaction before observers
                  // prune `_yBlocks`/`elements`, so record every descendant in
                  // `deletedMasterIds` immediately to prevent stale mutations.
                  surface.deleteElement(memberId);
                  deletedMasterIds.add(memberId);
                  for (const descId of subtreeIds) {
                    deletedMasterIds.add(descId);
                    retainedAllIds.delete(descId);
                    delete retainedChildIds[descId];
                  }
                } else {
                  surface.deleteElement(memberId);
                  deletedMasterIds.add(memberId);
                }
              } else {
                retainedAllIds.add(memberId);
                if (directChildIdSet.has(memberId)) {
                  retainedChildIds[memberId] = true;
                }
              }
            }
          }

          // Prune deleted master children from any surviving groups and delete groups
          // that became empty after master chrome removal (fixed-point so nested
          // ancestor groups do not keep dangling references to newly deleted children).
          if (deletedMasterIds.size > 0) {
            let removedEmptyGroup = true;
            while (removedEmptyGroup) {
              removedEmptyGroup = false;
              for (const memberId of Array.from(retainedAllIds)) {
                const groupEl = surface.getElementById(memberId) as
                  | {
                      type?: string;
                      children?: Y.Map<boolean>;
                      removeChild?: (id: string) => void;
                    }
                  | undefined;
                if (
                  groupEl?.type !== "group" ||
                  !(groupEl.children instanceof Y.Map)
                )
                  continue;
                let removedAny = false;
                for (const delId of deletedMasterIds) {
                  if (groupEl.children.has(delId)) {
                    groupEl.children.delete(delId);
                    removedAny = true;
                  }
                }
                if (removedAny && groupEl.children.size === 0) {
                  surface.deleteElement(memberId);
                  retainedAllIds.delete(memberId);
                  delete retainedChildIds[memberId];
                  deletedMasterIds.add(memberId);
                  removedEmptyGroup = true;
                }
              }
            }
          }

          const nextBackground =
            matchedLayout.background ??
            templatePayload.deckMeta.theme?.backgroundColor ??
            DefaultTheme.transparent;
          const effectiveBgColor =
            nextBackground &&
            !isExplicitlyTransparentColor(nextBackground, resolveColor)
              ? nextBackground
              : templatePayload.deckMeta.theme?.backgroundColor;
          const bgRgb = parseColorRgb(effectiveBgColor, resolveColor);

          // Collect opaque master-backdrop / master-chrome rectangles in canvas
          // coordinates (ordered bottom-to-top) so retained user text positioned
          // over a colored accent panel adapts contrast against that local panel,
          // not merely the base slide background.
          const masterUnderlays: Array<{
            x: number;
            y: number;
            w: number;
            h: number;
            rgb: readonly [number, number, number];
            layer: number;
            index: string;
          }> = [];
          for (const el of matchedLayout.elements) {
            if (
              el.deckRole !== "master-backdrop" &&
              el.deckRole !== "master-chrome"
            ) {
              continue;
            }
            if (el.kind !== "surface-element" || el.type !== "shape") continue;
            if (el.props?.filled === false) continue;
            const fillColor = el.props?.fillColor;
            if (
              !fillColor ||
              isExplicitlyTransparentColor(fillColor, resolveColor)
            ) {
              continue;
            }
            const rgb = parseColorRgb(fillColor, resolveColor);
            if (!rgb) continue;
            const [relX, relY, relW, relH] = el.relativeRect;
            const ux = fx + relX * scaleX;
            const uy = fy + relY * scaleY;
            const uw = relW * scaleX;
            const uh = relH * scaleY;
            if (uw <= 0 || uh <= 0) continue;
            masterUnderlays.push({
              x: ux,
              y: uy,
              w: uw,
              h: uh,
              rgb,
              layer: el.deckRole === "master-backdrop" ? 0 : 1,
              index: el.index ?? "",
            });
          }
          masterUnderlays.sort((a, b) =>
            a.layer !== b.layer
              ? a.layer - b.layer
              : a.index < b.index
                ? -1
                : a.index > b.index
                  ? 1
                  : 0,
          );

          const resolveLocalBgRgb = (
            xywhRaw: unknown,
          ): readonly [number, number, number] | null => {
            if (typeof xywhRaw === "string" && masterUnderlays.length > 0) {
              const [ex, ey, ew, eh] = deserializeXYWH(xywhRaw);
              if (ew > 0 && eh > 0) {
                const elArea = ew * eh;
                const cx = ex + ew / 2;
                const cy = ey + eh / 2;
                for (let i = masterUnderlays.length - 1; i >= 0; i--) {
                  const surfaceRect = masterUnderlays[i];
                  const ox = Math.max(
                    0,
                    Math.min(ex + ew, surfaceRect.x + surfaceRect.w) -
                      Math.max(ex, surfaceRect.x),
                  );
                  const oy = Math.max(
                    0,
                    Math.min(ey + eh, surfaceRect.y + surfaceRect.h) -
                      Math.max(ey, surfaceRect.y),
                  );
                  const overlapRatio = (ox * oy) / elArea;
                  const coversCenter =
                    cx >= surfaceRect.x &&
                    cx <= surfaceRect.x + surfaceRect.w &&
                    cy >= surfaceRect.y &&
                    cy <= surfaceRect.y + surfaceRect.h;
                  if (
                    overlapRatio >= 0.35 ||
                    (coversCenter && overlapRatio >= 0.2)
                  ) {
                    return surfaceRect.rgb;
                  }
                }
              }
            }
            return bgRgb;
          };

          // Adapt retained user text elements whose foreground color would become
          // unreadable against the target layout's background or master chrome.
          if (bgRgb || masterUnderlays.length > 0) {
            const slideContrastingColor = bgRgb
              ? pickContrastingTextColor(
                  bgRgb,
                  matchedLayout,
                  templatePayload.deckMeta,
                  resolveColor,
                )
              : null;
            const contrastingColorFor = (
              localRgb: readonly [number, number, number],
            ): string =>
              bgRgb &&
              localRgb[0] === bgRgb[0] &&
              localRgb[1] === bgRgb[1] &&
              localRgb[2] === bgRgb[2] &&
              slideContrastingColor
                ? slideContrastingColor
                : pickContrastingTextColor(
                    localRgb,
                    matchedLayout,
                    templatePayload.deckMeta,
                    resolveColor,
                  );

            const adaptBlockTreeContrast = (
              block: {
                flavour?: string;
                props?: Record<string, unknown>;
                children?: unknown[];
              },
              inheritedBgRgb?: readonly [number, number, number] | null,
            ) => {
              const targetBgRgb =
                block.props?.xywh !== undefined
                  ? resolveLocalBgRgb(block.props.xywh)
                  : (inheritedBgRgb ?? bgRgb);
              if (!targetBgRgb) return;
              const contrastingColor = contrastingColorFor(targetBgRgb);
              // Notes paint their own card background; only adapt note contents when
              // the note surface is explicitly transparent and directly shows the slide.
              if (
                block.flavour === "myoxus:note" &&
                !isExplicitlyTransparentColor(
                  block.props?.background,
                  resolveColor,
                )
              ) {
                return;
              }
              const isFixedBlock = block.props?.textProtection === "fixed";
              if (!isFixedBlock) {
                const propColor = block.props?.color;
                const propRgb = parseColorRgb(propColor, resolveColor);
                if (
                  propRgb &&
                  contrastRatio(propRgb, targetBgRgb) < MIN_WCAG_AA_CONTRAST
                ) {
                  host.store.updateBlock(
                    block as never,
                    { color: contrastingColor } as never,
                  );
                }
                const textObj = block.props?.text as
                  { yText?: Y.Text } | undefined;
                if (textObj?.yText instanceof Y.Text) {
                  adaptYTextContrast(
                    textObj.yText,
                    targetBgRgb,
                    contrastingColor,
                    resolveColor,
                  );
                }
              }
              if (block.flavour === "myoxus:table" && block.props?.cells) {
                const cells = block.props.cells as Record<
                  string,
                  {
                    text?: { yText?: Y.Text };
                    textProtection?: unknown;
                    backgroundColor?: unknown;
                  }
                >;
                const rows = (block.props.rows ?? {}) as Record<
                  string,
                  { rowId?: string; order?: string; backgroundColor?: unknown }
                >;
                const columns = (block.props.columns ?? {}) as Record<
                  string,
                  { order?: string; backgroundColor?: unknown }
                >;
                const orderedRowIds = Object.entries(rows)
                  .sort(([leftId, leftRow], [rightId, rightRow]) => {
                    const lo = leftRow?.order ?? "";
                    const ro = rightRow?.order ?? "";
                    if (lo !== ro) return lo < ro ? -1 : 1;
                    return leftId < rightId ? -1 : leftId > rightId ? 1 : 0;
                  })
                  .map(([rowId]) => rowId);
                const orderedColIds = Object.entries(columns)
                  .sort(([leftId, leftCol], [rightId, rightCol]) => {
                    const lo = leftCol?.order ?? "";
                    const ro = rightCol?.order ?? "";
                    if (lo !== ro) return lo < ro ? -1 : 1;
                    return leftId < rightId ? -1 : leftId > rightId ? 1 : 0;
                  })
                  .map(([colId]) => colId);
                const firstColumnId =
                  block.props.headerColumn === true
                    ? orderedColIds[0]
                    : undefined;
                const headerRowCount =
                  block.props.headerRows === undefined
                    ? 0
                    : normalizeTableHeaderRows(
                        block.props.headerRows as number | undefined,
                        orderedRowIds.length,
                      );
                const headerRowIds = new Set(
                  orderedRowIds.slice(0, headerRowCount),
                );
                for (const [cellKey, cell] of Object.entries(cells)) {
                  if (!cell || cell.textProtection === "fixed") continue;
                  const sep = cellKey.indexOf(":");
                  const rowId = sep >= 0 ? cellKey.slice(0, sep) : "";
                  const colId = sep >= 0 ? cellKey.slice(sep + 1) : "";
                  // Match TableCell.applyCellStyle precedence:
                  // cell -> column -> row -> header row / header column opaque secondary fill.
                  const ownBg =
                    cell.backgroundColor ??
                    columns[colId]?.backgroundColor ??
                    rows[rowId]?.backgroundColor;
                  if (ownBg !== undefined) {
                    if (!isExplicitlyTransparentColor(ownBg, resolveColor)) {
                      continue;
                    }
                  } else if (
                    headerRowIds.has(rowId) ||
                    (firstColumnId !== undefined && colId === firstColumnId)
                  ) {
                    continue;
                  }
                  if (cell.text?.yText instanceof Y.Text) {
                    adaptYTextContrast(
                      cell.text.yText,
                      targetBgRgb,
                      contrastingColor,
                      resolveColor,
                    );
                  }
                }
              }
              if (Array.isArray(block.children)) {
                for (const nested of block.children) {
                  if (nested && typeof nested === "object") {
                    adaptBlockTreeContrast(
                      nested as {
                        flavour?: string;
                        props?: Record<string, unknown>;
                        children?: unknown[];
                      },
                      targetBgRgb,
                    );
                  }
                }
              }
            };

            for (const retainedId of retainedAllIds) {
              const retainedBlock = host.store.getBlock(retainedId)?.model as
                | {
                    flavour?: string;
                    props?: Record<string, unknown>;
                    children?: unknown[];
                  }
                | undefined;
              if (retainedBlock) {
                adaptBlockTreeContrast(retainedBlock);
                continue;
              }

              const retainedEl = surface.getElementById(retainedId) as
                | {
                    id: string;
                    type?: string;
                    xywh?: string;
                    color?: unknown;
                    filled?: boolean;
                    fillColor?: unknown;
                    text?: Y.Text;
                  }
                | undefined;
              if (!retainedEl) continue;
              const localBgRgb = resolveLocalBgRgb(retainedEl.xywh);
              if (!localBgRgb) continue;
              const contrastingColor = contrastingColorFor(localBgRgb);
              if (retainedEl.type === "text") {
                const elRgb = parseColorRgb(retainedEl.color, resolveColor);
                if (
                  elRgb &&
                  contrastRatio(elRgb, localBgRgb) < MIN_WCAG_AA_CONTRAST
                ) {
                  surface.updateElement(retainedEl.id, {
                    color: contrastingColor,
                  });
                }
                if (retainedEl.text instanceof Y.Text) {
                  adaptYTextContrast(
                    retainedEl.text,
                    localBgRgb,
                    contrastingColor,
                    resolveColor,
                  );
                }
              } else if (
                retainedEl.type === "shape" &&
                retainedEl.text instanceof Y.Text &&
                retainedEl.text.length > 0 &&
                (!retainedEl.filled ||
                  isExplicitlyTransparentColor(
                    retainedEl.fillColor,
                    resolveColor,
                  ))
              ) {
                const elRgb = parseColorRgb(retainedEl.color, resolveColor);
                if (
                  elRgb &&
                  contrastRatio(elRgb, localBgRgb) < MIN_WCAG_AA_CONTRAST
                ) {
                  surface.updateElement(retainedEl.id, {
                    color: contrastingColor,
                  });
                }
                adaptYTextContrast(
                  retainedEl.text,
                  localBgRgb,
                  contrastingColor,
                  resolveColor,
                );
              }
            }
          }

          // Compute the z-index envelope of retained user content so underlays
          // (`master-backdrop`, `master-chrome`) sit strictly below user elements
          // and `slide-number` overlays sit strictly above user elements.
          let minRetainedIndex: string | null = null;
          let maxRetainedIndex: string | null = null;
          for (const retainedId of retainedAllIds) {
            const retainedBlock = host.store.getBlock(retainedId)?.model as
              { props?: { index?: unknown } } | undefined;
            const retainedEl = surface.getElementById(retainedId) as
              { index?: unknown } | undefined;
            const idxVal =
              typeof retainedBlock?.props?.index === "string"
                ? retainedBlock.props.index
                : typeof retainedEl?.index === "string"
                  ? retainedEl.index
                  : null;
            if (idxVal) {
              if (minRetainedIndex === null || idxVal < minRetainedIndex) {
                minRetainedIndex = idxVal;
              }
              if (maxRetainedIndex === null || idxVal > maxRetainedIndex) {
                maxRetainedIndex = idxVal;
              }
            }
          }

          const elementById = new Map(
            matchedLayout.elements.map((el) => [el.id, el]),
          );
          const collectMasterBucket = (
            predicate: (el: PresentationLayoutElementSnapshot) => boolean,
            excludeIds?: ReadonlySet<string>,
          ): {
            elements: PresentationLayoutElementSnapshot[];
            ids: Set<string>;
          } => {
            const ids = new Set<string>();
            const expand = (id: string) => {
              if (ids.has(id) || excludeIds?.has(id)) return;
              const entry = elementById.get(id);
              if (!entry) return;
              ids.add(id);
              for (const childId of entry.groupChildIds ?? []) {
                expand(childId);
              }
            };
            for (const el of matchedLayout.elements) {
              if (predicate(el)) {
                expand(el.id);
              }
            }
            return {
              elements: matchedLayout.elements.filter((el) => ids.has(el.id)),
              ids,
            };
          };
          const backdropBucket = collectMasterBucket(
            (el) => el.deckRole === "master-backdrop",
          );
          const chromeBucket = collectMasterBucket(
            (el) => el.deckRole === "master-chrome",
            backdropBucket.ids,
          );
          const underlayIds = new Set([
            ...backdropBucket.ids,
            ...chromeBucket.ids,
          ]);
          const overlayBucket = collectMasterBucket(
            (el) => el.deckRole === "slide-number",
            underlayIds,
          );

          // Allocate z-order keys strictly in bucket order (backdrop < chrome <
          // retained content < overlay) while materializing all master buckets
          // together so cross-bucket groups/connectors resolve shared IDs and
          // never duplicate grouped children in `retainedChildIds`.
          const indexByMasterId = new Map<string, string>();
          let underlayIdx: string | null = null;
          for (const el of backdropBucket.elements) {
            const next = safeGenerateKeyBetween(underlayIdx, minRetainedIndex);
            underlayIdx = next;
            indexByMasterId.set(el.id, next);
          }
          for (const el of chromeBucket.elements) {
            const next = safeGenerateKeyBetween(underlayIdx, minRetainedIndex);
            underlayIdx = next;
            indexByMasterId.set(el.id, next);
          }
          let overlayIdx: string | null = maxRetainedIndex ?? underlayIdx;
          for (const el of overlayBucket.elements) {
            const next = safeGenerateKeyBetween(overlayIdx, null);
            overlayIdx = next;
            indexByMasterId.set(el.id, next);
          }

          const allMasterElements = [
            ...backdropBucket.elements,
            ...chromeBucket.elements,
            ...overlayBucket.elements,
          ];
          const createdMasters = this._materializeLayoutElementList(
            host,
            surface,
            allMasterElements,
            fx,
            fy,
            scaleX,
            scaleY,
            (el) =>
              indexByMasterId.get(el.id) ??
              safeGenerateKeyBetween(overlayIdx, null),
          );
          for (const createdId of createdMasters) {
            retainedChildIds[createdId] = true;
          }

          const framePatch: Record<string, unknown> = {
            childElementIds: retainedChildIds,
            slideLayout: frame.props.slideLayout ?? matchedLayout.id,
            background: nextBackground,
          };
          host.store.updateBlock(frame, framePatch as never);
        }
      }),
    );
    EdgelessFrameManager.syncSlideNumberElements(host.store, undefined, {
      resolveFrameElements: frameManager
        ? (f) => frameManager.resolveFrameContents(f, { recursive: false })
        : undefined,
    });
    host.store.captureSync();
    this._bump();
    return true;
  };

  private _tryActivatePresentation(
    host: EditorHost,
    mode: NavigatorMode,
    startFrameId?: string,
  ): boolean {
    const docMode = host.std.getOptional(DocModeProvider);
    if (docMode && docMode.getEditorMode() !== "edgeless") {
      return false;
    }
    const gfx = host.std.getOptional(GfxControllerIdentifier);
    if (!gfx) return false;

    const validStartFrameId =
      startFrameId &&
      this._getSortedFrames().some((frame) => frame.id === startFrameId)
        ? startFrameId
        : undefined;

    if (validStartFrameId) {
      this._selected$.value = [validStartFrameId];
      gfx.selection.set({
        elements: [validStartFrameId],
        editing: false,
      });
    }

    // Pass `startFrameId` in tool options because `ToolController.setTool`
    // clears `gfx.selection` before activating the target tool.
    gfx.tool.setTool(
      PresentTool,
      validStartFrameId ? { mode, startFrameId: validStartFrameId } : { mode },
    );
    return true;
  }

  /**
   * Switches to Edgeless mode if necessary and activates Presentation mode
   * deterministically, optionally starting on `startFrameId`.
   */
  enterPresentationMode = (startFrameId?: string): void => {
    const host = this._host;
    if (!host) return;

    const mode: NavigatorMode = this._settings$.peek().fillScreen
      ? "fill"
      : "fit";

    if (this._tryActivatePresentation(host, mode, startFrameId)) {
      this._pendingPresentationStart = null;
      return;
    }

    // Arm a deterministic one-shot start fulfilled in `setHost` once the
    // Edgeless host attaches (and cancelled on unmount or doc switch).
    this._pendingPresentationStart = {
      docId: host.store.id,
      mode,
      startFrameId,
    };
    host.std.getOptional(DocModeProvider)?.setEditorMode("edgeless");
  };

  /**
   * Mounts a readonly `preview-edgeless` thumbnail for `frameId` into
   * `container` and keeps its viewport fitted to the frame's bounds, theme
   * background, container width, and `fillScreen` setting.
   */
  mountPreview = (
    container: HTMLElement,
    frameId: string,
    options: FramePreviewOptions = {},
  ): (() => void) => {
    const host = this._host;
    if (!host) return () => {};
    const frame = this._getSortedFrames().find((f) => f.id === frameId);
    if (!frame || !frame.xywh) return () => {};

    const doc = frame.store.workspace.getDoc(frame.store.id);
    if (!doc) return () => {};

    const ownerDoc = container.ownerDocument;
    ensurePreviewStyles(ownerDoc);

    const resolveSurfaceSize = () => {
      const measuredWidth =
        options.width ??
        (container.clientWidth > 0
          ? container.clientWidth
          : DEFAULT_PREVIEW_WIDTH);
      const measuredHeight =
        options.height ??
        Math.max(
          1,
          Math.round(
            (measuredWidth * DEFAULT_PREVIEW_HEIGHT) / DEFAULT_PREVIEW_WIDTH,
          ),
        );
      return { width: measuredWidth, height: measuredHeight };
    };

    const surfaceEl = ownerDoc.createElement("div");
    surfaceEl.dataset.framePreviewSurface = "";
    const initialSize = resolveSurfaceSize();
    Object.assign(surfaceEl.style, {
      width: options.width !== undefined ? `${initialSize.width}px` : "100%",
      height: `${initialSize.height}px`,
      display: "grid",
      placeItems: "center",
      position: "relative",
      overflow: "hidden",
    });

    const viewportEl = ownerDoc.createElement("div");
    viewportEl.dataset.framePreviewViewport = "";
    Object.assign(viewportEl.style, {
      position: "relative",
      maxWidth: "100%",
      overflow: "hidden",
      pointerEvents: "none",
      userSelect: "none",
    });
    surfaceEl.append(viewportEl);
    container.replaceChildren(surfaceEl);

    const previewStore = acquirePreviewStore(doc);
    let previewHost: EditorHost | null = null;
    let disposed = false;

    const syncBackground = () => {
      if (disposed) return;
      const themeProvider = host.std.getOptional(ThemeProvider);
      if (!themeProvider) return;
      viewportEl.style.backgroundColor = themeProvider.generateColorProperty(
        frame.props.background,
        DefaultTheme.transparent,
      );
    };

    const refreshViewport = (syncRect = false) => {
      if (disposed || !previewHost || !frame.xywh) return;
      const gfx = previewHost.std.getOptional(GfxControllerIdentifier);
      if (!gfx) return;
      // Wide 16:9 / 1920x1080 slides in narrow sidecards require zooming below
      // the interactive canvas floor of 0.1 so thumbnail content stays unclipped.
      gfx.viewport.ZOOM_MIN = PREVIEW_ZOOM_MIN;
      if (syncRect) {
        gfx.viewport.refreshClientRect?.();
      }
      gfx.viewport.setViewportByBound(Bound.deserialize(frame.xywh));
    };

    const syncDimensions = () => {
      if (disposed || !frame.xywh) return;
      const [, , w, h] = deserializeXYWH(frame.xywh);
      if (w <= 0 || h <= 0) return;
      const { width: surfaceWidth, height: surfaceHeight } =
        resolveSurfaceSize();
      surfaceEl.style.width =
        options.width !== undefined ? `${surfaceWidth}px` : "100%";
      surfaceEl.style.height = `${surfaceHeight}px`;

      const fill = this._settings$.peek().fillScreen;
      const scale = fill
        ? Math.max(surfaceWidth / w, surfaceHeight / h)
        : Math.min(surfaceWidth / w, surfaceHeight / h);
      viewportEl.style.width = `${w * scale}px`;
      viewportEl.style.height = `${h * scale}px`;
      syncBackground();
      refreshViewport(true);
    };

    class FrameThumbnailWatcher extends LifeCycleWatcher {
      static override key = "frame-thumbnail-watcher";
      private _disposables: DisposableGroup | null = null;

      override mounted() {
        const watcherDisposables = new DisposableGroup();
        let sizeSub: { unsubscribe(): void } | null = null;
        const attachViewport = () => {
          const gfx = this.std.getOptional(GfxControllerIdentifier);
          if (!gfx) return;
          sizeSub?.unsubscribe();
          gfx.viewport.ZOOM_MIN = PREVIEW_ZOOM_MIN;
          sizeSub = gfx.viewport.sizeUpdated.subscribe(() => {
            refreshViewport();
          });
          refreshViewport(true);
        };
        watcherDisposables.add(() => sizeSub?.unsubscribe());

        const viewSub = this.std.view.viewUpdated.subscribe((event) => {
          const isPageMount =
            event.type === "block" &&
            event.method === "add" &&
            event.view.model.flavour === "myoxus:page";
          if (!isPageMount) return;
          attachViewport();
        });
        watcherDisposables.add(() => viewSub.unsubscribe());
        // Attach immediately in case `GfxController` and page view mounted
        // before this watcher registered its `viewUpdated` listener.
        attachViewport();
        this._disposables = watcherDisposables;
      }

      override unmounted() {
        this._disposables?.dispose();
        this._disposables = null;
      }
    }

    const viewManager = host.std.get(ViewExtensionManagerIdentifier);
    const docModeService = host.std.get(DocModeProvider);
    const runtimeExtensions: ExtensionType[] = [
      ViewportElementExtension("[data-frame-preview-viewport]"),
      FrameThumbnailWatcher,
      DocModeExtension(docModeService),
    ];

    // Size `viewportEl` and project the frame background BEFORE mounting the
    // preview host so initial `Viewport.setShellElement` never caches 0x0.
    syncDimensions();
    previewHost = new BlockStdScope({
      store: previewStore,
      extensions: viewManager.get("preview-edgeless").concat(runtimeExtensions),
    }).render();
    viewportEl.replaceChildren(previewHost);
    refreshViewport();

    let containerObserver: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined") {
      containerObserver = new ResizeObserver(() => {
        syncDimensions();
      });
      containerObserver.observe(container);
    }

    const themeProvider = host.std.getOptional(ThemeProvider);
    const stopTheme = themeProvider
      ? effect(() => {
          void themeProvider.edgeless$?.value;
          void themeProvider.app$?.value;
          syncBackground();
        })
      : null;

    let resizeTimer: ReturnType<typeof setTimeout> | null = null;
    const propsSub = frame.propsUpdated.subscribe(() => {
      syncBackground();
      if (resizeTimer !== null) clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        resizeTimer = null;
        syncDimensions();
      }, 10);
    });
    const stopSettings = this._settings$.subscribe(() => {
      syncDimensions();
    });

    return () => {
      disposed = true;
      if (resizeTimer !== null) clearTimeout(resizeTimer);
      containerObserver?.disconnect();
      containerObserver = null;
      stopTheme?.();
      propsSub.unsubscribe();
      stopSettings();
      previewHost = null;
      surfaceEl.remove();
      releasePreviewStore(doc);
    };
  };
}
