import { OverlayIdentifier } from "@virgultum/canvas-runtime/surface";
import { FrameBlockModel } from "@virgultum/core/models";
import {
  type DragExtensionInitializeContext,
  getTopElements,
  getGfxManagedOwner,
  GfxExtensionIdentifier,
  InteractivityExtension,
} from "@virgultum/core/runtime/gfx";

import {
  type EdgelessFrameManager,
  type FrameOverlay,
  isFrameBlock,
} from "./frame-manager";

export class FrameHighlightManager extends InteractivityExtension {
  static override key = "frame-highlight-manager";

  get frameMgr() {
    return this.std.getOptional(
      GfxExtensionIdentifier("frame-manager"),
    ) as EdgelessFrameManager;
  }

  get frameHighlightOverlay() {
    return this.std.getOptional(OverlayIdentifier("frame")) as FrameOverlay;
  }

  override mounted() {
    this.action.onDragInitialize((_: DragExtensionInitializeContext) => {
      if (!this.frameMgr || !this.frameHighlightOverlay) {
        return {};
      }

      let hoveredFrame: FrameBlockModel | null = null;
      const { frameMgr, frameHighlightOverlay } = this;
      let draggedFrames: FrameBlockModel[] = [];

      return {
        onDragStart(context) {
          draggedFrames = context.elements
            .map((elem) => elem.model)
            .filter((model) => isFrameBlock(model));
        },
        onDragMove(context) {
          const { dragLastPos } = context;
          const topElements = getTopElements(
            context.elements.map(
              (elem) => getGfxManagedOwner(elem.model) ?? elem.model,
            ),
          );
          const hasDraggedBounds = topElements.some(
            (elem) => elem.elementBound.w > 0 || elem.elementBound.h > 0,
          );

          hoveredFrame = hasDraggedBounds
            ? frameMgr.getTargetFrameForElements(topElements, draggedFrames)
            : frameMgr.getFrameFromPoint(
                [dragLastPos.x, dragLastPos.y],
                draggedFrames,
              );

          if (hoveredFrame && !hoveredFrame.isLocked()) {
            frameHighlightOverlay.highlight(hoveredFrame);
          } else {
            frameHighlightOverlay.clear();
          }
        },
        onDragEnd(context) {
          if (context.cancelled) {
            frameHighlightOverlay.clear();
            return;
          }
          const topElements = getTopElements(
            context.elements.map(
              (elem) => getGfxManagedOwner(elem.model) ?? elem.model,
            ),
          );
          const hasDraggedBounds = topElements.some(
            (elem) => elem.elementBound.w > 0 || elem.elementBound.h > 0,
          );
          const targetFrame = hasDraggedBounds
            ? frameMgr.getTargetFrameForElements(topElements, draggedFrames)
            : hoveredFrame;

          if (targetFrame) {
            frameMgr.addElementsToFrame(targetFrame, topElements);
          } else {
            topElements.forEach((elem) => frameMgr.removeFromParentFrame(elem));
          }

          frameHighlightOverlay.clear();
        },
      };
    });

    this.event.on("pointermove", (context) => {
      const [x, y] = this.gfx.viewport.toModelCoord(
        context.event.x,
        context.event.y,
      );
      const target = this.gfx.getElementByPoint(x, y);

      if (
        target instanceof FrameBlockModel &&
        target.externalBound?.isPointInBound([x, y])
      ) {
        this.frameHighlightOverlay.highlight(target);
      } else {
        this.frameHighlightOverlay.clear();
      }
    });
  }
}
