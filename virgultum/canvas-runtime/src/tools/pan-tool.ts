import { Signal } from "@preact/signals-core";
import { DefaultTool } from "@virgultum/canvas-runtime/surface";
import { on } from "@virgultum/core/utils";
import type { PointerEventState } from "@virgultum/core/runtime";
import {
  BaseTool,
  MouseButton,
  type ToolOptions,
} from "@virgultum/core/runtime/gfx";
import { cameraPan } from "../tool/panning-utils";

interface RestorablePresentToolOptions {
  mode?: string; // 'fit' | 'fill', simplified to string for local use
  restoredAfterPan?: boolean;
}

export type PanToolOption = {
  panning: boolean;
  /** Tool name that initiated a temporary pan so chrome can stay mounted. */
  returnToTool?: string;
};

/**
 * True when the active tool is Presentation mode (`frameNavigator`) or a
 * temporary pan gesture initiated from Presentation mode.
 */
export function isPresentationToolOption(
  option:
    { toolType?: { toolName?: string }; options?: unknown } | null | undefined,
): boolean {
  const toolName = option?.toolType?.toolName;
  if (toolName === "frameNavigator") return true;
  if (toolName === PanTool.toolName) {
    return (
      (option?.options as PanToolOption | undefined)?.returnToTool ===
      "frameNavigator"
    );
  }
  return false;
}

export class PanTool extends BaseTool<PanToolOption> {
  static override toolName = "pan";

  private readonly pan = cameraPan(this.gfx.viewport);

  private _restoreAfterTemporaryPan: (() => void) | null = null;
  private _disposeTemporaryPanListeners: (() => void) | null = null;

  readonly panning$ = new Signal<boolean>(false);

  private _clearTemporaryPan(): void {
    this._restoreAfterTemporaryPan = null;
    const dispose = this._disposeTemporaryPanListeners;
    this._disposeTemporaryPanListeners = null;
    dispose?.();
  }

  override get allowDragWithRightButton(): boolean {
    return true;
  }

  override dragEnd(_: PointerEventState): void {
    this.pan.end();
    this.panning$.value = false;
    const restore = this._restoreAfterTemporaryPan;
    this._clearTemporaryPan();
    restore?.();
  }

  override dragMove(e: PointerEventState): void {
    this.pan.move(e.x, e.y);
  }

  override dragStart(e: PointerEventState): void {
    this.pan.start(e.x, e.y);
    this.panning$.value = true;
  }

  flushPendingPan(): void {
    this.pan.end();
    this.panning$.value = false;
  }

  override deactivate(): void {
    this.pan.cancel();
    this.panning$.value = false;
    this._clearTemporaryPan();
  }

  override mounted(): void {
    this.addHook("pointerDown", (evt) => {
      const shouldPanWithMiddle = evt.raw.button === MouseButton.MIDDLE;

      if (!shouldPanWithMiddle) {
        return;
      }

      const currentTool = this.controller.currentToolOption$.peek();
      const { toolType, options: originalToolOptions } = currentTool;

      if (toolType?.toolName === PanTool.toolName) {
        return;
      }

      evt.raw.preventDefault();

      const selectionToRestore = this.gfx.selection.surfaceSelections.slice();

      const restoreToPrevious = () => {
        if (
          this.gfx.tool.currentTool$ &&
          this.gfx.tool.currentTool$.peek() !== this
        ) {
          return;
        }
        if (!toolType) {
          this.gfx.selection.set(selectionToRestore);
          return;
        }
        // restore to DefaultTool if previous tool is CopilotTool
        if (toolType.toolName === "copilot") {
          this.controller.setTool(DefaultTool);
          this.gfx.selection.set(selectionToRestore);
          return;
        }

        let finalOptions: ToolOptions<BaseTool<any>> | undefined =
          originalToolOptions;
        if (toolType.toolName === "frameNavigator") {
          // When restoring PresentTool (frameNavigator) after a temporary pan (e.g., via middle mouse button),
          // set 'restoredAfterPan' to true. This allows PresentTool to avoid an unwanted viewport reset
          // and maintain the panned position.
          const currentPresentOptions = originalToolOptions as
            RestorablePresentToolOptions | undefined;
          finalOptions = {
            ...currentPresentOptions,
            restoredAfterPan: true,
          } as RestorablePresentToolOptions;
        }
        this.controller.setTool(toolType, finalOptions);
        this.gfx.selection.set(selectionToRestore);
      };

      this._clearTemporaryPan();
      this.controller.setTool(PanTool, {
        panning: true,
        ...(toolType?.toolName ? { returnToTool: toolType.toolName } : {}),
      });
      this._restoreAfterTemporaryPan = restoreToPrevious;

      const finishTemporaryPan = (flush: boolean) => {
        if (flush) {
          this.pan.end();
        } else {
          this.pan.cancel();
        }
        this.panning$.value = false;
        const restore = this._restoreAfterTemporaryPan;
        this._clearTemporaryPan();
        restore?.();
      };

      const disposePointerUp = on(document, "pointerup", (upEvt) => {
        if (upEvt.button === MouseButton.MIDDLE) {
          finishTemporaryPan(true);
        }
      });
      const disposePointerCancel = on(document, "pointercancel", () => {
        finishTemporaryPan(false);
      });
      const onWindowBlur = () => {
        finishTemporaryPan(false);
      };
      window.addEventListener("blur", onWindowBlur);
      this._disposeTemporaryPanListeners = () => {
        disposePointerUp();
        disposePointerCancel();
        window.removeEventListener("blur", onWindowBlur);
      };

      return false;
    });
  }

  override unmounted(): void {
    this.pan.cancel();
    this.panning$.value = false;
    this._clearTemporaryPan();
  }
}
