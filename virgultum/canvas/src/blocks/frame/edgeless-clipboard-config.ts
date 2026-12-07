import {
  type ClipboardConfigCreationContext,
  EdgelessClipboardConfig,
} from "@virgultum/canvas-runtime/surface";
import { type BlockSnapshot, fromJSON } from "@virgultum/core/store";

export class EdgelessClipboardFrameConfig extends EdgelessClipboardConfig {
  static override readonly key = "myoxus:frame";

  override createBlock(
    frame: BlockSnapshot,
    context: ClipboardConfigCreationContext,
  ): string | null {
    if (!this.surface) return null;

    const { oldToNewIdMap, newPresentationIndexes } = context;
    const {
      xywh,
      title,
      background,
      childElementIds,
      notes,
      hidden,
      slideLayout,
      transition,
      deckRole,
      morphKey,
    } = frame.props;

    const newChildElementIds: Record<string, boolean> = {};

    if (typeof childElementIds === "object" && childElementIds !== null) {
      Object.keys(childElementIds).forEach((oldId) => {
        const newId = oldToNewIdMap.get(oldId);
        if (newId) {
          newChildElementIds[newId] = true;
        }
      });
    }

    const frameId = this.crud.addBlock(
      "myoxus:frame",
      {
        xywh,
        background,
        title: fromJSON(title),
        childElementIds: newChildElementIds,
        presentationIndex: newPresentationIndexes.get(frame.id),
        ...(notes !== undefined ? { notes: fromJSON(notes) } : {}),
        ...(typeof hidden === "boolean" ? { hidden } : {}),
        ...(typeof slideLayout === "string" ? { slideLayout } : {}),
        ...(transition !== undefined ? { transition } : {}),
        ...(deckRole !== undefined ? { deckRole } : {}),
        ...(morphKey !== undefined ? { morphKey } : {}),
      },
      this.surface.model.id,
    );
    return frameId;
  }
}
