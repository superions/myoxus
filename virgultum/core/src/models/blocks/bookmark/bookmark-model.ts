import {
  type GfxCommonBlockProps,
  GfxCompatible,
  type GfxElementGeometry,
} from "../../../runtime/gfx/model/index";
import {
  BlockModel,
  BlockSchemaExtension,
  defineBlockSchema,
} from "../../../store/index";

import type {
  BlockMeta,
  EmbedCardStyle,
  LinkPreviewData,
} from "../../utils/index.js";

export const BookmarkStyles = [
  "vertical",
  "horizontal",
  "list",
  "cube",
  "citation",
] as const satisfies EmbedCardStyle[];

export type BookmarkBlockProps = {
  style: (typeof BookmarkStyles)[number];
  url: string;
  caption: string | null;
  footnoteIdentifier: string | null;
  comments?: Record<string, boolean>;
} & LinkPreviewData &
  Omit<GfxCommonBlockProps, "scale"> &
  BlockMeta;

const defaultBookmarkProps: BookmarkBlockProps = {
  style: BookmarkStyles[1],
  url: "",
  caption: null,

  description: null,
  icon: null,
  image: null,
  title: null,

  index: "a0",
  xywh: "[0,0,0,0]",
  lockedBySelf: false,
  deckRole: undefined,
  morphKey: undefined,
  rotate: 0,
  "meta:createdAt": undefined,
  "meta:updatedAt": undefined,
  "meta:createdBy": undefined,
  "meta:updatedBy": undefined,

  footnoteIdentifier: null,
  comments: undefined,
};

export const BookmarkBlockSchema = defineBlockSchema({
  flavour: "myoxus:bookmark",
  props: (): BookmarkBlockProps => defaultBookmarkProps,
  metadata: {
    version: 1,
    role: "content",
    parent: [
      "myoxus:note",
      "myoxus:surface",
      "myoxus:edgeless-text",
      "myoxus:paragraph",
      "myoxus:list",
    ],
  },
  toModel: () => new BookmarkBlockModel(),
});

export const BookmarkBlockSchemaExtension =
  BlockSchemaExtension(BookmarkBlockSchema);

export class BookmarkBlockModel
  extends GfxCompatible<BookmarkBlockProps>(BlockModel)
  implements GfxElementGeometry {}
