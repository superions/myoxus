// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { NotificationProvider } from "@virgultum/editor/shared/services";
import type { EditorHost } from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { Bound } from "@virgultum/editor/global/gfx";
import { createElement } from "react";

import type { AIItemGroupConfig } from "../conversation/types";
import { chatI18n } from "../components/chat-i18n";
import { createSlideDeckBuilder } from "../slides/slide-builder";
import { AIPanelControllerIdentifier } from "../widgets/ai-panel/controller";
import {
  collectEditorSelection,
  copyText,
  extractSelectedContent,
  insertAfterSelection,
  insertAsEdgelessNote,
  isHostEdgeless,
  parseMindmapOutline,
  renderMarkdownAnswer,
  renderMindmapPreview,
  renderSlidesPreview,
  replace,
  toMermaidMindmapSource,
} from "./editor-context";
import { AIProvider, reportResponse } from "./runtime";
import {
  type AIActionAnswer,
  type AIError,
  type CopilotActionSpec,
  type MyoxusAIPanelWidgetConfig,
  type TRANSLATION_LANGUAGES,
  type WRITING_TONES,
} from "./types";

export interface ExecuteActionParams {
  lang?: (typeof TRANSLATION_LANGUAGES)[number];
  tone?: (typeof WRITING_TONES)[number];
  customInput?: string;
}

function buildResponseGroups(
  host: EditorHost,
  spec: CopilotActionSpec,
  getAnswer: () => string,
  retry: () => void,
  hide: () => void,
): AIItemGroupConfig[] {
  const edgeless = isHostEdgeless(host);
  const items: AIItemGroupConfig["items"] = [];

  if (spec.outputMode === "slides") {
    items.push({
      name: "Create slides",
      testId: "answer-create-slides",
      iconName: "PresentationIcon",
      handler: () => {
        const answer = getAnswer();
        hide();
        void createSlideDeckBuilder(host).process(answer).catch(console.error);
      },
    });
  } else if (spec.outputMode === "mindmap") {
    items.push({
      name: "Insert mindmap",
      testId: "answer-insert-mindmap",
      iconName: "MindmapIcon",
      handler: () => {
        const answer = getAnswer();
        hide();
        const source = toMermaidMindmapSource(parseMindmapOutline(answer));
        const store = host.store;
        const root = store.root;
        if (!root) return;
        const gfx = host.std.getOptional(GfxControllerIdentifier);
        const center = gfx?.viewport.center ?? { x: 0, y: 0 };
        store.captureSync();
        store.addBlock(
          "myoxus:mermaid",
          {
            source,
            xywh: new Bound(
              center.x - 260,
              center.y - 180,
              520,
              360,
            ).serialize(),
          },
          root.id,
        );
        store.captureSync();
        reportResponse("result:insert");
      },
    });
  } else {
    if (!edgeless) {
      items.push({
        name: "Replace selection",
        testId: "answer-replace",
        iconName: "ReplaceIcon",
        handler: async () => {
          const answer = getAnswer();
          hide();
          const extracted = await collectEditorSelection(host);
          const first = extracted.models[0];
          if (first) {
            await replace(host, answer, first, extracted.models);
            reportResponse("result:replace");
          } else {
            await insertAfterSelection(host, answer);
            reportResponse("result:insert");
          }
        },
      });
      items.push({
        name: "Insert below",
        testId: "answer-insert-below",
        iconName: "InsertBelowIcon",
        handler: async () => {
          const answer = getAnswer();
          hide();
          await insertAfterSelection(host, answer);
          reportResponse("result:insert");
        },
      });
    } else {
      items.push({
        name: "Add as note",
        testId: "answer-add-note",
        iconName: "AddTextIcon",
        handler: async () => {
          const answer = getAnswer();
          hide();
          await insertAsEdgelessNote(host, answer);
          reportResponse("result:add-note");
        },
      });
    }

    if (spec.actionKey === "generateCaption") {
      items.push({
        name: "Use as caption",
        testId: "answer-use-as-caption",
        iconName: "CaptionIcon",
        handler: async () => {
          const answer = getAnswer().trim();
          hide();
          const extracted = await collectEditorSelection(host);
          const image = extracted.models.find(
            (m) => m.flavour === "myoxus:image",
          );
          if (image) {
            host.store.updateBlock(image, { caption: answer });
            reportResponse("result:use-as-caption");
          }
        },
      });
    }
  }

  items.push({
    name: "Continue in chat",
    testId: "answer-continue-in-chat",
    iconName: "AiIcon",
    handler: () => {
      const answer = getAnswer();
      hide();
      reportResponse("result:continue-in-chat");
      void extractSelectedContent(host).then((context) => {
        AIProvider.slots.requestOpenWithChat.next({
          host,
          docId: host.store.id,
          input: answer,
          context,
          fromAnswer: true,
        });
      });
    },
  });

  const secondary: AIItemGroupConfig["items"] = [
    {
      name: "Regenerate",
      testId: "answer-regenerate",
      iconName: "ResetIcon",
      handler: () => {
        reportResponse("result:retry");
        retry();
      },
    },
    {
      name: "Discard",
      testId: "answer-discard",
      iconName: "DeleteIcon",
      handler: () => {
        reportResponse("result:discard");
        hide();
      },
    },
  ];

  return [
    { name: "responses", items },
    { name: "actions", items: secondary },
  ];
}

function invokeRuntimeStream(
  host: EditorHost,
  spec: CopilotActionSpec,
  payload: {
    input: string;
    attachments: Blob[];
    signal: AbortSignal;
    params?: ExecuteActionParams;
  },
): VirgultumPresets.TextStream | Promise<string> | null {
  const common: VirgultumPresets.AITextActionOptions = {
    workspaceId: host.store.workspace.id,
    docId: host.store.id,
    host,
    input: payload.input,
    attachments: payload.attachments,
    stream: true,
    signal: payload.signal,
  };

  if (spec.actionKey === "translate") {
    return (
      AIProvider.actions.translate?.({
        ...common,
        lang: payload.params?.lang ?? "English",
      }) ?? null
    );
  }
  if (spec.actionKey === "changeTone") {
    return (
      AIProvider.actions.changeTone?.({
        ...common,
        tone: payload.params?.tone ?? "Professional",
      }) ?? null
    );
  }
  if (spec.actionKey === "createSlides") {
    return (
      AIProvider.actions.createSlides?.({
        ...common,
        contents: payload.input ? [payload.input] : [],
        images: [],
      }) ?? null
    );
  }
  if (spec.actionKey === "brainstormMindmap") {
    return AIProvider.actions.brainstormMindmap?.(common) ?? null;
  }
  if (spec.actionKey === "expandMindmap") {
    return (
      AIProvider.actions.expandMindmap?.({
        ...common,
        mindmap: payload.input,
        content: payload.input,
      }) ?? null
    );
  }

  const fn = AIProvider.actions[spec.actionKey] as
    | ((
        opts: VirgultumPresets.AITextActionOptions,
      ) => VirgultumPresets.TextStream | Promise<string>)
    | undefined;
  return fn ? fn(common) : null;
}

/**
 * Configures and runs any declarative CopilotActionSpec against the active
 * AIPanelController, bridging context extraction, streaming, preview rendering,
 * and editor mutation responses through a single generic execution path.
 */
export function buildPanelConfigForAction(
  host: EditorHost,
  spec: CopilotActionSpec,
  params?: ExecuteActionParams,
): MyoxusAIPanelWidgetConfig {
  const panel = host.std.getOptional(AIPanelControllerIdentifier);
  let latestAnswer = "";

  const startGeneration = (
    input: string,
    update: (answer: AIActionAnswer) => void,
    finish: (type: "success" | "error" | "aborted", err?: AIError) => void,
    signal: AbortSignal,
  ) => {
    void (async () => {
      try {
        const extracted = await collectEditorSelection(host);
        const promptInput = [input, extracted.markdown]
          .filter(Boolean)
          .join("\n\n");
        const response = invokeRuntimeStream(host, spec, {
          input: promptInput,
          attachments: extracted.attachments,
          signal,
          params,
        });
        if (!response) {
          finish("aborted");
          return;
        }
        if (typeof response === "object" && Symbol.asyncIterator in response) {
          let acc = "";
          for await (const chunk of response) {
            if (signal.aborted) {
              finish("aborted");
              return;
            }
            acc = spec.outputMode === "slides" ? chunk : acc + chunk;
            latestAnswer = acc;
            update({ content: acc });
          }
          finish("success");
        } else {
          const text = await response;
          latestAnswer = text;
          update({ content: text });
          finish("success");
        }
      } catch (err) {
        if (
          signal.aborted ||
          (err instanceof Error && err.name === "AbortError")
        ) {
          finish("aborted");
        } else {
          finish("error", err as AIError);
        }
      }
    })();
  };

  const groups = buildResponseGroups(
    host,
    spec,
    () => latestAnswer,
    () => panel?.generate(),
    () => panel?.hide(),
  );

  return {
    answerRenderer: (answer, state) => {
      if (spec.outputMode === "mindmap") return renderMindmapPreview(answer);
      if (spec.outputMode === "slides") return renderSlidesPreview(answer);
      return renderMarkdownAnswer(host, answer, state);
    },
    generateAnswer: ({ input, update, finish, signal }) => {
      startGeneration(params?.customInput ?? input, update, finish, signal);
    },
    generatingStateConfig: {
      generatingIcon: spec.icon,
    },
    finishStateConfig: {
      responses: groups[0] ? [groups[0]] : [],
      actions: groups[1] ? [groups[1]] : [],
    },
    errorStateConfig: {
      login: () => AIProvider.slots.requestLogin.next(),
      cancel: () => panel?.hide(),
      responses: [
        {
          name: "error-actions",
          items: [
            {
              name: "Retry",
              testId: "answer-retry",
              iconName: "ResetIcon",
              handler: () => panel?.generate(),
            },
            {
              name: "Discard",
              testId: "answer-discard",
              iconName: "DeleteIcon",
              handler: () => panel?.hide(),
            },
          ],
        },
      ],
    },
    copy: {
      allowed: true,
      onCopy: async () => {
        const ok = await copyText(latestAnswer);
        if (ok) {
          host.std
            .getOptional(NotificationProvider)
            ?.toast(chatI18n()["Copied to clipboard"]());
        }
        return ok;
      },
    },
  };
}

/**
 * Triggers a declarative CopilotActionSpec from any toolbar, slash menu, or
 * Edgeless Copilot dock surface.
 */
export function executeCopilotAction(
  host: EditorHost,
  spec: CopilotActionSpec,
  params?: ExecuteActionParams,
  anchor?: HTMLElement | null,
): void {
  const panel = host.std.getOptional(AIPanelControllerIdentifier);
  if (!panel) {
    // Fallback to document chat when inline panel is absent (e.g., Page mode).
    void extractSelectedContent(host).then((context) => {
      AIProvider.slots.requestOpenWithChat.next({
        host,
        docId: host.store.id,
        input: params?.customInput ?? spec.label,
        context,
      });
    });
    return;
  }

  panel.config = buildPanelConfigForAction(host, spec, params);
  const target = anchor ?? host;
  panel.toggle(target, "generate");
}

/** Builds default free-prompt panel config for Edgeless Space / Copilot Dock input. */
export function buildDefaultPanelConfig(
  host: EditorHost,
): MyoxusAIPanelWidgetConfig {
  const panel = host.std.getOptional(AIPanelControllerIdentifier);
  return {
    answerRenderer: (answer, state) =>
      createElement("div", null, renderMarkdownAnswer(host, answer, state)),
    generatingStateConfig: {
      generatingIcon: "AiIcon",
    },
    finishStateConfig: {
      responses: [],
      actions: [],
    },
    errorStateConfig: {
      login: () => AIProvider.slots.requestLogin.next(),
      cancel: () => panel?.hide(),
      responses: [],
    },
  };
}
