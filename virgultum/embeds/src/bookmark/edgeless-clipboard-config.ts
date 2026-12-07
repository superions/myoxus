import { EdgelessClipboardConfig } from "@virgultum/canvas-runtime/surface";
import { type BlockSnapshot } from "@virgultum/core/store";

export class EdgelessClipboardBookmarkConfig extends EdgelessClipboardConfig {
  static override readonly key = "myoxus:bookmark";

  override createBlock(bookmark: BlockSnapshot): string | null {
    if (!this.surface) return null;

    const {
      xywh,
      style,
      url,
      caption,
      description,
      icon,
      image,
      title,
      deckRole,
      morphKey,
    } = bookmark.props;

    const bookmarkId = this.crud.addBlock(
      "myoxus:bookmark",
      {
        xywh,
        style,
        url,
        caption,
        description,
        icon,
        image,
        title,
        ...(deckRole !== undefined ? { deckRole } : {}),
        ...(morphKey !== undefined ? { morphKey } : {}),
      },
      this.surface.model.id,
    );
    return bookmarkId;
  }
}
