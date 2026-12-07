import { ListBlockModel } from "@virgultum/core/models";
import { focusTextModel } from "../../../rich-text/index";
import {
  getNextContinuousNumberedLists,
  matchModels,
} from "@virgultum/core/utils";
import type { Command, EditorHost } from "@virgultum/core/runtime";

import { canDedentListCommand, dedentListCommand } from "./dedent-list";
import { correctNumberedListsOrderToPrev } from "./utils";

export const splitListCommand: Command<{
  blockId: string;
  inlineIndex: number;
}> = (ctx, next) => {
  const { blockId, inlineIndex, std } = ctx;
  const host = std.host as EditorHost;
  const doc = host.store;

  const model = doc.getBlock(blockId)?.model;
  if (doc.readonly || (model && doc.hasFixedText(model))) return;
  if (!model || !matchModels(model, [ListBlockModel])) {
    console.error(`block ${blockId} is not a list block`);
    return;
  }
  const parent = doc.getParent(model);
  if (!parent) {
    console.error(`block ${blockId} has no parent`);
    return;
  }
  const modelIndex = parent.children.indexOf(model);
  if (modelIndex === -1) {
    console.error(`block ${blockId} is not a child of its parent`);
    return;
  }

  doc.captureSync();

  if (model.props.text.length === 0) {
    /**
     * case 1: target is top most, convert the list into a paragraph
     *
     * before:
     * - aaa
     * - | <- split here
     *   - bbb
     *
     * after:
     * - aaa
     * |
     *   - bbb
     */
    if (parent.role === "hub") {
      const id = doc.addBlock(
        "myoxus:paragraph",
        { repeat: model.props.repeat },
        parent,
        modelIndex,
      );
      const paragraph = doc.getBlock(id);
      if (!paragraph) return;
      doc.deleteBlock(model, {
        bringChildrenTo: paragraph.model,
      });

      // reset next continuous numbered list's order
      const nextContinuousNumberedLists = getNextContinuousNumberedLists(
        doc,
        paragraph.model,
      );
      let base = 1;
      nextContinuousNumberedLists.forEach((list) => {
        doc.transact(() => {
          list.props.order = base;
        });
        base += 1;
      });

      host.updateComplete
        .then(() => {
          focusTextModel(std, id);
        })
        .catch(console.error);

      next();
      return;
    }

    /**
     * case 2: not top most, unindent the list
     *
     * before:
     * - aaa
     *   - bbb
     *   - | <- split here
     *   - ccc
     *
     * after:
     * - aaa
     *   - bbb
     * - |
     *   - ccc
     */
    if (parent.role === "content") {
      host.command
        .chain()
        .pipe(canDedentListCommand, {
          blockId,
          inlineIndex: 0,
        })
        .pipe(dedentListCommand)
        .run();

      next();
      return;
    }

    return;
  }

  // A split retains repeat metadata on the original unit only. Copying the
  // binding onto the new sibling would silently create another prototype.
  let newListId: string | null = null;

  if (model.children.length > 0 && !model.props.collapsed) {
    const afterText = model.props.text.split(inlineIndex);
    if (inlineIndex === 0) {
      /**
       * case 3: list has children (list not collapsed), split the list at the start of line
       *
       * before:
       * - |aaa <- split here
       *   - bbb
       *
       * after:
       * -
       * - |aaa
       *   - bbb
       */
      newListId = doc.addBlock(
        "myoxus:list",
        {
          type: model.props.type,
          text: afterText,
          bulletStyle: model.props.bulletStyle,
          order:
            model.props.type === "numbered" && model.props.order !== null
              ? model.props.order + 1
              : null,
        },
        parent,
        modelIndex + 1,
      );
      const newList = doc.getBlock(newListId)?.model;
      if (!newList) return;
      // move children to new list
      doc.moveBlocks(model.children, newList);

      if (model.props.type === "numbered" && model.props.order !== null) {
        const nextContinuousNumberedLists = getNextContinuousNumberedLists(
          doc,
          newListId,
        );
        let base = model.props.order + 2;
        nextContinuousNumberedLists.forEach((list) => {
          doc.transact(() => {
            list.props.order = base;
          });
          base += 1;
        });
      }
    } else {
      /**
       * case 4: list has children (list not collapsed), split the list not at the start of line
       *
       * before:
       * - aa|a <- split here
       *   - bbb
       *
       * after:
       * - aa
       *   - |a
       *   - bbb
       */
      newListId = doc.addBlock(
        "myoxus:list",
        {
          type: model.props.type,
          text: afterText,
          bulletStyle: model.props.bulletStyle,
          order: model.props.type === "numbered" ? 1 : null,
        },
        model,
        0,
      );

      if (model.props.type === "numbered") {
        const nextContinuousNumberedLists = getNextContinuousNumberedLists(
          doc,
          newListId,
        );
        let base = 2;
        nextContinuousNumberedLists.forEach((list) => {
          doc.transact(() => {
            list.props.order = base;
          });
          base += 1;
        });
      }
    }
  } else {
    /**
     * case 5: list has children (list collapsed)
     *
     * before:
     * - aa|a <- split here
     *   - bbb
     *
     * after:
     * - aa
     *   - bbb
     * - |a
     *
     *
     * case 6: list does not have children
     *
     * before:
     * - aa|a <- split here
     * - bbb
     *
     * after:
     * - aa
     * - |a
     * - bbb
     */
    const afterText = model.props.text.split(inlineIndex);
    newListId = doc.addBlock(
      "myoxus:list",
      {
        type: model.props.type,
        text: afterText,
        bulletStyle: model.props.bulletStyle,
        order: null,
      },
      parent,
      modelIndex + 1,
    );
    correctNumberedListsOrderToPrev(doc, newListId);
  }

  if (newListId) {
    host.updateComplete
      .then(() => {
        focusTextModel(std, newListId);
      })
      .catch(console.error);

    next();
    return;
  }
};
