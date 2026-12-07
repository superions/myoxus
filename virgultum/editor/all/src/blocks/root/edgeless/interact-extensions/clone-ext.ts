import { isFrameBlock } from "@virgultum/canvas/blocks";
import { getCommonBoundWithRotation } from "@virgultum/core/primitives/gfx";
import {
  type GfxModel,
  InteractivityExtension,
} from "@virgultum/core/runtime/gfx";

import { createElementsFromClipboardDataCommand } from "../clipboard/command.js";
import {
  getSortedCloneElements,
  prepareCloneData,
} from "../utils/clone-utils.js";

export class AltCloneExtension extends InteractivityExtension {
  static override key = "alt-clone";

  override mounted(): void {
    this.action.onRequestElementsClone(async (context) => {
      const { elements: elementsToClone } = context;
      const expanded = getSortedCloneElements(elementsToClone, this.std);
      const snapshot = prepareCloneData(expanded, this.std, {
        stampFrameMorphKeys: expanded.some(isFrameBlock),
      });

      const bound = getCommonBoundWithRotation(expanded);
      const [_, { createdElementsPromise }] = this.std.command.exec(
        createElementsFromClipboardDataCommand,
        {
          elementsRawData: snapshot,
          pasteCenter: bound.center,
        },
      );

      if (!createdElementsPromise) return;
      const { canvasElements, blockModels } = await createdElementsPromise;

      return {
        elements: [...canvasElements, ...blockModels] as GfxModel[],
      };
    });
  }
}
