// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocMarkupViewMode } from "@myoxus/core/modules/word-doc/api";
import type {
  WordDocInlineObject,
  WordDocSession,
  WordDocTableBlock,
} from "@virgultum/content/word-doc";
import { createElement, type ReactNode } from "react";

import { WordDocControlView } from "./control-view";
import { WordDocEquationAnchor } from "./equation-anchor";
import { WordDocFieldView } from "./field-view";
import { WordDocImageView } from "./image-view";
import { WordDocNoteRefView } from "./note-ref-view";
import { WordDocPreservedGraphicView } from "./preserved-graphic-view";
import { WordDocTableView } from "./table-view";
import { WordDocTextboxView } from "./textbox-view";

export interface WordDocTableViewProps {
  readonly session: WordDocSession;
  readonly storyId: string;
  readonly block: WordDocTableBlock;
  readonly readonly: boolean;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly showFormattingMarks?: boolean;
  readonly onActivateStory?: (storyId: string) => void;
  readonly renderStory?: (
    storyId: string,
    options?: { readonly compact?: boolean; readonly readonly?: boolean },
  ) => ReactNode;
}

export interface WordDocInlineObjectViewProps {
  readonly session: WordDocSession;
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
  readonly objId: string;
  readonly objectData: WordDocInlineObject;
  readonly readonly: boolean;
  readonly selected?: boolean;
  /** Pure view-local field-code display toggle (never mutates Y.Doc). */
  readonly showFieldCodes?: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onSelectObject?: (objId: string) => void;
  readonly onNavigateNote?: (noteStoryId: string) => void;
  readonly renderStory?: (
    storyId: string,
    options?: { readonly compact?: boolean; readonly readonly?: boolean },
  ) => ReactNode;
}

export {
  WordDocControlView,
  WordDocEquationAnchor,
  WordDocFieldView,
  WordDocImageView,
  WordDocNoteRefView,
  WordDocPreservedGraphicView,
  WordDocTableView,
  WordDocTextboxView,
};

/**
 * Dispatch an inline object embed (`{ objId }` in `Y.Text`) to its disjoint
 * Wave 3 node renderer module so Wave 3 checkpoints replace only their own file.
 */
export function renderWordDocInlineObject(
  props: WordDocInlineObjectViewProps,
): ReactNode {
  const { objectData } = props;
  switch (objectData.type) {
    case "image":
      return createElement(WordDocImageView, props);
    case "noteRef":
      return createElement(WordDocNoteRefView, props);
    case "field":
    case "fieldStart":
    case "fieldEnd":
    case "bookmarkStart":
    case "bookmarkEnd":
      return createElement(WordDocFieldView, props);
    case "equation":
      return createElement(WordDocEquationAnchor, props);
    case "shape":
      if (
        objectData.kind === "freeform" &&
        !(typeof objectData.storyId === "string" && objectData.storyId)
      ) {
        return createElement(WordDocPreservedGraphicView, props);
      }
      return createElement(WordDocTextboxView, props);
    case "controlStart":
    case "controlEnd":
      return createElement(WordDocControlView, props);
    case "commentStart":
    case "commentEnd":
    case "permStart":
    case "permEnd":
      return createElement("span", {
        className: "word-doc-inline-marker",
        contentEditable: false,
        "data-word-obj-id": props.objId,
        "data-word-obj-type": objectData.type,
      });
    case "positionalTab":
      return createElement(
        "span",
        {
          className: "word-doc-positional-tab",
          contentEditable: false,
          "data-word-obj-id": props.objId,
        },
        "\t",
      );
    case "ruby": {
      const base = typeof objectData.base === "string" ? objectData.base : "";
      const rubyText =
        typeof objectData.ruby === "string" ? objectData.ruby : "";
      return createElement(
        "ruby",
        {
          contentEditable: false,
          "data-word-obj-id": props.objId,
          "data-word-obj-type": "ruby",
        },
        base,
        rubyText ? createElement("rt", null, rubyText) : null,
      );
    }
    case "graphic":
    case "group":
    case "opaque":
    default:
      return createElement(WordDocPreservedGraphicView, props);
  }
}
