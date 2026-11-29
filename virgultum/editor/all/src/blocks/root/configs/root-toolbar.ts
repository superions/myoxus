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
  eyebrowAction,
  highlightActionGroup,
  labelToneAction,
} from "./text-format-actions";

export {
  createHighlightActionGroup,
  eyebrowAction,
  highlightActionGroup,
  labelToneAction,
};

/** Declarative toolbar module for `myoxus:note` text and block selections. */
export const builtinToolbarConfig: ToolbarModuleConfig = {
  actions: [
    createConversionAction(),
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
