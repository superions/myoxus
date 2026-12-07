import { AIChatBlockSchema } from "@myoxus/core/editor/ai/blocks";
import { EdgelessClipboardConfig } from "@virgultum/editor/blocks/surface";
import type { BlockSnapshot } from "@virgultum/editor/store";

export class EdgelessClipboardAIChatConfig extends EdgelessClipboardConfig {
  static override readonly key = AIChatBlockSchema.model.flavour;

  override createBlock(block: BlockSnapshot): null | string {
    if (!this.surface) return null;
    const {
      xywh,
      scale,
      messages,
      sessionId,
      rootDocId,
      rootWorkspaceId,
      deckRole,
      morphKey,
    } = block.props;
    const blockId = this.crud.addBlock(
      AIChatBlockSchema.model.flavour,
      {
        xywh,
        scale,
        messages,
        sessionId,
        rootDocId,
        rootWorkspaceId,
        ...(deckRole !== undefined ? { deckRole } : {}),
        ...(morphKey !== undefined ? { morphKey } : {}),
      },
      this.surface.model.id,
    );
    return blockId;
  }
}
