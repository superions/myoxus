import {
  GfxCompatible,
  type GfxCompatibleProps,
  normalizeSlideTransition,
  type SlideTransition,
} from "../../../runtime/gfx/model/index";
import {
  BlockModel,
  BlockSchemaExtension,
  defineBlockSchema,
  type Text,
} from "../../../store/index";
import { z } from "zod";

import { type Color, ColorSchema, DefaultTheme } from "../../themes/index.js";
import {
  type GfxGroupChildProps,
  GfxGroupCompatibleBlockModel,
} from "../../utils/index.js";

export {
  DEFAULT_SLIDE_TRANSITION,
  normalizeSlideTransition,
  SLIDE_TRANSITION_DIRECTIONS,
  SLIDE_TRANSITION_TYPES,
  type SlideTransition,
  type SlideTransitionDirection,
  SlideTransitionDirectionSchema,
  SlideTransitionSchema,
  type SlideTransitionType,
  SlideTransitionTypeSchema,
} from "../../../runtime/gfx/model/index";

export type FrameBlockProps = {
  title: Text;
  background: Color;
  presentationIndex?: string;
  notes?: Text;
  hidden?: boolean;
  slideLayout?: string;
  transition?: SlideTransition;
  comments?: Record<string, boolean>;
} & GfxCompatibleProps &
  GfxGroupChildProps;

export const FrameZodSchema = z
  .object({
    background: ColorSchema,
  })
  .prefault({
    background: DefaultTheme.transparent,
  });

export const FrameBlockSchema = defineBlockSchema({
  flavour: "myoxus:frame",
  props: (internal): FrameBlockProps => ({
    title: internal.Text(),
    background: "transparent",
    xywh: `[0,0,100,100]`,
    index: "a0",
    childElementIds: Object.create(null),
    presentationIndex: undefined,
    notes: undefined,
    hidden: false,
    slideLayout: undefined,
    transition: undefined,
    lockedBySelf: false,
    deckRole: undefined,
    morphKey: undefined,
    comments: undefined,
  }),
  metadata: {
    version: 1,
    role: "content",
    parent: ["myoxus:surface"],
    children: [],
  },
  toModel: () => {
    return new FrameBlockModel();
  },
});

export const FrameBlockSchemaExtension = BlockSchemaExtension(FrameBlockSchema);

export class FrameBlockModel extends GfxGroupCompatibleBlockModel<FrameBlockProps>(
  GfxCompatible<FrameBlockProps>(BlockModel),
) {
  /** Safe normalized slide transition; omitted or invalid props fall back to undefined. */
  get normalizedTransition(): SlideTransition | undefined {
    return normalizeSlideTransition(this.props.transition);
  }
}
