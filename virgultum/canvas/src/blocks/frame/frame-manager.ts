import {
  EdgelessCRUDIdentifier,
  Overlay,
  type SurfaceBlockModel,
} from "@virgultum/canvas-runtime/surface";
import { DisposableGroup } from "@virgultum/core/primitives/disposable";
import {
  ErrorCode,
  VirgultumError,
} from "@virgultum/core/primitives/exceptions";
import {
  Bound,
  deserializeXYWH,
  getCommonBound,
  type IVec,
  type SerializedXYWH,
} from "@virgultum/core/primitives/gfx";
import type { FrameBlockModel } from "@virgultum/core/models";
import { EditPropsStore } from "@virgultum/core/services";
import {
  generateKeyBetweenV2,
  getTopElements,
  GfxBlockElementModel,
  type GfxController,
  GfxExtension,
  GfxExtensionIdentifier,
  type GfxModel,
  isGfxGroupCompatibleModel,
  renderableInEdgeless,
} from "@virgultum/core/runtime/gfx";
import {
  type BlockModel,
  hasFixedTextOwner,
  type Store,
  Text,
} from "@virgultum/core/store";
import * as Y from "yjs";

const FRAME_PADDING = 40;
const FRAME_READING_ROW_TOLERANCE = 24;
const MERMAID_FLOWCHART_STYLE_VERSION = "gfx-flowchart-v1";

function formatSlideNumberValue(
  existing: string,
  visibleIndex: number,
  visibleTotal: number,
): string {
  const trimmed = existing.trim();
  if (trimmed === "" || trimmed === "#" || trimmed === "<#>") {
    return String(visibleIndex);
  }
  const ofMatch =
    /^([^\d]*?)(\d+)(\s*(?:\/|of|von|sur|de)\s*)(\d+)([^\d]*)$/i.exec(existing);
  if (ofMatch) {
    return `${ofMatch[1]}${visibleIndex}${ofMatch[3]}${visibleTotal}${ofMatch[5]}`;
  }
  const singleMatch = /^([^\d]*?)(\d+)([^\d]*)$/.exec(existing);
  if (singleMatch) {
    return `${singleMatch[1]}${visibleIndex}${singleMatch[3]}`;
  }
  // Preserve custom non-numeric prose instead of overwriting user-authored text.
  return existing;
}

function replaceTextValue(target: unknown, nextValue: string): boolean {
  if (target instanceof Y.Text) {
    if (hasFixedTextOwner(target)) return false;
    if (target.toString() === nextValue) return false;
    const firstAttrs = (
      target.toDelta() as Array<{
        insert?: unknown;
        attributes?: Record<string, unknown>;
      }>
    ).find((op) => typeof op.insert === "string" && op.attributes)?.attributes;
    if (target.length > 0) target.delete(0, target.length);
    if (nextValue.length > 0) {
      if (firstAttrs) {
        target.insert(0, nextValue, firstAttrs);
      } else {
        target.insert(0, nextValue);
      }
    }
    return true;
  }
  if (
    target &&
    typeof target === "object" &&
    "yText" in target &&
    (target as { yText?: unknown }).yText instanceof Y.Text
  ) {
    return replaceTextValue((target as { yText: Y.Text }).yText, nextValue);
  }
  if (
    target &&
    typeof target === "object" &&
    "replace" in target &&
    typeof (target as { replace?: unknown }).replace === "function" &&
    "toString" in target
  ) {
    const current = String((target as { toString: () => string }).toString());
    if (current === nextValue) return false;
    (target as { replace: (i: number, l: number, s: string) => void }).replace(
      0,
      current.length,
      nextValue,
    );
    return true;
  }
  return false;
}

export interface ResolveFrameContentsOptions {
  /** Expand nested groups and child frames with cycle protection. */
  recursive?: boolean;
  /** Sort top-to-bottom (row-clustered within 24 canvas units), then left-to-right. */
  ordered?: boolean;
}

function textPropToString(value: unknown) {
  if (typeof value === "string") return value;
  if (value && typeof value === "object" && "toString" in value) {
    const text = (value as { toString?: () => string }).toString?.();
    return text === "[object Object]" ? "" : (text ?? "");
  }
  return "";
}

export type NavigatorMode = "fill" | "fit";

export class FrameOverlay extends Overlay {
  static override overlayName: string = "frame";

  private _disposable = new DisposableGroup();

  private _frame: FrameBlockModel | null = null;

  private _innerElements = new Set<GfxModel>();

  private readonly _prevXYWH: SerializedXYWH | null = null;

  private get _frameManager() {
    return this.gfx.std.get(EdgelessFrameManagerIdentifier);
  }

  constructor(gfx: GfxController) {
    super(gfx);
  }

  private _reset() {
    this._disposable.dispose();
    this._disposable = new DisposableGroup();

    this._frame = null;
    this._innerElements.clear();
  }

  override clear() {
    if (this._frame === null && this._innerElements.size === 0) return;
    this._reset();
    this._renderer?.refresh();
  }

  highlight(
    frame: FrameBlockModel,
    highlightElementsInBound = false,
    highlightOutline = true,
  ) {
    if (!highlightElementsInBound && !highlightOutline) return;

    let needRefresh = false;

    if (highlightOutline && this._prevXYWH !== frame.xywh) {
      needRefresh = true;
    }

    let innerElements = new Set<GfxModel>();
    if (highlightElementsInBound) {
      innerElements = new Set(
        getTopElements(
          this._frameManager.getContainedElementsInFrame(frame),
        ).concat(
          this._frameManager.resolveFrameContents(frame).filter((child) => {
            return frame.intersectsBound(child.elementBound);
          }),
        ),
      );
      if (!areSetsEqual(this._innerElements, innerElements)) {
        needRefresh = true;
      }
    }

    if (!needRefresh) return;

    this._reset();
    if (highlightOutline) this._frame = frame;
    if (highlightElementsInBound) this._innerElements = innerElements;

    const subscription = frame.deleted.subscribe(() => {
      subscription.unsubscribe();
      this.clear();
    });

    this._disposable.add(subscription);
    this._renderer?.refresh();
  }

  override render(ctx: CanvasRenderingContext2D): void {
    ctx.strokeStyle = "#1E96EB";
    ctx.lineWidth = 2 / this.gfx.viewport.zoom;
    const radius = 2 / this.gfx.viewport.zoom;

    if (this._frame) {
      const { x, y, w, h } = this._frame.elementBound;
      ctx.beginPath();
      ctx.roundRect(x, y, w, h, radius);
      ctx.stroke();
    }

    this._innerElements.forEach((element) => {
      const [x, y, w, h] = deserializeXYWH(element.xywh);
      ctx.save();
      ctx.beginPath();
      ctx.translate(x + w / 2, y + h / 2);
      ctx.rotate((element.rotate * Math.PI) / 180);
      ctx.roundRect(-w / 2, -h / 2, w, h, radius);
      ctx.stroke();
      ctx.restore();
    });
  }
}

export const EdgelessFrameManagerIdentifier =
  GfxExtensionIdentifier<EdgelessFrameManager>("frame-manager");

export class EdgelessFrameManager extends GfxExtension {
  static override key = "frame-manager";

  private readonly _disposable = new DisposableGroup();
  private _disposed = false;
  private _autoAttachSuspendCount = 0;

  /**
   * Temporarily suspends microtask auto-attachment of newly added canvas
   * elements and blocks to overlapping frames (e.g., during multi-step async
   * clipboard paste/duplicate or interactive frame drawing).
   */
  suspendAutoFrameAttachment(): () => void {
    this._autoAttachSuspendCount += 1;
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this._autoAttachSuspendCount = Math.max(
        0,
        this._autoAttachSuspendCount - 1,
      );
    };
  }

  /**
   * Get all frames sorted in canonical presentation order: frames with a
   * non-empty `presentationIndex` sort first lexicographically, followed by
   * unindexed legacy frames ordered by `props.index` (tie-broken by `id`).
   */
  get frames() {
    return Object.values(this.gfx.doc.blocks.value)
      .map(({ model }) => model)
      .filter(isFrameBlock)
      .sort(EdgelessFrameManager.framePresentationComparator);
  }

  constructor(gfx: GfxController) {
    super(gfx);
    this._watchElementAdded();
  }

  static framePresentationComparator<
    T extends
      | FrameBlockModel
      | { id?: string; props: { index: string; presentationIndex?: string } },
  >(a: T, b: T) {
    function stringCompare(left: string, right: string) {
      if (left < right) return -1;
      if (left > right) return 1;
      return 0;
    }

    const readPresentationIndex = (frame: T): string => {
      const props = frame.props as {
        presentationIndex?: string;
        presentationIndex$?: { value?: string };
      };
      return props.presentationIndex$?.value ?? props.presentationIndex ?? "";
    };

    const aPre = readPresentationIndex(a);
    const bPre = readPresentationIndex(b);

    if (aPre && bPre) {
      const byPre = stringCompare(aPre, bPre);
      if (byPre !== 0) return byPre;
    } else if (aPre) {
      return -1;
    } else if (bPre) {
      return 1;
    }

    const byIndex = stringCompare(a.props.index ?? "", b.props.index ?? "");
    if (byIndex !== 0) return byIndex;

    return stringCompare(
      (a as { id?: string }).id ?? "",
      (b as { id?: string }).id ?? "",
    );
  }

  private _isAncestorOfFrame(candidate: GfxModel, frame: FrameBlockModel) {
    if (candidate === frame) return true;
    let current = frame.group;
    while (current) {
      if (current === candidate) return true;
      current = current.group;
    }
    if (
      isGfxGroupCompatibleModel(candidate) &&
      candidate.hasDescendant(frame)
    ) {
      return true;
    }
    return false;
  }

  private _pickWinningFrame(candidates: FrameBlockModel[]) {
    if (candidates.length === 0) return null;
    if (candidates.length === 1) return candidates[0];

    // Innermost contained frame takes precedence over any enclosing outer frame.
    const innermost = candidates.filter(
      (candidate) =>
        !candidates.some(
          (other) =>
            other !== candidate &&
            (candidate.hasDescendant(other) ||
              (candidate.elementBound.contains(other.elementBound) &&
                !other.elementBound.contains(candidate.elementBound))),
        ),
    );
    const pool = innermost.length > 0 ? innermost : candidates;

    // Break remaining overlap ties by topmost visual canvas layer order, never presentationIndex.
    return pool.reduce((winner, candidate) => {
      const layerOrder = this.gfx.layer.compare(winner, candidate);
      if (layerOrder < 0) return candidate;
      if (layerOrder > 0) return winner;
      return candidate.id > winner.id ? candidate : winner;
    });
  }

  private _sortResolvedContents(elements: GfxModel[]) {
    if (elements.length <= 1) return elements;
    const compareTie = (a: GfxModel, b: GfxModel) => {
      const layerOrder = this.gfx.layer.compare(a, b);
      if (layerOrder !== 0) return layerOrder;
      return a.id.localeCompare(b.id);
    };

    const byY = [...elements].sort((a, b) => {
      const dy = a.elementBound.y - b.elementBound.y;
      if (dy !== 0) return dy;
      const dx = a.elementBound.x - b.elementBound.x;
      if (dx !== 0) return dx;
      return compareTie(a, b);
    });

    const ordered: GfxModel[] = [];
    let row: GfxModel[] = [byY[0]];
    let rowAnchorY = byY[0].elementBound.y;

    const flushRow = () => {
      row.sort((a, b) => {
        const dx = a.elementBound.x - b.elementBound.x;
        if (dx !== 0) return dx;
        return compareTie(a, b);
      });
      ordered.push(...row);
    };

    for (let i = 1; i < byY.length; i++) {
      const item = byY[i];
      if (item.elementBound.y - rowAnchorY <= FRAME_READING_ROW_TOLERANCE) {
        row.push(item);
      } else {
        flushRow();
        row = [item];
        rowAnchorY = item.elementBound.y;
      }
    }
    flushRow();
    return ordered;
  }

  private _addChildrenToLegacyFrame(frame: FrameBlockModel) {
    if (frame.props.childElementIds !== undefined) return;
    const elements = getTopElements(this.getContainedElementsInFrame(frame));
    const childElements = elements.filter(
      (element) => this.getParentFrame(element) === null && element !== frame,
    );

    frame.addChildren(childElements);
  }

  private _addFrameBlock(bound: Bound) {
    const surfaceModel = this.gfx.surface as SurfaceBlockModel;
    const props = this.gfx.std
      .get(EditPropsStore)
      .applyLastProps("myoxus:frame", {
        title: new Text(new Y.Text(`Frame ${this.frames.length + 1}`)),
        xywh: bound.serialize(),
        index: this.gfx.layer.generateIndex(true),
        presentationIndex: this.generatePresentationIndex(),
      });

    const id = this.gfx.doc.addBlock("myoxus:frame", props, surfaceModel);
    const frameModel = this.gfx.getElementById(id);

    if (!frameModel || !isFrameBlock(frameModel)) {
      throw new VirgultumError(
        ErrorCode.GfxBlockElementError,
        "Frame model is not found",
      );
    }

    return frameModel;
  }

  private _watchElementAdded() {
    if (!this.gfx.surface) {
      return;
    }

    const { surface: surfaceModel, doc } = this.gfx;

    this._disposable.add(
      surfaceModel.elementAdded.subscribe(({ id, local }) => {
        if (this._autoAttachSuspendCount > 0) return;
        const undoManager = (
          doc as unknown as {
            history?: {
              undoManager?: { undoing?: boolean; redoing?: boolean };
            };
          }
        ).history?.undoManager;
        if (undoManager?.undoing === true || undoManager?.redoing === true) {
          return;
        }
        const element = surfaceModel.getElementById(id);
        if (element && local) {
          // The entire frame detection logic must be in microtask for timing reasons:
          //
          // 1. For connectors: When elementAdded fires, connectors have invalid bounds [0,0,0,0]
          //    because their path/bounds are calculated in a separate microtask of updateConnectorPath by connector-watcher.
          //    We need to wait for that calculation to complete before frame detection.
          //
          // 2. For shapes: Although they have valid bounds immediately, processing them in microtask
          //    ensures consistent timing and allows other initialization to complete first.
          //
          // 3. Group compatibility: Some elements may need to establish their group relationships
          //    before being considered for frame membership.
          //
          // By embedding the entire logic in microtask, we ensure:
          // - Connectors have proper bounds calculated (not [0,0,0,0])
          // - getFrameFromPoint() works correctly with valid element centers
          // - All element initialization is complete before frame detection
          queueMicrotask(() => {
            if (
              this._disposed ||
              this._autoAttachSuspendCount > 0 ||
              this.gfx.doc.readonly ||
              !surfaceModel.hasElementById(id)
            ) {
              return;
            }
            const frame = this.getFrameFromPoint(element.elementBound.center);

            // if the container created with a frame, skip it.
            if (
              isGfxGroupCompatibleModel(element) &&
              frame &&
              element.hasChild(frame)
            ) {
              return;
            }

            // Only add elements that aren't already grouped and have a valid frame
            if (!element.group && frame) {
              this.addElementsToFrame(frame, [element]);
            }
          });
        }
      }),
    );

    this._disposable.add(
      doc.slots.blockUpdated.subscribe((payload) => {
        if (this._disposed) return;
        const undoManager = (
          doc as unknown as {
            history?: {
              undoManager?: { undoing?: boolean; redoing?: boolean };
            };
          }
        ).history?.undoManager;
        const isHistoryReplay =
          undoManager?.undoing === true || undoManager?.redoing === true;

        if (
          payload.flavour === "myoxus:frame" &&
          payload.isLocal &&
          !doc.readonly &&
          !isHistoryReplay &&
          (payload.type === "delete" ||
            (payload.type === "add" && !payload.init))
        ) {
          EdgelessFrameManager.syncSlideNumberElements(doc, undefined, {
            excludeFrameIds:
              payload.type === "delete" ? new Set([payload.id]) : undefined,
            resolveFrameElements: (frame) =>
              this.resolveFrameContents(frame, { recursive: false }),
          });
        }
        if (
          this._autoAttachSuspendCount === 0 &&
          payload.type === "add" &&
          payload.isLocal &&
          !payload.init &&
          !doc.readonly &&
          !isHistoryReplay &&
          payload.model instanceof GfxBlockElementModel &&
          renderableInEdgeless(doc, surfaceModel, payload.model)
        ) {
          const blockId = payload.id;
          const blockModel = payload.model;
          queueMicrotask(() => {
            if (
              this._disposed ||
              this._autoAttachSuspendCount > 0 ||
              doc.readonly ||
              !doc.hasBlock(blockId) ||
              Boolean(blockModel.group)
            ) {
              return;
            }
            const ignoreFrames = isFrameBlock(blockModel) ? [blockModel] : [];
            const frame = this.getTargetFrameForElements(
              [blockModel],
              ignoreFrames,
            );
            if (!frame) return;

            if (
              isFrameBlock(blockModel) &&
              blockModel.containsBound(frame.elementBound)
            ) {
              return;
            }
            this.addElementsToFrame(frame, [blockModel]);
          });
        }
      }),
    );
  }

  /**
   * Reset parent of elements to the frame, enforcing exclusive single-frame
   * ownership across all non-protected elements in one transaction.
   */
  addElementsToFrame(frame: FrameBlockModel, elements: GfxModel[]) {
    if (this.gfx.doc.readonly || frame.isLocked()) return;

    if (frame.props.childElementIds === undefined) {
      this._addChildrenToLegacyFrame(frame);
    }

    const candidates = elements.filter(
      (el) => !this._isAncestorOfFrame(el, frame),
    );
    if (candidates.length === 0) return;

    const attachable: GfxModel[] = [];
    this.gfx.doc.transact(() => {
      for (const el of candidates) {
        const previousParent = this.getParentFrame(el);
        if (previousParent && previousParent !== frame) {
          // Preserve elements whose previous parent refuses detachment (e.g. managed Mermaid flowchart nodes).
          if (this._isProtectedMermaidFrameChild(previousParent, el)) {
            continue;
          }
          // oxlint-disable-next-line unicorn/prefer-dom-node-remove
          previousParent.removeChild(el);
        }
        attachable.push(el);
      }

      const newElements = attachable.filter(
        (el) => !frame.childElements.includes(el),
      );
      if (newElements.length > 0) {
        frame.addChildren(newElements);
      }
    });

    this._normalizeMermaidFlowchartFrameChildren(frame, attachable);
  }

  private _getMermaidFlowchartOwner(frame: FrameBlockModel) {
    const doc = this.gfx.doc as {
      getBlocksByFlavour?: (flavour: string) => Array<{
        model?: {
          props?: {
            diagramType?: unknown;
            reference?: unknown;
            source?: unknown;
          };
        };
      }>;
    };
    const blocks = doc.getBlocksByFlavour?.("myoxus:mermaid") ?? [];
    return blocks.find(({ model }) => {
      const props = model?.props;
      if (props?.reference !== frame.id) return false;
      const source = textPropToString(props.source).trimStart();
      const diagramType = String(props.diagramType ?? "");
      return (
        diagramType === "flowchart" ||
        /^(?:flowchart(?:-elk)?|graph)\b/i.test(source)
      );
    })?.model;
  }

  private _nextMermaidFlowchartNodeId(frame: FrameBlockModel) {
    const used = new Set<string>();
    for (const child of frame.childElements) {
      const yMap = (
        child as unknown as {
          yMap?: { get?: (key: string) => unknown };
        }
      ).yMap;
      const nodeId = String(yMap?.get?.("mermaidNodeId") ?? "");
      if (nodeId) used.add(nodeId);
    }
    let index = 1;
    while (used.has(`N${index}`)) index++;
    return `N${index}`;
  }

  private _normalizeMermaidFlowchartFrameChildren(
    frame: FrameBlockModel,
    elements: GfxModel[],
  ) {
    if (!this._getMermaidFlowchartOwner(frame)) return;

    for (const element of elements) {
      const shape = element as unknown as {
        color?: string;
        fillColor?: string;
        filled?: boolean;
        fontFamily?: string;
        fontSize?: number;
        fontStyle?: string;
        fontWeight?: string;
        id?: string;
        index?: string;
        radius?: number;
        shapeStyle?: string;
        shapeType?: string;
        strokeColor?: string;
        strokeStyle?: string;
        strokeWidth?: number;
        text?: Y.Text;
        textAlign?: string;
        textDisplay?: boolean;
        textVerticalAlign?: string;
        type?: string;
        xywh?: string;
        yMap?: {
          get?: (key: string) => unknown;
          set?: (key: string, value: unknown) => void;
        };
      };
      if (shape.type !== "shape" || !shape.yMap?.set) continue;
      if (
        shape.yMap.get?.("mermaidRole") === "mermaid-flowchart-subgraph" ||
        shape.yMap.get?.("mermaidSubgraphId")
      ) {
        continue;
      }
      const existingRole = String(shape.yMap.get?.("mermaidRole") ?? "");
      const existingNodeId = String(shape.yMap.get?.("mermaidNodeId") ?? "");
      const existingStyleVersion = String(
        shape.yMap.get?.("mermaidFlowchartVisualStyleVersion") ?? "",
      );
      if (
        existingRole === "mermaid-flowchart-node" &&
        existingNodeId &&
        existingStyleVersion === MERMAID_FLOWCHART_STYLE_VERSION
      ) {
        continue;
      }

      if (!shape.yMap.get?.("mermaidRole")) {
        shape.yMap.set("mermaidRole", "mermaid-flowchart-node");
      }
      if (!shape.yMap.get?.("mermaidNodeId")) {
        shape.yMap.set(
          "mermaidNodeId",
          this._nextMermaidFlowchartNodeId(frame),
        );
      }
      if (!shape.yMap.get?.("mermaidNodeLabel")) {
        shape.yMap.set("mermaidNodeLabel", shape.text?.toString() ?? "");
      }
      shape.yMap.set("mermaidNodeShape", "rect");
      shape.yMap.set(
        "mermaidFlowchartVisualStyleVersion",
        MERMAID_FLOWCHART_STYLE_VERSION,
      );

      const updates: Record<string, unknown> = {
        color: "#1f2937",
        fillColor: "#f8fafc",
        filled: true,
        fontFamily: "virgultum:surface:Inter",
        fontSize: 16,
        fontStyle: "normal",
        fontWeight: "400",
        index: this.gfx.layer.generateIndex(),
        radius: 0,
        shapeStyle: "General",
        shapeType: "rect",
        strokeColor: "#475569",
        strokeStyle: "solid",
        strokeWidth: 2,
        textAlign: "center",
        textDisplay: true,
        textVerticalAlign: "center",
      };
      if (!shape.text) {
        updates.text = new Y.Text();
      }
      if (shape.xywh) {
        const bound = Bound.deserialize(shape.xywh);
        if (bound.w < 96 || bound.w > 360 || bound.h < 56 || bound.h > 180) {
          updates.xywh = new Bound(
            bound.x + bound.w / 2 - 90,
            bound.y + bound.h / 2 - 44,
            180,
            88,
          ).serialize();
        }
      }
      const directUpdates = { ...updates };
      if (shape.id && directUpdates.text instanceof Y.Text) {
        delete directUpdates.text;
      }
      Object.assign(shape, directUpdates);
      if (shape.id) {
        this.std.get(EdgelessCRUDIdentifier).updateElement(shape.id, updates);
        this.gfx.layer.update(element, { index: true });
        this.gfx.layer.update(frame, { childElementIds: true });
      }
    }
  }

  private _attachFrameToParentIfNested(frameModel: FrameBlockModel) {
    if (frameModel.group) return;
    const parentFrame = this.getTargetFrameForElements(
      [frameModel],
      [frameModel],
    );
    if (parentFrame && !frameModel.containsBound(parentFrame.elementBound)) {
      this.addElementsToFrame(parentFrame, [frameModel]);
    }
  }

  createFrameOnBound(bound: Bound) {
    const frameModel = this._addFrameBlock(bound);

    this.reconcileFrameMembership(frameModel);
    this._attachFrameToParentIfNested(frameModel);
    this.syncSlideNumberElements();

    this.gfx.doc.captureSync();

    this.gfx.selection.set({
      elements: [frameModel.id],
      editing: false,
    });

    return frameModel;
  }

  createFrameOnElements(elements: GfxModel[]) {
    if (elements.length === 0) return;

    // Lift children inside non-frame groups to their enclosing top-level group
    // so mixed-group selections frame whole groups cleanly without detaching them.
    const lifted = elements.map((el) => {
      let current = el;
      while (current.group && !isFrameBlock(current.group)) {
        current = current.group;
      }
      return current;
    });
    const topElements = getTopElements(lifted);
    if (topElements.length === 0) return;

    const firstParent = this.getParentFrame(topElements[0]);
    const sharedParent =
      firstParent &&
      topElements.every((el) => this.getParentFrame(el) === firstParent)
        ? firstParent
        : null;
    const parentFrameBound = sharedParent?.elementBound;

    let bound =
      getCommonBound(topElements.map((el) => el.elementBound)) ??
      this.gfx.selection.selectedBound;
    if (!bound) return;
    bound = Bound.from(bound);

    if (parentFrameBound?.contains(bound)) {
      bound.x -= Math.min(0.5 * (bound.x - parentFrameBound.x), FRAME_PADDING);
      bound.y -= Math.min(0.5 * (bound.y - parentFrameBound.y), FRAME_PADDING);
      bound.w += Math.min(
        0.5 * (parentFrameBound.x + parentFrameBound.w - bound.x - bound.w),
        FRAME_PADDING,
      );
      bound.h += Math.min(
        0.5 * (parentFrameBound.y + parentFrameBound.h - bound.y - bound.h),
        FRAME_PADDING,
      );
    } else {
      bound = bound.expand(FRAME_PADDING);
    }

    const frameModel = this._addFrameBlock(bound);

    this.addElementsToFrame(frameModel, topElements);
    this._attachFrameToParentIfNested(frameModel);
    this.syncSlideNumberElements();

    this.gfx.doc.captureSync();

    this.gfx.selection.set({
      elements: [frameModel.id],
      editing: false,
    });

    return frameModel;
  }

  createFrameOnSelected() {
    return this.createFrameOnElements(this.gfx.selection.selectedElements);
  }

  createFrameOnViewportCenter(wh: [number, number]): FrameBlockModel {
    const center = this.gfx.viewport.center;
    const bound = new Bound(
      center.x - wh[0] / 2,
      center.y - wh[1] / 2,
      wh[0],
      wh[1],
    );

    return this.createFrameOnBound(bound);
  }

  generatePresentationIndex() {
    this.refreshLegacyFrameOrder();
    let before: string | null = null;
    for (const frame of this.frames) {
      if (frame.props.presentationIndex) {
        before = frame.props.presentationIndex;
      }
    }

    return generateKeyBetweenV2(before, null);
  }

  /**
   * Canonical geometric containment predicate shared by authoring tools,
   * resize, highlight, and read-safe spatial fallback:
   * - Excludes `frame` itself and any ancestor container of `frame`.
   * - Matches when `element.elementBound.center` lies strictly inside
   *   `frame.elementBound`, OR when the AABB overlap covers >= 50% of
   *   `element.elementBound` area (zero-area lines/connectors use strict
   *   interior center-point containment only).
   */
  isElementContainedInFrame(
    frame: FrameBlockModel,
    element: GfxModel,
  ): boolean {
    if (this._isAncestorOfFrame(element, frame)) return false;
    const frameBound = frame.elementBound;
    if (frameBound.w <= 0 || frameBound.h <= 0) return false;

    const elBound = element.elementBound;
    const [cx, cy] = elBound.center;
    if (
      cx > frameBound.x &&
      cx < frameBound.maxX &&
      cy > frameBound.y &&
      cy < frameBound.maxY
    ) {
      return true;
    }

    const elArea = elBound.w * elBound.h;
    if (elArea <= 0) return false;

    const overlapW = Math.max(
      0,
      Math.min(frameBound.maxX, elBound.maxX) -
        Math.max(frameBound.x, elBound.x),
    );
    const overlapH = Math.max(
      0,
      Math.min(frameBound.maxY, elBound.maxY) -
        Math.max(frameBound.y, elBound.y),
    );
    return (overlapW * overlapH) / elArea >= 0.5;
  }

  /**
   * Return all canvas elements geometrically contained in `frame` according to
   * the unified `isElementContainedInFrame` predicate.
   */
  getContainedElementsInFrame(frame: FrameBlockModel): GfxModel[] {
    const bound = Bound.deserialize(frame.xywh);
    return this.gfx.grid
      .search(bound, { strict: false })
      .filter((element) => this.isElementContainedInFrame(frame, element));
  }

  /**
   * Pick the winning target frame for a set of top-level elements based on
   * unified geometric containment (innermost frame first, then topmost visual layer).
   */
  getTargetFrameForElements(
    elements: GfxModel[],
    ignoreFrames: FrameBlockModel[] = [],
  ): FrameBlockModel | null {
    if (elements.length === 0) return null;
    const frames = this.frames.filter((frame) => !ignoreFrames.includes(frame));
    if (frames.length === 0) return null;

    const matching = frames.filter((frame) =>
      elements.every((el) => this.isElementContainedInFrame(frame, el)),
    );
    return this._pickWinningFrame(matching);
  }

  /**
   * Explicitly reconcile `frame.props.childElementIds` against spatially
   * contained elements where `frame` wins the nesting/z-order tiebreaker.
   */
  reconcileFrameMembership(frame: FrameBlockModel) {
    if (this.gfx.doc.readonly || frame.isLocked()) return;
    const allFrames = this.frames;
    const candidates = getTopElements(
      this.getContainedElementsInFrame(frame),
    ).filter((el) => {
      const competing = allFrames.filter((candidate) =>
        this.isElementContainedInFrame(candidate, el),
      );
      return this._pickWinningFrame(competing) === frame;
    });
    this.addElementsToFrame(frame, candidates);
  }

  /**
   * Canonical read-safe frame content resolver (never mutates Yjs).
   * Merges live explicit `childElementIds` with unowned spatially contained
   * elements where `frame` wins the nesting/z-order tiebreaker.
   */
  resolveFrameContents(
    frame: FrameBlockModel,
    options: ResolveFrameContentsOptions = {},
  ): GfxModel[] {
    const { recursive = false, ordered = false } = options;
    const direct: GfxModel[] = [];
    const seenDirect = new Set<string>([frame.id]);

    for (const id of frame.childIds) {
      if (seenDirect.has(id)) continue;
      const child = this.gfx.getElementById(id);
      if (
        !child ||
        !("elementBound" in child) ||
        this._isAncestorOfFrame(child, frame)
      ) {
        continue;
      }
      seenDirect.add(id);
      direct.push(child);
    }

    const allFrames = this.frames;
    const spatialCandidates = getTopElements(
      this.getContainedElementsInFrame(frame),
    );
    for (const candidate of spatialCandidates) {
      if (seenDirect.has(candidate.id)) continue;
      if (this.getParentFrame(candidate) !== null) continue;
      const competing = allFrames.filter((f) =>
        this.isElementContainedInFrame(f, candidate),
      );
      if (this._pickWinningFrame(competing) === frame) {
        seenDirect.add(candidate.id);
        direct.push(candidate);
      }
    }

    let resolved: GfxModel[];
    if (!recursive) {
      resolved = direct;
    } else {
      resolved = [];
      const visited = new Set<string>([frame.id]);
      const visit = (items: GfxModel[]) => {
        for (const item of items) {
          if (visited.has(item.id)) continue;
          visited.add(item.id);
          resolved.push(item);
          if (isFrameBlock(item)) {
            visit(
              this.resolveFrameContents(item, {
                recursive: false,
                ordered: false,
              }),
            );
          } else if (isGfxGroupCompatibleModel(item)) {
            visit(item.childElements);
          }
        }
      };
      visit(direct);
    }

    return ordered ? this._sortResolvedContents(resolved) : resolved;
  }

  /**
   * Get direct elements belonging to the frame via the canonical read-safe
   * `resolveFrameContents` contract.
   */
  getChildElementsInFrame(frame: FrameBlockModel): GfxModel[] {
    return this.resolveFrameContents(frame);
  }

  /**
   * Get all elements in the frame bound,
   * whatever the element already has another parent frame or not.
   */
  getElementsInFrameBound(frame: FrameBlockModel, fullyContained = true) {
    const bound = Bound.deserialize(frame.xywh);
    const elements: GfxModel[] = this.gfx.grid
      .search(bound, { strict: fullyContained })
      .filter((element) => element !== frame);

    return elements;
  }

  /**
   * Get the innermost, topmost-layer frame containing the given point.
   */
  getFrameFromPoint([x, y]: IVec, ignoreFrames: FrameBlockModel[] = []) {
    const matching = this.frames.filter(
      (frame) => frame.includesPoint(x, y, {}) && !ignoreFrames.includes(frame),
    );
    return this._pickWinningFrame(matching);
  }

  getParentFrame(element: GfxModel) {
    const container = element.group;
    return container && isFrameBlock(container) ? container : null;
  }

  /**
   * Assign monotonic `presentationIndex` keys to every frame missing one
   * (appending after the last existing `presentationIndex`) and repair any
   * colliding keys while preserving canonical `framePresentationComparator`
   * order inside a single Yjs transaction.
   */
  refreshLegacyFrameOrder() {
    if (this.gfx.doc.readonly) return;
    const frames = this.frames;
    if (frames.length === 0) return;

    const needsNormalization = frames.some((frame, index) => {
      const key = frame.props.presentationIndex;
      if (!key) return true;
      const prev =
        index > 0 ? frames[index - 1]?.props.presentationIndex : null;
      return Boolean(prev && key <= prev);
    });
    if (!needsNormalization) return;

    this.gfx.doc.transact(() => {
      let prevKey: string | null = null;
      for (let index = 0; index < frames.length; index++) {
        const frame = frames[index];
        const currentKey = frame.props.presentationIndex;
        if (currentKey && (prevKey === null || currentKey > prevKey)) {
          prevKey = currentKey;
          continue;
        }
        // Look ahead for the next strictly greater existing key so repairing
        // a duplicate key stays in place without shifting subsequent frames.
        let nextKey: string | null = null;
        for (
          let lookahead = index + 1;
          lookahead < frames.length;
          lookahead++
        ) {
          const candidate = frames[lookahead]?.props.presentationIndex;
          if (candidate && (prevKey === null || candidate > prevKey)) {
            nextKey = candidate;
            break;
          }
        }
        const assigned = generateKeyBetweenV2(prevKey, nextKey);
        frame.props.presentationIndex = assigned;
        prevKey = assigned;
      }
    });
  }

  removeAllChildrenFromFrame(frame: FrameBlockModel) {
    if (this.gfx.doc.readonly) return;
    this.gfx.doc.transact(() => {
      frame.props.childElementIds = {};
    });
  }

  private _isProtectedMermaidFrameChild(
    parentFrame: FrameBlockModel,
    element: GfxModel,
  ) {
    const role = String(
      (element as { yMap?: { get?: (key: string) => unknown } }).yMap?.get?.(
        "mermaidRole",
      ) ?? "",
    );
    return (
      Boolean(this._getMermaidFlowchartOwner(parentFrame)) &&
      (role === "mermaid-flowchart-node" ||
        role === "mermaid-flowchart-edge" ||
        role === "mermaid-flowchart-subgraph")
    );
  }

  removeFromParentFrame(element: GfxModel) {
    if (this.gfx.doc.readonly) return;
    const parentFrame = this.getParentFrame(element);
    if (
      parentFrame &&
      this._isProtectedMermaidFrameChild(parentFrame, element)
    ) {
      return;
    }
    // oxlint-disable-next-line unicorn/prefer-dom-node-remove
    parentFrame?.removeChild(element);
  }

  /**
   * Synchronizes every `deckRole === "slide-number"` text element across all
   * visible (non-hidden) frames in canonical presentation order, preserving
   * existing token patterns (`1`, `1 / 10`, `1 of 10`, `1 von 10`, `1 sur 10`,
   * `1 de 10`, prefixes/suffixes) and skipping protected/custom non-numeric prose.
   *
   * Safe to invoke inside or outside an active transaction; skips writes when
   * all numbers are already synchronized.
   */
  static syncSlideNumberElements(
    store: Store,
    providedFrames?: readonly FrameBlockModel[],
    options?: {
      readonly excludeFrameIds?: ReadonlySet<string>;
      readonly resolveFrameElements?: (
        frame: FrameBlockModel,
      ) => readonly GfxModel[];
    },
  ): number {
    if (store.readonly) return 0;
    const excludeFrameIds = options?.excludeFrameIds;
    const rawFrames = providedFrames
      ? [...providedFrames]
      : store
          .getBlocksByFlavour("myoxus:frame")
          .map((entry) => entry.model as FrameBlockModel);
    const frames = rawFrames
      .filter((frame) => !excludeFrameIds?.has(frame.id))
      .sort(EdgelessFrameManager.framePresentationComparator);
    if (frames.length === 0) return 0;
    const visibleFrames = frames.filter((frame) => frame.props.hidden !== true);
    const visibleIndexByFrameId = new Map<string, number>();
    for (let idx = 0; idx < visibleFrames.length; idx++) {
      visibleIndexByFrameId.set(visibleFrames[idx].id, idx + 1);
    }

    const surface = store.getModelsByFlavour("myoxus:surface")[0] as
      SurfaceBlockModel | undefined;
    const total = visibleFrames.length;
    const updates: Array<() => void> = [];
    let dominantPattern = "";

    const collectFrameSlideNumberTargets = (frame: FrameBlockModel) => {
      const candidateIds: string[] = [];
      const visited = new Set<string>([frame.id]);
      const enqueueId = (id: string) => {
        if (!id || visited.has(id)) return;
        visited.add(id);
        candidateIds.push(id);
      };

      const walkElementId = (id: string) => {
        if (!id || visited.has(id)) return;
        const candidateBlock = store.getBlock(id)?.model;
        if (candidateBlock?.flavour === "myoxus:frame") {
          visited.add(id);
          return;
        }
        enqueueId(id);
        const surfaceEl = surface?.getElementById?.(id) as
          | {
              type?: string;
              childIds?: readonly string[];
              children?: Y.Map<boolean> | Record<string, boolean>;
            }
          | undefined;
        if (surfaceEl?.type === "group") {
          if (
            Array.isArray(surfaceEl.childIds) &&
            surfaceEl.childIds.length > 0
          ) {
            for (const nestedId of surfaceEl.childIds) {
              walkElementId(nestedId);
            }
          } else if (surfaceEl.children instanceof Y.Map) {
            surfaceEl.children.forEach((flag, nestedId) => {
              if (flag) walkElementId(nestedId);
            });
          } else if (
            surfaceEl.children &&
            typeof surfaceEl.children === "object"
          ) {
            for (const [nestedId, flag] of Object.entries(surfaceEl.children)) {
              if (flag) walkElementId(nestedId);
            }
          }
        }
      };

      for (const childId of frame.childIds) {
        walkElementId(childId);
      }
      if (options?.resolveFrameElements) {
        for (const el of options.resolveFrameElements(frame)) {
          walkElementId(el.id);
        }
      }

      const targets: unknown[] = [];
      for (const childId of candidateIds) {
        const block = store.getBlock(childId)?.model as
          | (BlockModel & {
              props?: { deckRole?: unknown; text?: unknown };
              children?: BlockModel[];
            })
          | undefined;
        if (block) {
          if (block.props?.deckRole === "slide-number") {
            const firstRichChild = block.children?.find((child) => {
              const p = (child as { props?: { text?: unknown } }).props;
              return p && p.text !== undefined;
            }) as { props?: { text?: unknown } } | undefined;
            const targetText = firstRichChild?.props?.text ?? block.props?.text;
            if (targetText) targets.push(targetText);
          }
          continue;
        }
        const element = surface?.getElementById?.(childId) as
          | {
              type?: string;
              deckRole?: unknown;
              text?: unknown;
              yMap?: { get?: (key: string) => unknown };
            }
          | undefined;
        if (!element) continue;
        const elRole = element.deckRole ?? element.yMap?.get?.("deckRole");
        if (elRole !== "slide-number") continue;
        const targetText = element.text ?? element.yMap?.get?.("text");
        if (targetText) targets.push(targetText);
      }
      return targets;
    };

    const frameTargets = frames.map((frame) => {
      const targets = collectFrameSlideNumberTargets(frame);
      if (!dominantPattern && visibleIndexByFrameId.has(frame.id)) {
        for (const targetText of targets) {
          const current = textPropToString(targetText).trim();
          if (current.length > 0) {
            dominantPattern = current;
            break;
          }
        }
      }
      return { frame, targets };
    });

    for (const { frame, targets } of frameTargets) {
      const slideNumber = visibleIndexByFrameId.get(frame.id) ?? null;
      for (const targetText of targets) {
        const current = textPropToString(targetText);
        const next =
          slideNumber === null
            ? ""
            : formatSlideNumberValue(
                current.trim().length > 0 ? current : dominantPattern,
                slideNumber,
                total,
              );
        if (current !== next) {
          updates.push(() => {
            replaceTextValue(targetText, next);
          });
        }
      }
    }

    if (updates.length === 0) return 0;
    store.transact(() => {
      for (const apply of updates) {
        apply();
      }
    });
    return updates.length;
  }

  /** Synchronizes all visible `deckRole === "slide-number"` elements in this document. */
  syncSlideNumberElements(): number {
    return EdgelessFrameManager.syncSlideNumberElements(
      this.gfx.doc,
      this.frames,
      {
        resolveFrameElements: (frame) =>
          this.resolveFrameContents(frame, { recursive: false }),
      },
    );
  }

  override unmounted(): void {
    this._disposed = true;
    this._disposable.dispose();
  }
}

function areSetsEqual<T>(setA: Set<T>, setB: Set<T>) {
  if (setA.size !== setB.size) return false;
  for (const a of setA) if (!setB.has(a)) return false;
  return true;
}

export function isFrameBlock(element: unknown): element is FrameBlockModel {
  return !!element && (element as BlockModel).flavour === "myoxus:frame";
}
