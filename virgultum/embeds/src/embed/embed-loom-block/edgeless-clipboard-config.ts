import { EdgelessClipboardConfig } from "@virgultum/canvas-runtime/surface";
import { type BlockSnapshot } from "@virgultum/core/store";

export class EdgelessClipboardEmbedLoomConfig extends EdgelessClipboardConfig {
  static override readonly key = "myoxus:embed-loom";

  override createBlock(loomEmbed: BlockSnapshot): string | null {
    if (!this.surface) return null;
    const {
      xywh,
      style,
      url,
      caption,
      videoId,
      image,
      title,
      description,
      deckRole,
      morphKey,
    } = loomEmbed.props;

    const embedLoomId = this.crud.addBlock(
      "myoxus:embed-loom",
      {
        xywh,
        style,
        url,
        caption,
        videoId,
        image,
        title,
        description,
        ...(deckRole !== undefined ? { deckRole } : {}),
        ...(morphKey !== undefined ? { morphKey } : {}),
      },
      this.surface.model.id,
    );
    return embedLoomId;
  }
}
