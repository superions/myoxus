// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { TextDocMarkupViewMode } from "@myoxus/core/modules/text-doc/api";
import type {
  TextDocInlineObject,
  TextDocSession,
  TextDocTableBlock,
} from "@virgultum/content/text-doc";
import { createElement, type ReactNode } from "react";

import { TextDocControlView } from "./control-view";
import { TextDocEquationAnchor } from "./equation-anchor";
import { TextDocFieldView } from "./field-view";
import { TextDocImageView } from "./image-view";
import { TextDocNoteRefView } from "./note-ref-view";
import { TextDocPreservedGraphicView } from "./preserved-graphic-view";
import { TextDocTableView } from "./table-view";
import { TextDocTextboxView } from "./textbox-view";

export interface TextDocTableViewProps {
  readonly session: TextDocSession;
  readonly storyId: string;
  readonly block: TextDocTableBlock;
  readonly readonly: boolean;
  readonly markupMode?: TextDocMarkupViewMode;
  readonly showFormattingMarks?: boolean;
  readonly onActivateStory?: (storyId: string) => void;
  readonly renderStory?: (
    storyId: string,
    options?: { readonly compact?: boolean; readonly readonly?: boolean },
  ) => ReactNode;
}

export interface TextDocInlineObjectViewProps {
  readonly session: TextDocSession;
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
  readonly objId: string;
  readonly objectData: TextDocInlineObject;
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
  TextDocControlView,
  TextDocEquationAnchor,
  TextDocFieldView,
  TextDocImageView,
  TextDocNoteRefView,
  TextDocPreservedGraphicView,
  TextDocTableView,
  TextDocTextboxView,
};

/**
 * Dispatch an inline object embed (`{ objId }` in `Y.Text`) to its disjoint
 * Wave 3 node renderer module so Wave 3 checkpoints replace only their own file.
 */
export function renderTextDocInlineObject(
  props: TextDocInlineObjectViewProps,
): ReactNode {
  const { objectData } = props;
  switch (objectData.type) {
    case "image":
      return createElement(TextDocImageView, props);
    case "noteRef":
      return createElement(TextDocNoteRefView, props);
    case "field":
    case "fieldStart":
    case "fieldEnd":
    case "bookmarkStart":
    case "bookmarkEnd":
      return createElement(TextDocFieldView, props);
    case "equation":
      return createElement(TextDocEquationAnchor, props);
    case "shape":
      if (
        objectData.kind === "freeform" &&
        !(typeof objectData.storyId === "string" && objectData.storyId)
      ) {
        return createElement(TextDocPreservedGraphicView, props);
      }
      return createElement(TextDocTextboxView, props);
    case "controlStart":
    case "controlEnd":
      return createElement(TextDocControlView, props);
    case "commentStart":
    case "commentEnd":
    case "permStart":
    case "permEnd":
      return createElement("span", {
        className: "text-doc-inline-marker",
        contentEditable: false,
        "data-word-obj-id": props.objId,
        "data-word-obj-type": objectData.type,
      });
    case "positionalTab":
      return createElement(
        "span",
        {
          className: "text-doc-positional-tab",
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
      return createElement(TextDocPreservedGraphicView, props);
  }
}
