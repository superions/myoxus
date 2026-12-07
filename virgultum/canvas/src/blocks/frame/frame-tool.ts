import {
  DefaultTool,
  OverlayIdentifier,
} from "@virgultum/canvas-runtime/surface";
import {
  Bound,
  type IPoint,
  type IVec,
  Vec,
} from "@virgultum/core/primitives/gfx";
import type { FrameBlockModel } from "@virgultum/core/models";
import { EditPropsStore, TelemetryProvider } from "@virgultum/core/services";
import type { PointerEventState } from "@virgultum/core/runtime";
import { BaseTool, getTopElements } from "@virgultum/core/runtime/gfx";
import { Text } from "@virgultum/core/store";
import * as Y from "yjs";

import {
  EdgelessFrameManagerIdentifier,
  type FrameOverlay,
} from "./frame-manager";

export class FrameTool extends BaseTool {
  static override toolName = "frame";

  private _frame: FrameBlockModel | null = null;

  private _startPoint: IVec | null = null;

  get frameManager() {
    return this.std.get(EdgelessFrameManagerIdentifier);
  }

  get frameOverlay() {
    return this.std.get(OverlayIdentifier("frame")) as FrameOverlay;
  }

  private _toModelCoord(p: IPoint): IVec {
    return this.gfx.viewport.toModelCoord(p.x, p.y);
  }

  private _cleanupActiveDrag(): void {
    if (this._frame) {
      this._frame.pop("xywh");
      this._frame = null;
    }
    this._startPoint = null;
    this.frameOverlay.clear();
  }

  override deactivate(): void {
    this._cleanupActiveDrag();
  }

  override unmounted(): void {
    this._cleanupActiveDrag();
  }

  override dragEnd(): void {
    if (this._frame) {
      const frame = this._frame;
      this._frame = null;
      this._startPoint = null;
      frame.pop("xywh");
      this.gfx.tool.setTool(DefaultTool);
      this.gfx.selection.set({
        elements: [frame.id],
        editing: false,
      });

      this.frameManager.addElementsToFrame(
        frame,
        getTopElements(this.frameManager.getContainedElementsInFrame(frame)),
      );

      // Reconcile parent-frame containment once at final bounds instead of
      // letting the 8px dragStart microtask prematurely nest the new frame.
      const parentFrame = this.frameManager.getTargetFrameForElements(
        [frame],
        [frame],
      );
      if (parentFrame && !frame.containsBound(parentFrame.elementBound)) {
        this.frameManager.addElementsToFrame(parentFrame, [frame]);
      }
      this.frameManager.syncSlideNumberElements();
      this.doc.captureSync();
    }

    this._frame = null;
    this._startPoint = null;
    this.frameOverlay.clear();
  }

  override dragMove(e: PointerEventState): void {
    if (this.doc.readonly || !this._startPoint) return;

    const currentPoint = this._toModelCoord(e.point);
    if (Vec.dist(this._startPoint, currentPoint) < 8 && !this._frame) return;

    if (!this._frame) {
      const frames = this.gfx.layer.blocks.filter(
        (block) => block.flavour === "myoxus:frame",
      ) as FrameBlockModel[];

      const props = this.std
        .get(EditPropsStore)
        .applyLastProps("myoxus:frame", {
          title: new Text(new Y.Text(`Frame ${frames.length + 1}`)),
          xywh: Bound.fromPoints([this._startPoint, currentPoint]).serialize(),
          index: this.gfx.layer.generateIndex(true),
          presentationIndex: this.frameManager.generatePresentationIndex(),
        });

      const resumeAutoAttach = this.frameManager.suspendAutoFrameAttachment();
      let id: string;
      try {
        id = this.doc.addBlock("myoxus:frame", props, this.gfx.surface);
      } finally {
        resumeAutoAttach();
      }

      this.std.getOptional(TelemetryProvider)?.track("CanvasElementAdded", {
        control: "canvas:draw",
        page: "whiteboard editor",
        module: "toolbar",
        segment: "toolbar",
        type: "frame",
      });
      this._frame = this.gfx.getElementById(id) as FrameBlockModel;
      this._frame.stash("xywh");
      return;
    }

    this.gfx.doc.updateBlock(this._frame, {
      xywh: Bound.fromPoints([this._startPoint, currentPoint]).serialize(),
    });

    this.frameOverlay.highlight(this._frame, true);
  }

  override dragStart(e: PointerEventState): void {
    if (this.doc.readonly) return;
    this.doc.captureSync();
    const { point } = e;
    this._startPoint = this._toModelCoord(point);
  }
}
