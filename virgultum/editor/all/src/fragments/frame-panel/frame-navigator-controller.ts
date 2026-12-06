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
  type NavigatorMode,
} from "@virgultum/canvas/blocks";
import {
  EdgelessLegacySlotIdentifier,
  getSurfaceBlock,
} from "@virgultum/canvas-runtime/surface";
import { ViewExtensionManagerIdentifier } from "@virgultum/core/extensions";
import { DefaultTheme, type FrameBlockModel } from "@virgultum/core/models";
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
} from "@virgultum/core/runtime/gfx";
import {
  DocModeExtension,
  DocModeProvider,
  EditPropsStore,
  ThemeProvider,
  ViewportElementExtension,
} from "@virgultum/core/services";
import {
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
  selected: boolean;
  xywh: string;
  elementCount: number;
}>;

export type FrameNavigatorState = Readonly<{
  frames: readonly FrameNavigatorItem[];
  selectedIds: readonly string[];
  readonly: boolean;
  settings: FrameNavigatorSettings;
}>;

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

    const items: FrameNavigatorItem[] = frames.map((frame, index) => {
      const selected = selectedSet.has(frame.id);
      if (selected) validSelected.push(frame.id);
      const elementCount = frameManager
        ? frameManager.resolveFrameContents(frame).length
        : frame.childIds.length;
      return {
        id: frame.id,
        index,
        presentationIndex:
          frame.props.presentationIndex ?? frame.props.index ?? "",
        title: frame.props.title.toString(),
        selected,
        xywh: frame.xywh,
        elementCount,
      };
    });

    return {
      frames: items,
      selectedIds: validSelected,
      readonly: this._host?.store.readonly ?? true,
      settings,
    };
  }

  private _syncTitleObservers(): void {
    this._titleDisposables?.dispose();
    this._titleDisposables = null;
    if (!this._host || this._subscribers === 0) return;

    const group = new DisposableGroup();
    const onTitleChange = () => this._bump();
    for (const frame of this._getSortedFrames()) {
      const yText = frame.props.title.yText;
      yText.observe(onTitleChange);
      group.add(() => yText.unobserve(onTitleChange));
    }
    this._titleDisposables = group;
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

    host.store.captureSync();
    this._bump();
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
   * Creates a standard 16:9 (`1600×900`) slide frame at the viewport center,
   * selects and focuses it, and refreshes state. No-op in read-only mode.
   */
  createSlideFrame = (): FrameBlockModel | null => {
    const host = this._host;
    if (!host || host.store.readonly) return null;

    const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
    if (frameManager) {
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

    const existing = this._getSortedFrames();
    let lastPresentationIndex: string | null = null;
    for (const frame of existing) {
      if (frame.props.presentationIndex) {
        lastPresentationIndex = frame.props.presentationIndex;
      }
    }
    const presentationIndex = generateKeyBetweenV2(lastPresentationIndex, null);
    const [w, h] = DEFAULT_SLIDE_SIZE;
    host.store.captureSync();
    const frameId = host.store.addBlock(
      "myoxus:frame",
      {
        title: new Text(`Frame ${existing.length + 1}`),
        xywh: new Bound(0, 0, w, h).serialize(),
        presentationIndex,
      },
      surface.id,
    );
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
