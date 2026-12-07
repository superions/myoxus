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

import type { TextAlign } from "../../consts";
import type { BlockMeta } from "../../utils/types.js";
import { ImageBlockTransformer } from "./image-transformer.js";

export type ImageBlockProps = {
  caption?: string;
  sourceId?: string;
  width?: number;
  height?: number;
  rotate: number;
  size?: number;
  comments?: Record<string, boolean>;
  textAlign?: TextAlign;
} & Omit<GfxCommonBlockProps, "scale"> &
  BlockMeta;

const defaultImageProps: ImageBlockProps = {
  caption: "",
  sourceId: "",
  width: 0,
  height: 0,
  index: "a0",
  xywh: "[0,0,0,0]",
  lockedBySelf: false,
  deckRole: undefined,
  morphKey: undefined,
  rotate: 0,
  size: -1,
  comments: undefined,
  textAlign: undefined,
  "meta:createdAt": undefined,
  "meta:createdBy": undefined,
  "meta:updatedAt": undefined,
  "meta:updatedBy": undefined,
};

export const ImageBlockSchema = defineBlockSchema({
  flavour: "myoxus:image",
  props: () => defaultImageProps,
  metadata: {
    version: 1,
    role: "content",
  },
  transformer: (transformerConfigs) =>
    new ImageBlockTransformer(transformerConfigs),
  toModel: () => new ImageBlockModel(),
});

export const ImageBlockSchemaExtension = BlockSchemaExtension(ImageBlockSchema);

export class ImageBlockModel
  extends GfxCompatible<ImageBlockProps>(BlockModel)
  implements GfxElementGeometry {}
