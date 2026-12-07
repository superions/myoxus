import {
  type GfxCommonBlockProps,
  GfxCompatible,
  type GfxElementGeometry,
} from "../../../../runtime/gfx/model/index";
import { BlockModel } from "../../../../store/index";

import { type EmbedCardStyle } from "../../../utils/index.js";

export const EmbedIframeStyles = ["figma"] as const satisfies EmbedCardStyle[];

export type EmbedIframeBlockProps = {
  url: string; // the original url that user input
  iframeUrl?: string; // the url that will be used to iframe src
  width?: number;
  height?: number;
  caption: string | null;
  title: string | null;
  description: string | null;
} & Omit<GfxCommonBlockProps, "rotate">;

export const defaultEmbedIframeProps: EmbedIframeBlockProps = {
  url: "",
  iframeUrl: "",
  width: undefined,
  height: undefined,
  caption: null,
  title: null,
  description: null,
  xywh: "[0,0,0,0]",
  index: "a0",
  lockedBySelf: false,
  deckRole: undefined,
  morphKey: undefined,
  scale: 1,
};

export class EmbedIframeBlockModel
  extends GfxCompatible<EmbedIframeBlockProps>(BlockModel)
  implements GfxElementGeometry {}
