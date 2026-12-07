// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  type ToolbarModuleConfig,
  blockCommentToolbarButton,
} from "@virgultum/core/services";

import {
  createBuildingBlockGroup,
  createClipboardGroup,
  createDeleteGroup,
  createLinkedDocConversionAction,
  createTemplateRepeatAction,
  createTemplateVariableAction,
  createTextProtectionAction,
} from "./document-actions";
import {
  createAlignmentAction,
  createConversionAction,
  createHighlightActionGroup,
  createInlineFormatGroup,
  edgelessFontFamilyAction,
  edgelessFontSizeAction,
  edgelessListStyleAction,
  eyebrowAction,
  highlightActionGroup,
  labelToneAction,
} from "./text-format-actions";

export {
  createHighlightActionGroup,
  edgelessFontFamilyAction,
  edgelessFontSizeAction,
  edgelessListStyleAction,
  eyebrowAction,
  highlightActionGroup,
  labelToneAction,
};

/** Declarative toolbar module for `myoxus:note` text and block selections. */
export const builtinToolbarConfig: ToolbarModuleConfig = {
  actions: [
    createConversionAction(),
    edgelessFontFamilyAction,
    edgelessFontSizeAction,
    edgelessListStyleAction,
    createAlignmentAction(),
    createInlineFormatGroup(),
    highlightActionGroup,
    labelToneAction,
    createTemplateVariableAction(),
    createTemplateRepeatAction(),
    createTextProtectionAction(),
    createBuildingBlockGroup(),
    createLinkedDocConversionAction(),
    {
      id: "g.comment",
      ...blockCommentToolbarButton,
    },
    createClipboardGroup(),
    createDeleteGroup(),
  ],
};
