// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { MyoxusCodeToolbarWidget } from "@virgultum/editor/blocks/code";
import {
  editorMessage,
  EditorI18nProvider,
  presentToolbarActions,
  resolveEditorMessage,
  ToolbarContext,
} from "@virgultum/editor/shared/services";
import { BlockSelection, type EditorHost } from "@virgultum/editor/std";

import { continueInChat, reviewCodeActions } from "../../_common/code-actions";
import type { AIItemGroupConfig } from "../../conversation/types";
import { executeCopilotAction } from "../../engine/action-runner";
import { extractSelectedContent } from "../../engine/editor-context";
import { AIProvider } from "../../engine/runtime";
import type { CopilotActionSpec } from "../../engine/types";
import { aiToolbarActions } from "../toolbar-actions";

const CODE_SPECS: Record<
  (typeof reviewCodeActions)[number]["command"],
  CopilotActionSpec
> = {
  explainCode: {
    id: "explain-code",
    group: "review",
    scopes: ["selection"],
    label: "Explain this code",
    testId: "action-explain-code",
    icon: "ExplainIcon",
    actionKey: "explainCode",
    promptKey: "Explain this code",
    outputMode: "stream-text",
  },
  checkCodeErrors: {
    id: "check-code-error",
    group: "review",
    scopes: ["selection"],
    label: "Check code error",
    testId: "action-check-code-error",
    icon: "ExplainIcon",
    actionKey: "checkCodeErrors",
    promptKey: "Check code error",
    outputMode: "stream-text",
  },
};

export function buildAICodeItemGroups(): AIItemGroupConfig[] {
  return [
    {
      name: "review with ai",
      testId: "ai-code-review-group",
      items: reviewCodeActions.map((item) => ({
        name: item.name,
        testId: item.testId,
        iconName: item.iconName,
        handler: (host: EditorHost) => {
          executeCopilotAction(host, CODE_SPECS[item.command]);
        },
      })),
    },
    {
      name: "others",
      testId: "ai-code-others-group",
      items: [
        {
          name: continueInChat.name,
          testId: continueInChat.testId,
          iconName: continueInChat.iconName,
          handler: (host: EditorHost) => {
            void extractSelectedContent(host).then((context) => {
              AIProvider.slots.requestOpenWithChat.next({
                host,
                docId: host.store.id,
                autoSelect: true,
                context,
              });
            });
          },
        },
      ],
    },
  ];
}

export function setupCodeToolbarAIEntry(widget: MyoxusCodeToolbarWidget): void {
  widget.addPrimaryActions((context) => {
    const toolbar = new ToolbarContext(context.std);
    return [
      {
        id: "ask-ai",
        icon: "AiIcon",
        disabled: context.doc.readonly,
        label: resolveEditorMessage(
          editorMessage("com.myoxus.editor.toolbar.ask-ai", "Ask AI"),
          context.std.getOptional(EditorI18nProvider) ?? undefined,
        ),
        control: {
          type: "menu",
          onOpen: () => {
            context.setActive(true);
            context.host.selection.setGroup("note", [
              new BlockSelection({ blockId: context.blockComponent.blockId }),
            ]);
          },
          onClose: () => context.setActive(false),
          items: presentToolbarActions(
            aiToolbarActions(toolbar, buildAICodeItemGroups()),
            toolbar,
          ),
        },
      },
    ];
  });
}
