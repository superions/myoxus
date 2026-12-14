// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  MermaidFamilyReactHostIdentifier,
  type MindmapDesign,
} from "@virgultum/block-mermaid";
import {
  EdgelessClipboardController,
  splitElements,
} from "@virgultum/editor/blocks/root";
import {
  Bound,
  getCommonBoundWithRotation,
} from "@virgultum/editor/global/gfx";
import { TextElementModel } from "@virgultum/editor/model";
import { NotificationProvider } from "@virgultum/editor/shared/services";
import type { EditorHost } from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { Text } from "@virgultum/editor/store";
import { createElement } from "react";

import { HtmlCodePreview } from "../../view-extensions/code-block-preview/html-preview";
import {
  acceptSourceMindmap,
  captureMindmapSourceBasis,
  type MindmapAcceptanceContext,
  type MindmapSourceBasis,
  sourceMindmapOutline,
  sourceMindmapSelection,
} from "../actions/mindmap-source";
import { chatI18n } from "../components/chat-i18n";
import type { AIItemGroupConfig } from "../conversation/types";
import {
  markdownToMindmap,
  type MindmapTreeNode,
  MiniMindmapPreview,
} from "../mini-mindmap";
import {
  createSlideDeckBuilder,
  parseSlideDeckOutline,
} from "../slides/slide-builder";
import { preprocessHtml } from "../utils/html";
import { AIPanelControllerIdentifier } from "../widgets/ai-panel/controller";
import {
  collectEditorSelection,
  copyText,
  extractSelectedContent,
  insertAfterSelection,
  insertAsEdgelessNote,
  isHostEdgeless,
  renderMarkdownAnswer,
  renderMindmapPreview,
  renderSlidesPreview,
  replace,
} from "./editor-context";
import { AIProvider, reportResponse } from "./runtime";
import { extractStreamDeltaText } from "./transport";

export { extractStreamDeltaText };
import {
  type AIActionAnswer,
  type AIError,
  type CopilotActionSpec,
  type MyoxusAIPanelWidgetConfig,
  type TRANSLATION_LANGUAGES,
  type WRITING_TONES,
} from "./types";

// Canvas snapshots are sent to AI providers as neutral bitmap inputs. This is
// export data, not product UI chrome, so keep the persisted canvas background
// explicit and outside runtime theme color roles.
const EDGELESS_AI_EXPORT_CANVAS_BACKGROUND = "white";

export interface ExecuteActionParams {
  lang?: (typeof TRANSLATION_LANGUAGES)[number];
  tone?: (typeof WRITING_TONES)[number];
  customInput?: string;
}

function extractHtmlAnswer(answer: string): string {
  if (answer.includes("<!DOCTYPE html>") && answer.includes("</html>")) {
    return preprocessHtml(answer);
  }
  const openMatch = /```html/i.exec(answer);
  if (openMatch) {
    const bodyStart = openMatch.index + openMatch[0].length;
    const fenceEnd = answer.indexOf("```", bodyStart);
    if (fenceEnd !== -1) {
      const body = answer.slice(bodyStart, fenceEnd).trim();
      if (body) return body;
    }
  }
  return answer;
}

function canvasToPngBlob(canvas: HTMLCanvasElement): Promise<Blob | null> {
  return new Promise((resolve) => {
    canvas.toBlob((blob) => resolve(blob), "image/png");
  });
}

async function captureMakeItRealCanvas(
  host: EditorHost,
): Promise<{ blob: Blob; width: number; height: number } | null> {
  const gfx = host.std.getOptional(GfxControllerIdentifier);
  const selectedElements = gfx?.selection.selectedElements ?? [];
  if (selectedElements.length === 0) return null;

  const { notes, frames, shapes, images, edgelessTexts } =
    splitElements(selectedElements);
  const total =
    frames.length +
    images.length +
    notes.length +
    shapes.length +
    edgelessTexts.length;
  if (total === 0) return null;

  // Single text/note element does not require a bitmap capture.
  if (
    images.length === 0 &&
    notes.length + shapes.length + edgelessTexts.length === 1 &&
    (notes.length === 1 ||
      edgelessTexts.length === 1 ||
      (shapes.length === 1 && shapes[0] instanceof TextElementModel))
  ) {
    return null;
  }

  const edgelessClipboard = host.std.getOptional(EdgelessClipboardController);
  if (!edgelessClipboard) return null;

  const canvas = await edgelessClipboard.toCanvas(
    [...notes, ...frames, ...images],
    shapes,
    {
      dpr: 1,
      background: EDGELESS_AI_EXPORT_CANVAS_BACKGROUND,
    },
  );
  if (!canvas) return null;
  const blob = await canvasToPngBlob(canvas);
  if (!blob) return null;
  return { blob, width: canvas.width, height: canvas.height };
}

function insertHtmlResult(
  host: EditorHost,
  rawAnswer: string,
  capturedSize?: { width: number; height: number } | null,
): boolean {
  const html = extractHtmlAnswer(rawAnswer);
  if (!html.trim()) return false;
  const store = host.store;
  const edgeless = isHostEdgeless(host);

  if (!edgeless) {
    const note = store.getBlocksByFlavour("myoxus:note")[0]?.model;
    if (!note) return false;
    store.captureSync();
    store.addBlock(
      "myoxus:code",
      { text: new Text(html), language: "html", preview: true },
      note.id,
    );
    store.captureSync();
    return true;
  }

  const surface = store.getBlocksByFlavour("myoxus:surface")[0]?.model;
  if (!surface) return false;
  const gfx = host.std.getOptional(GfxControllerIdentifier);
  const selected = gfx?.selection.selectedElements ?? [];
  const width = capturedSize?.width ? Math.max(capturedSize.width, 480) : 640;
  const height = capturedSize?.height
    ? Math.max(capturedSize.height, 360)
    : 480;
  let x = 0;
  let y = 0;
  if (selected.length > 0) {
    const common = getCommonBoundWithRotation(
      selected.map((e) => Bound.deserialize(e.xywh)),
    );
    x = common.maxX + 40;
    y = common.y;
  } else if (gfx) {
    x = gfx.viewport.centerX - width / 2;
    y = gfx.viewport.centerY - height / 2;
  }

  store.captureSync();
  store.addBlock(
    "myoxus:embed-html",
    {
      html,
      design: "ai:makeItReal",
      xywh: new Bound(x, y, width, height).serialize(),
    },
    surface.id,
  );
  store.captureSync();
  return true;
}

interface MindmapRunState {
  node: MindmapTreeNode | null;
  style?: MindmapDesign;
  mindmapSourceBasis?: MindmapSourceBasis;
}

function buildResponseGroups(
  host: EditorHost,
  spec: CopilotActionSpec,
  getAnswer: () => string,
  mindmapState: MindmapRunState,
  getCapturedSize: () => { width: number; height: number } | null,
  retry: () => void,
  hide: () => void,
): AIItemGroupConfig[] {
  const t = chatI18n();
  const edgeless = isHostEdgeless(host);
  const items: AIItemGroupConfig["items"] = [];

  if (spec.outputMode === "slides") {
    items.push({
      name: t["com.myoxus.ai.response.create-slides"](),
      testId: "answer-create-slides",
      iconName: "PresentationIcon",
      handler: () => {
        const answer = getAnswer();
        hide();
        void createSlideDeckBuilder(host, host, {
          resolvePresentationTemplate: AIProvider.presentationTemplate,
        })
          .process(answer)
          .then(() => {
            reportResponse("result:insert");
          })
          .catch((error: unknown) => {
            const message =
              error instanceof Error && error.message
                ? error.message
                : t["com.myoxus.ai.chat-panel.error"]();
            const notifications = host.std.getOptional(NotificationProvider);
            if (notifications?.notify) {
              notifications.notify({
                title: t["com.myoxus.ai.action.create-slides"](),
                message,
                accent: "error",
                onClose: () => {},
              });
            } else {
              notifications?.toast(message);
            }
          });
      },
    });
  } else if (spec.outputMode === "mindmap") {
    const isExpand = spec.actionKey === "expandMindmap";
    const isRegenerate = Boolean(spec.regenerate);
    const acceptCtx: MindmapAcceptanceContext = {
      get: () => ({
        node:
          mindmapState.node ??
          markdownToMindmap(getAnswer(), host.store, host.std.store.provider),
        style: mindmapState.style,
        mindmapSourceBasis: mindmapState.mindmapSourceBasis,
      }),
    };
    items.push({
      name: isExpand
        ? t["com.myoxus.ai.action.expand-mindmap"]()
        : isRegenerate
          ? t["com.myoxus.ai.action.regenerate-mindmap"]()
          : t["com.myoxus.ai.response.insert-mindmap"](),
      testId: isExpand
        ? "answer-expand-mindmap"
        : isRegenerate
          ? "answer-regenerate-mindmap"
          : "answer-insert-mindmap",
      iconName: "MindmapIcon",
      handler: () => {
        const gfx = host.std.getOptional(GfxControllerIdentifier);
        const center = gfx?.viewport.center ?? { x: 0, y: 0 };
        const target = isExpand
          ? ({ kind: "expand" } as const)
          : edgeless
            ? ({ kind: "native", x: center.x, y: center.y } as const)
            : ({ kind: "page", place: "after" } as const);
        void acceptSourceMindmap(host, acceptCtx, target).then((accepted) => {
          if (accepted) {
            reportResponse("result:insert");
            hide();
          }
        });
      },
    });
  } else if (spec.outputMode === "html") {
    items.push({
      name: t["com.myoxus.common.insert"](),
      testId: "answer-insert-html",
      iconName: "InsertBelowIcon",
      handler: () => {
        const answer = getAnswer();
        hide();
        if (insertHtmlResult(host, answer, getCapturedSize())) {
          reportResponse("result:insert");
        }
      },
    });
  } else {
    if (!edgeless) {
      items.push({
        name: t["com.myoxus.ai.response.replace-selection"](),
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
        name: t["com.myoxus.ai.response.insert-below"](),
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
        name: t["com.myoxus.ai.response.add-as-note"](),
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
        name: t["com.myoxus.ai.response.use-as-caption"](),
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
    name: t["com.myoxus.ai.action.continue-in-chat"](),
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
      name: t["com.myoxus.ai.response.regenerate"](),
      testId: "answer-regenerate",
      iconName: "ResetIcon",
      handler: () => {
        reportResponse("result:retry");
        retry();
      },
    },
    {
      name: t["com.myoxus.ai.chat-panel.discard-result-action"](),
      testId: "answer-discard",
      iconName: "DeleteIcon",
      handler: () => {
        reportResponse("result:discard");
        hide();
      },
    },
  ];

  return [
    { name: t["com.myoxus.ai.action-group.responses"](), items },
    { name: t["com.myoxus.actions"](), items: secondary },
  ];
}

function invokeRuntimeStream(
  host: EditorHost,
  spec: CopilotActionSpec,
  payload: {
    input: string;
    mindmapOutline?: string;
    mindmapNodeText?: string;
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
    return (
      AIProvider.actions.brainstormMindmap?.({
        ...common,
        ...(spec.regenerate ? { regenerate: true } : {}),
      }) ?? null
    );
  }
  if (spec.actionKey === "expandMindmap") {
    return (
      AIProvider.actions.expandMindmap?.({
        ...common,
        mindmap: payload.mindmapOutline ?? payload.input,
        content: payload.mindmapNodeText ?? payload.input,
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
  let capturedSize: { width: number; height: number } | null = null;
  const mindmapState: MindmapRunState = { node: null };

  const startGeneration = (
    input: string,
    update: (answer: AIActionAnswer) => void,
    finish: (type: "success" | "error" | "aborted", err?: AIError) => void,
    signal: AbortSignal,
  ) => {
    void (async () => {
      try {
        const extracted = await collectEditorSelection(host);
        const attachments = [...extracted.attachments];
        let promptInput = [input, extracted.markdown]
          .filter(Boolean)
          .join("\n\n");
        let mindmapOutline: string | undefined;
        let mindmapNodeText: string | undefined;

        if (spec.outputMode === "mindmap") {
          const gfx = host.std.getOptional(GfxControllerIdentifier);
          const selectedEl = gfx?.selection.selectedElements[0];
          const mmSel = sourceMindmapSelection(selectedEl);
          if (
            mmSel &&
            (spec.actionKey === "expandMindmap" || spec.regenerate)
          ) {
            mindmapState.mindmapSourceBasis =
              captureMindmapSourceBasis(selectedEl);
            mindmapState.style = mmSel.projection.design;
            mindmapOutline = sourceMindmapOutline(mmSel);
            mindmapNodeText = mmSel.node.label;
            if (!promptInput) {
              promptInput = spec.regenerate ? mindmapOutline : mindmapNodeText;
            }
          } else {
            mindmapState.mindmapSourceBasis = undefined;
          }
          mindmapState.node = null;
        }

        if (spec.actionKey === "makeItReal") {
          const captured = await captureMakeItRealCanvas(host);
          if (captured) {
            capturedSize = { width: captured.width, height: captured.height };
            attachments.push(captured.blob);
          } else {
            capturedSize = null;
          }
        }

        if (
          spec.actionKey === "createSlides" &&
          promptInput.trim().length === 0 &&
          attachments.length === 0
        ) {
          finish(
            "error",
            new Error(
              chatI18n()["com.myoxus.ai.create-slides.empty-selection"](),
            ) as AIError,
          );
          return;
        }

        // Forward image blobs to `createSlides` only for image-only selections
        // so text+image frames succeed on text-only models without tripping the
        // server's strict vision capability guard.
        const effectiveAttachments =
          spec.actionKey === "createSlides" &&
          extracted.markdown.trim().length > 0
            ? []
            : attachments;

        const response = invokeRuntimeStream(host, spec, {
          input: promptInput,
          mindmapOutline,
          mindmapNodeText,
          attachments: effectiveAttachments,
          signal,
          params,
        });
        if (!response) {
          finish("aborted");
          return;
        }
        const usesStreamObject = spec.actionKey === "chat";
        if (typeof response === "object" && Symbol.asyncIterator in response) {
          let acc = "";
          for await (const rawChunk of response) {
            if (signal.aborted) {
              finish("aborted");
              return;
            }
            const chunk = usesStreamObject
              ? extractStreamDeltaText(rawChunk)
              : rawChunk;
            if (!chunk && usesStreamObject) continue;
            acc = spec.outputMode === "slides" ? chunk : acc + chunk;
            latestAnswer = acc;
            update({ content: acc });
          }
          if (
            spec.outputMode === "slides" &&
            parseSlideDeckOutline(latestAnswer).length === 0
          ) {
            finish(
              "error",
              new Error(
                chatI18n()["com.myoxus.ai.create-slides.empty-result"](),
              ) as AIError,
            );
            return;
          }
          finish("success");
        } else {
          const rawText = await response;
          const text = usesStreamObject
            ? extractStreamDeltaText(rawText)
            : rawText;
          latestAnswer = text;
          if (
            spec.outputMode === "slides" &&
            parseSlideDeckOutline(latestAnswer).length === 0
          ) {
            finish(
              "error",
              new Error(
                chatI18n()["com.myoxus.ai.create-slides.empty-result"](),
              ) as AIError,
            );
            return;
          }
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
    mindmapState,
    () => capturedSize,
    () => panel?.generate(),
    () => panel?.hide(),
  );

  return {
    answerRenderer: (answer, state) => {
      if (spec.outputMode === "mindmap") {
        if (host.std.getOptional(MermaidFamilyReactHostIdentifier)) {
          return createElement(MiniMindmapPreview, {
            answer,
            host,
            mindmapStyle: mindmapState.style,
            templateShow: !mindmapState.mindmapSourceBasis,
            onCandidateChange: ({ node, style }) => {
              mindmapState.node = node;
              mindmapState.style = style;
            },
          });
        }
        return renderMindmapPreview(answer);
      }
      if (spec.outputMode === "slides") return renderSlidesPreview(answer);
      if (spec.outputMode === "html") {
        return createElement(HtmlCodePreview, {
          source: extractHtmlAnswer(answer),
        });
      }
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
          name: chatI18n()["com.myoxus.actions"](),
          items: [
            {
              name: chatI18n()["Retry"](),
              testId: "answer-retry",
              iconName: "ResetIcon",
              handler: () => panel?.generate(),
            },
            {
              name: chatI18n()[
                "com.myoxus.ai.chat-panel.discard-result-action"
              ](),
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
      // AIPanelView owns the single "Copied to clipboard" toast notification.
      onCopy: () => copyText(latestAnswer),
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

const FREE_PROMPT_SPEC: CopilotActionSpec = {
  id: "free-prompt",
  group: "draft",
  scopes: ["note", "canvas"],
  label: "Ask AI",
  labelKey: "com.myoxus.editor.toolbar.ask-ai",
  testId: "action-free-prompt",
  icon: "AiIcon",
  actionKey: "chat",
  promptKey: "Chat With Myoxus AI",
  outputMode: "insert",
};

/** Builds default free-prompt panel config for Edgeless Space / Copilot Dock input. */
export function buildDefaultPanelConfig(
  host: EditorHost,
): MyoxusAIPanelWidgetConfig {
  return buildPanelConfigForAction(host, FREE_PROMPT_SPEC);
}
