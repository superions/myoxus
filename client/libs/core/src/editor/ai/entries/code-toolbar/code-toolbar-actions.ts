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
import { chatI18n } from "../../components/chat-i18n";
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
    labelKey: "com.myoxus.ai.action.explain-code",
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
    labelKey: "com.myoxus.ai.action.check-code-error",
    testId: "action-check-code-error",
    icon: "ExplainIcon",
    actionKey: "checkCodeErrors",
    promptKey: "Check code error",
    outputMode: "stream-text",
  },
};

const CODE_ACTION_LABEL_KEYS = {
  explainCode: "com.myoxus.ai.action.explain-code",
  checkCodeErrors: "com.myoxus.ai.action.check-code-error",
} as const;

export function buildAICodeItemGroups(): AIItemGroupConfig[] {
  const t = chatI18n();
  return [
    {
      name: t["com.myoxus.ai.action-group.review-code"](),
      testId: "ai-code-review-group",
      items: reviewCodeActions.map((item) => ({
        name: t[CODE_ACTION_LABEL_KEYS[item.command]](),
        testId: item.testId,
        iconName: item.iconName,
        handler: (host: EditorHost) => {
          executeCopilotAction(host, CODE_SPECS[item.command]);
        },
      })),
    },
    {
      name: t["com.myoxus.ai.action-group.chat"](),
      testId: "ai-code-others-group",
      items: [
        {
          name: t["com.myoxus.ai.action.continue-in-chat"](),
          testId: continueInChat.testId,
          iconName: continueInChat.iconName,
          handler: (host: EditorHost) => {
            void extractSelectedContent(host).then((context) => {
              const hasSelection = Boolean(
                context.quote?.trim() ||
                context.markdown?.trim() ||
                context.images?.length,
              );
              AIProvider.slots.requestOpenWithChat.next({
                host,
                docId: host.store.id,
                autoSelect: !hasSelection,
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
