// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { I18nInstance } from "@myoxus/i18n";
import { MyoxusCodeToolbarWidget } from "@virgultum/editor/blocks/code";
import {
  type EdgelessFrameManager,
  EdgelessFrameManagerIdentifier,
} from "@virgultum/editor/blocks/frame";
import { Bound } from "@virgultum/editor/global/gfx";
import { type FrameBlockModel, ImageBlockModel } from "@virgultum/editor/model";
import type { RichText } from "@virgultum/editor/rich-text";
import {
  ActionPlacement,
  type ToolbarContext,
  type ToolbarModuleConfig,
} from "@virgultum/editor/shared/services";
import {
  BlockSelection,
  type EditorHost,
  LifeCycleWatcher,
  TextSelection,
} from "@virgultum/editor/std";
import {
  type GfxController,
  GfxControllerIdentifier,
} from "@virgultum/editor/std/gfx";
import type { ExtensionType } from "@virgultum/editor/store";
import {
  type SlashMenuActionItem,
  SlashMenuConfigExtension,
  type SlashMenuContext,
  type SlashMenuItem,
  type SlashMenuSubMenu,
} from "@virgultum/editor/widgets/slash-menu";

import { sourceMindmapSelection } from "../actions/mindmap-source";
import { chatI18n } from "../components/chat-i18n";
import type {
  AIItemConfig,
  AIItemGroupConfig,
  AISubItemConfig,
} from "../conversation/types";
import { setupCodeToolbarAIEntry } from "../entries/code-toolbar/code-toolbar-actions";
import { aiToolbarActions } from "../entries/toolbar-actions";
import { AIPanelControllerIdentifier } from "../widgets/ai-panel/controller";
import { buildDefaultPanelConfig, executeCopilotAction } from "./action-runner";
import { extractSelectedContent, isHostEdgeless } from "./editor-context";
import { AIProvider } from "./runtime";
import {
  type CopilotActionGroup,
  type CopilotActionScope,
  type CopilotActionSpec,
  TRANSLATION_LANGUAGES,
  WRITING_TONES,
} from "./types";

export const TRANSLATION_LANGUAGE_KEYS = {
  English: "com.myoxus.locale.option.en",
  "Brazilian Portuguese": "com.myoxus.locale.option.pt-BR",
  Spanish: "com.myoxus.locale.option.es",
  German: "com.myoxus.locale.option.de",
  French: "com.myoxus.locale.option.fr",
  Italian: "com.myoxus.locale.option.it",
  "Simplified Chinese": "com.myoxus.locale.option.zh-Hans",
  "Traditional Chinese": "com.myoxus.locale.option.zh-Hant",
  Japanese: "com.myoxus.locale.option.ja",
  Russian: "com.myoxus.locale.option.ru",
  Korean: "com.myoxus.locale.option.ko",
} as const;

export const WRITING_TONE_KEYS = {
  Professional: "com.myoxus.ai.tone.professional",
  Informal: "com.myoxus.ai.tone.informal",
  Friendly: "com.myoxus.ai.tone.friendly",
  Critical: "com.myoxus.ai.tone.critical",
  Humorous: "com.myoxus.ai.tone.humorous",
} as const;

const GROUP_LABEL_KEYS = {
  review: "com.myoxus.ai.action-group.review",
  edit: "com.myoxus.ai.action-group.edit",
  draft: "com.myoxus.ai.action-group.draft",
  generate: "com.myoxus.ai.action-group.generate",
  others: "com.myoxus.ai.action-group.chat",
} as const;

const ACTION_LABEL_KEYS = {
  summary: "com.myoxus.ai.action.summary",
  explain: "com.myoxus.ai.action.explain",
  "find-actions": "com.myoxus.ai.action.find-actions",
  "explain-image": "com.myoxus.ai.action.explain-image",
  "generate-caption": "com.myoxus.ai.action.generate-caption",
  "improve-writing": "com.myoxus.ai.action.improve-writing",
  "improve-grammar": "com.myoxus.ai.action.fix-grammar",
  "fix-spelling": "com.myoxus.ai.action.fix-spelling",
  "create-headings": "com.myoxus.ai.action.create-headings",
  "make-longer": "com.myoxus.ai.action.make-longer",
  "make-shorter": "com.myoxus.ai.action.make-shorter",
  translate: "com.myoxus.ai.action.translate",
  "change-tone": "com.myoxus.ai.action.change-tone",
  "continue-writing": "com.myoxus.ai.action.continue-writing",
  "write-outline": "com.myoxus.ai.action.write-outline",
  "write-article": "com.myoxus.ai.action.write-article",
  "write-twitter-post": "com.myoxus.ai.action.write-twitter-post",
  "write-poem": "com.myoxus.ai.action.write-poem",
  "write-blog-post": "com.myoxus.ai.action.write-blog-post",
  brainstorm: "com.myoxus.ai.action.brainstorm",
  "expand-mindmap": "com.myoxus.ai.action.expand-mindmap",
  "regenerate-mindmap": "com.myoxus.ai.action.regenerate-mindmap",
  "brainstorm-mindmap": "com.myoxus.ai.action.brainstorm-mindmap",
  "create-slides": "com.myoxus.ai.action.create-slides",
  "make-it-real": "com.myoxus.ai.action.make-it-real",
  "check-code-error": "com.myoxus.ai.action.check-code-error",
  "explain-code": "com.myoxus.ai.action.explain-code",
  "free-prompt": "com.myoxus.editor.toolbar.ask-ai",
} as const;

export function getCopilotActionLabel(
  spec: Pick<CopilotActionSpec, "id" | "label" | "labelKey">,
  t: I18nInstance = chatI18n(),
): string {
  const id = spec.id as keyof typeof ACTION_LABEL_KEYS;
  if (id in ACTION_LABEL_KEYS) {
    return t[ACTION_LABEL_KEYS[id]]();
  }
  return spec.label;
}

export function getCopilotGroupLabel(
  group: CopilotActionGroup,
  t: I18nInstance = chatI18n(),
): string {
  return t[GROUP_LABEL_KEYS[group]]();
}

export function getCopilotChoiceLabel(
  choice: NonNullable<CopilotActionSpec["subChoices"]>[number],
  t: I18nInstance = chatI18n(),
): string {
  if (choice.paramKey === "lang") {
    const lang = choice.key as keyof typeof TRANSLATION_LANGUAGE_KEYS;
    if (lang in TRANSLATION_LANGUAGE_KEYS) {
      return t[TRANSLATION_LANGUAGE_KEYS[lang]]();
    }
  } else {
    const tone = choice.key as keyof typeof WRITING_TONE_KEYS;
    if (tone in WRITING_TONE_KEYS) {
      return t[WRITING_TONE_KEYS[tone]]();
    }
  }
  return choice.label;
}

function hasSelectedImage(host: EditorHost): boolean {
  const blockSels = host.selection.filter(BlockSelection);
  if (
    blockSels.some(
      (sel) => host.store.getModelById(sel.blockId)?.flavour === "myoxus:image",
    )
  ) {
    return true;
  }
  const gfx = host.std.getOptional(GfxControllerIdentifier);
  const selected = gfx?.selection.selectedElements ?? [];
  return (
    selected.length === 1 &&
    (selected[0] instanceof ImageBlockModel ||
      ("flavour" in selected[0] && selected[0].flavour === "myoxus:image"))
  );
}

function hasSelectedMindmap(host: EditorHost): boolean {
  const gfx = host.std.getOptional(GfxControllerIdentifier);
  const selected = gfx?.selection.selectedElements ?? [];
  return selected.length === 1 && sourceMindmapSelection(selected[0]) !== null;
}

function isEdgelessHost(host: EditorHost): boolean {
  return (
    isHostEdgeless(host) ||
    Boolean(host.querySelector?.("myoxus-edgeless-root"))
  );
}

function hasSelectedCanvasElements(host: EditorHost): boolean {
  if (!isEdgelessHost(host)) return true;
  const gfx = host.std.getOptional(GfxControllerIdentifier);
  const selected = gfx?.selection.selectedElements ?? [];
  return selected.some(
    (el) => !("flavour" in el && el.flavour === "myoxus:embed-ai-chat"),
  );
}

function readCanvasTextLike(value: unknown): string {
  if (typeof value === "string") return value.trim();
  if (
    value &&
    typeof value === "object" &&
    "toString" in value &&
    typeof value.toString === "function"
  ) {
    return value.toString().trim();
  }
  return "";
}

function isTextBearingCanvasElement(
  el: unknown,
  gfx: GfxController | null | undefined,
  frameManager: EdgelessFrameManager | null | undefined,
  visited = new Set<unknown>(),
): boolean {
  if (!el || typeof el !== "object" || visited.has(el)) return false;
  visited.add(el);
  const record = el as {
    flavour?: string;
    type?: string;
    text?: { length?: number; toString?: () => string } | null;
    labelDisplay?: boolean;
    childElements?: unknown[];
    xywh?: string;
    props?: { title?: unknown; source?: unknown };
  };
  if (
    record.flavour === "myoxus:note" ||
    record.flavour === "myoxus:edgeless-text" ||
    record.type === "text"
  ) {
    return true;
  }
  if (record.type === "shape") {
    const textVal = readCanvasTextLike(record.text);
    return textVal.length > 0 || (record.text?.length ?? 0) > 0;
  }
  if (record.type === "connector") {
    if (record.labelDisplay === false) return false;
    const textVal = readCanvasTextLike(record.text);
    return textVal.length > 0 || (record.text?.length ?? 0) > 0;
  }
  if (record.flavour === "myoxus:mermaid") {
    if (!record.props) return true;
    return (
      readCanvasTextLike(record.props.source).length > 0 ||
      readCanvasTextLike(record.props.title).length > 0
    );
  }
  if (record.flavour === "myoxus:frame") {
    if (readCanvasTextLike(record.props?.title).length > 0) {
      return true;
    }
    if (frameManager) {
      const resolved = frameManager.resolveFrameContents(
        el as FrameBlockModel,
        { recursive: true },
      );
      return resolved.some((child) =>
        isTextBearingCanvasElement(child, gfx, frameManager, visited),
      );
    }
    if (
      Array.isArray(record.childElements) &&
      record.childElements.some((child) =>
        isTextBearingCanvasElement(child, gfx, frameManager, visited),
      )
    ) {
      return true;
    }
    if (gfx && record.xywh) {
      try {
        const bound = Bound.deserialize(record.xywh);
        const inside = gfx.getElementsByBound(bound);
        return inside.some(
          (child) =>
            child !== el &&
            isTextBearingCanvasElement(child, gfx, frameManager, visited),
        );
      } catch {
        return false;
      }
    }
    return false;
  }
  if (Array.isArray(record.childElements)) {
    return record.childElements.some((child) =>
      isTextBearingCanvasElement(child, gfx, frameManager, visited),
    );
  }
  return false;
}

function hasSelectedCanvasText(host: EditorHost): boolean {
  if (!isEdgelessHost(host)) return true;
  const gfx = host.std.getOptional(GfxControllerIdentifier);
  const frameManager = host.std.getOptional(EdgelessFrameManagerIdentifier);
  const selected = gfx?.selection.selectedElements ?? [];
  return selected.some((el) =>
    isTextBearingCanvasElement(el, gfx, frameManager),
  );
}

/**
 * Single declarative catalog of all Myoxus editor AI actions across canvas,
 * note, image, and selection scopes.
 */
export const COPILOT_ACTION_CATALOG: readonly CopilotActionSpec[] = [
  {
    id: "summary",
    group: "review",
    scopes: ["canvas", "note", "selection"],
    label: "Summarize",
    labelKey: "com.myoxus.ai.action.summary",
    testId: "action-summary",
    icon: "AiOutlineIcon",
    actionKey: "summary",
    promptKey: "Summary",
    outputMode: "stream-text",
    when: hasSelectedCanvasText,
  },
  {
    id: "explain",
    group: "review",
    scopes: ["canvas", "note", "selection"],
    label: "Explain this",
    labelKey: "com.myoxus.ai.action.explain",
    testId: "action-explain",
    icon: "ExplainIcon",
    actionKey: "explain",
    promptKey: "Explain this",
    outputMode: "stream-text",
    when: hasSelectedCanvasText,
  },
  {
    id: "find-actions",
    group: "review",
    scopes: ["note", "selection", "canvas"],
    label: "Find action items",
    labelKey: "com.myoxus.ai.action.find-actions",
    testId: "action-find-actions",
    icon: "CheckBoxCheckLinearIcon",
    actionKey: "findActions",
    promptKey: "Find action items from it",
    outputMode: "insert",
    when: hasSelectedCanvasText,
  },
  {
    id: "explain-image",
    group: "review",
    scopes: ["image", "canvas"],
    label: "Explain this image",
    labelKey: "com.myoxus.ai.action.explain-image",
    testId: "action-explain-image",
    icon: "ExplainIcon",
    actionKey: "explainImage",
    promptKey: "Explain this image",
    outputMode: "stream-text",
    when: hasSelectedImage,
  },
  {
    id: "generate-caption",
    group: "review",
    scopes: ["image", "canvas"],
    label: "Generate caption",
    labelKey: "com.myoxus.ai.action.generate-caption",
    testId: "action-generate-caption",
    icon: "CaptionIcon",
    actionKey: "generateCaption",
    promptKey: "Generate a caption",
    outputMode: "stream-text",
    when: hasSelectedImage,
  },
  {
    id: "improve-writing",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Improve writing",
    labelKey: "com.myoxus.ai.action.improve-writing",
    testId: "action-improve-writing",
    icon: "ImproveWritingIcon",
    actionKey: "improveWriting",
    promptKey: "Improve writing for it",
    outputMode: "replace",
    when: hasSelectedCanvasText,
  },
  {
    id: "improve-grammar",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Fix grammar",
    labelKey: "com.myoxus.ai.action.fix-grammar",
    testId: "action-fix-grammar",
    icon: "ImproveWritingIcon",
    actionKey: "improveGrammar",
    promptKey: "Improve grammar for it",
    outputMode: "replace",
    when: hasSelectedCanvasText,
  },
  {
    id: "fix-spelling",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Fix spelling",
    labelKey: "com.myoxus.ai.action.fix-spelling",
    testId: "action-fix-spelling",
    icon: "ImproveWritingIcon",
    actionKey: "fixSpelling",
    promptKey: "Fix spelling for it",
    outputMode: "replace",
    when: hasSelectedCanvasText,
  },
  {
    id: "create-headings",
    group: "edit",
    scopes: ["note", "selection"],
    label: "Create headings",
    labelKey: "com.myoxus.ai.action.create-headings",
    testId: "action-create-headings",
    icon: "Heading1Icon",
    actionKey: "createHeadings",
    promptKey: "Create headings",
    outputMode: "insert",
  },
  {
    id: "make-longer",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Make it longer",
    labelKey: "com.myoxus.ai.action.make-longer",
    testId: "action-make-longer",
    icon: "LongerIcon",
    actionKey: "makeLonger",
    promptKey: "Make it longer",
    outputMode: "replace",
    when: hasSelectedCanvasText,
  },
  {
    id: "make-shorter",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Make it shorter",
    labelKey: "com.myoxus.ai.action.make-shorter",
    testId: "action-make-shorter",
    icon: "ShorterIcon",
    actionKey: "makeShorter",
    promptKey: "Make it shorter",
    outputMode: "replace",
    when: hasSelectedCanvasText,
  },
  {
    id: "translate",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Translate to",
    labelKey: "com.myoxus.ai.action.translate",
    testId: "action-translate",
    icon: "LanguageIcon",
    actionKey: "translate",
    promptKey: "Translate to",
    outputMode: "replace",
    when: hasSelectedCanvasText,
    subChoices: TRANSLATION_LANGUAGES.map((lang) => ({
      key: lang,
      label: lang,
      labelKey: TRANSLATION_LANGUAGE_KEYS[lang],
      testId: `action-translate-${lang.toLowerCase().replace(/\s+/g, "-")}`,
      paramKey: "lang" as const,
    })),
  },
  {
    id: "change-tone",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Change tone to",
    labelKey: "com.myoxus.ai.action.change-tone",
    testId: "action-change-tone",
    icon: "ToneIcon",
    actionKey: "changeTone",
    promptKey: "Change tone to",
    outputMode: "replace",
    when: hasSelectedCanvasText,
    subChoices: WRITING_TONES.map((tone) => ({
      key: tone,
      label: tone,
      labelKey: WRITING_TONE_KEYS[tone],
      testId: `action-tone-${tone.toLowerCase()}`,
      paramKey: "tone" as const,
    })),
  },
  {
    id: "continue-writing",
    group: "draft",
    scopes: ["note", "selection"],
    label: "Continue writing",
    labelKey: "com.myoxus.ai.action.continue-writing",
    testId: "action-continue-writing",
    icon: "PenIcon",
    actionKey: "continueWriting",
    promptKey: "Continue writing",
    outputMode: "insert",
  },
  {
    id: "write-outline",
    group: "draft",
    scopes: ["note", "selection"],
    label: "Write outline",
    labelKey: "com.myoxus.ai.action.write-outline",
    testId: "action-write-outline",
    icon: "AiOutlineIcon",
    actionKey: "writeOutline",
    promptKey: "Write outline",
    outputMode: "insert",
  },
  {
    id: "write-article",
    group: "draft",
    scopes: ["note", "selection"],
    label: "Write an article",
    labelKey: "com.myoxus.ai.action.write-article",
    testId: "action-write-article",
    icon: "PenIcon",
    actionKey: "writeArticle",
    promptKey: "Write an article about this",
    outputMode: "insert",
  },
  {
    id: "write-twitter-post",
    group: "draft",
    scopes: ["note", "selection"],
    label: "Write a short post",
    labelKey: "com.myoxus.ai.action.write-twitter-post",
    testId: "action-write-twitter-post",
    icon: "PenIcon",
    actionKey: "writeTwitterPost",
    promptKey: "Write a twitter about this",
    outputMode: "insert",
  },
  {
    id: "write-poem",
    group: "draft",
    scopes: ["note", "selection"],
    label: "Write a poem",
    labelKey: "com.myoxus.ai.action.write-poem",
    testId: "action-write-poem",
    icon: "PenIcon",
    actionKey: "writePoem",
    promptKey: "Write a poem about this",
    outputMode: "insert",
  },
  {
    id: "write-blog-post",
    group: "draft",
    scopes: ["note", "selection"],
    label: "Write a blog post",
    labelKey: "com.myoxus.ai.action.write-blog-post",
    testId: "action-write-blog-post",
    icon: "PenIcon",
    actionKey: "writeBlogPost",
    promptKey: "Write a blog post about this",
    outputMode: "insert",
  },
  {
    id: "brainstorm",
    group: "draft",
    scopes: ["note", "selection"],
    label: "Brainstorm ideas",
    labelKey: "com.myoxus.ai.action.brainstorm",
    testId: "action-brainstorm",
    icon: "PenIcon",
    actionKey: "brainstorm",
    promptKey: "Brainstorm ideas about this",
    outputMode: "insert",
  },
  {
    id: "expand-mindmap",
    group: "generate",
    scopes: ["canvas"],
    label: "Expand mind map",
    labelKey: "com.myoxus.ai.action.expand-mindmap",
    testId: "action-expand-mindmap",
    icon: "MindmapIcon",
    actionKey: "expandMindmap",
    promptKey: "Expand mind map",
    outputMode: "mindmap",
    when: hasSelectedMindmap,
  },
  {
    id: "regenerate-mindmap",
    group: "generate",
    scopes: ["canvas"],
    label: "Regenerate mind map",
    labelKey: "com.myoxus.ai.action.regenerate-mindmap",
    testId: "action-regenerate-mindmap",
    icon: "MindmapIcon",
    actionKey: "brainstormMindmap",
    promptKey: "workflow:brainstorm",
    outputMode: "mindmap",
    regenerate: true,
    when: hasSelectedMindmap,
  },
  {
    id: "brainstorm-mindmap",
    group: "generate",
    scopes: ["canvas", "note"],
    label: "Brainstorm mind map",
    labelKey: "com.myoxus.ai.action.brainstorm-mindmap",
    testId: "action-brainstorm-mindmap",
    icon: "MindmapIcon",
    actionKey: "brainstormMindmap",
    promptKey: "workflow:brainstorm",
    outputMode: "mindmap",
  },
  {
    id: "create-slides",
    group: "generate",
    scopes: ["canvas"],
    label: "Create presentation",
    labelKey: "com.myoxus.ai.action.create-slides",
    testId: "action-create-slides",
    icon: "PresentationIcon",
    actionKey: "createSlides",
    promptKey: "workflow:presentation",
    outputMode: "slides",
  },
  {
    id: "make-it-real",
    group: "generate",
    scopes: ["canvas"],
    label: "Make it real",
    labelKey: "com.myoxus.ai.action.make-it-real",
    testId: "action-make-it-real",
    icon: "MakeItRealIcon",
    actionKey: "makeItReal",
    promptKey: "Make it real",
    outputMode: "html",
    beta: true,
    when: hasSelectedCanvasElements,
  },
  {
    id: "check-code-error",
    group: "review",
    scopes: ["selection"],
    label: "Check code error",
    labelKey: "com.myoxus.ai.action.check-code-error",
    testId: "action-check-code-error",
    icon: "CheckBoxCheckLinearIcon",
    actionKey: "checkCodeErrors",
    promptKey: "Check code error",
    outputMode: "stream-text",
  },
  {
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
];

const GROUP_ORDER: ReadonlyArray<CopilotActionGroup> = [
  "review",
  "edit",
  "draft",
  "generate",
  "others",
];

const CANVAS_COMPACT_TEXT_EDIT_IDS = new Set([
  "improve-writing",
  "fix-spelling",
  "improve-grammar",
  "make-shorter",
  "make-longer",
]);

function specToMenuItem(
  spec: CopilotActionSpec,
  t: I18nInstance,
  anchor?: HTMLElement | null,
): AIItemConfig {
  return {
    name: getCopilotActionLabel(spec, t),
    testId: spec.testId,
    iconName: spec.icon,
    beta: spec.beta,
    showWhen: spec.when ? (_chain, _mode, host) => spec.when!(host) : undefined,
    handler: spec.subChoices
      ? undefined
      : (host: EditorHost) =>
          executeCopilotAction(host, spec, undefined, anchor),
    subItem: spec.subChoices?.map<AISubItemConfig>((choice) => ({
      type: getCopilotChoiceLabel(choice, t),
      testId: choice.testId,
      handler: (host: EditorHost) =>
        executeCopilotAction(
          host,
          spec,
          choice.paramKey === "lang"
            ? { lang: choice.key as (typeof TRANSLATION_LANGUAGES)[number] }
            : { tone: choice.key as (typeof WRITING_TONES)[number] },
          anchor,
        ),
    })),
  };
}

/** Projects the declarative catalog into localized AIItemGroupConfig[] for a given scope. */
export function buildActionGroupsForScope(
  scope: CopilotActionScope,
  anchor?: HTMLElement | null,
  t: I18nInstance = chatI18n(),
): AIItemGroupConfig[] {
  const groups: AIItemGroupConfig[] = [];
  for (const groupName of GROUP_ORDER) {
    const specs = COPILOT_ACTION_CATALOG.filter(
      (s) => s.group === groupName && s.scopes.includes(scope),
    );
    if (specs.length === 0) continue;

    // On Canvas, group direct text-refinement actions into a compact submenu
    // so the floating AI menu stays short and scannable above the dock.
    if (scope === "canvas" && groupName === "edit") {
      const compactEditSpecs = specs.filter((s) =>
        CANVAS_COMPACT_TEXT_EDIT_IDS.has(s.id),
      );
      const otherEditSpecs = specs.filter(
        (s) => !CANVAS_COMPACT_TEXT_EDIT_IDS.has(s.id),
      );
      const items: AIItemConfig[] = [];
      if (compactEditSpecs.length > 0) {
        items.push({
          name: t["com.myoxus.ai.action.refine-text"](),
          testId: "action-edit-text",
          iconName: "ImproveWritingIcon",
          showWhen: (_chain, _mode, host) => hasSelectedCanvasText(host),
          subItem: compactEditSpecs.map<AISubItemConfig>((spec) => ({
            type: getCopilotActionLabel(spec, t),
            testId: spec.testId,
            iconName: spec.icon,
            handler: (host: EditorHost) =>
              executeCopilotAction(host, spec, undefined, anchor),
          })),
        });
      }
      for (const spec of otherEditSpecs) {
        items.push(specToMenuItem(spec, t, anchor));
      }
      groups.push({
        name: getCopilotGroupLabel(groupName, t),
        testId: `ai-group-${groupName}`,
        items,
      });
      continue;
    }

    groups.push({
      name: getCopilotGroupLabel(groupName, t),
      testId: `ai-group-${groupName}`,
      items: specs.map((spec) => specToMenuItem(spec, t, anchor)),
    });
  }
  groups.push({
    name: getCopilotGroupLabel("others", t),
    testId: "ai-group-chat",
    items: [
      {
        name: t["com.myoxus.ai.action.ask-in-chat"](),
        testId: "action-continue-in-chat",
        iconName: "AiIcon",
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
  });
  return groups;
}

function buildToolbarModuleForScope(
  id: string,
  scope: CopilotActionScope,
): ToolbarModuleConfig {
  return {
    actions: [
      {
        id,
        placement: ActionPlacement.Start,
        score: 10,
        get label() {
          return chatI18n()["com.myoxus.editor.toolbar.ask-ai"]();
        },
        showLabel: true,
        icon: "AiIcon",
        when: (ctx: ToolbarContext) => !ctx.store.readonly,
        control: (ctx: ToolbarContext) => ({
          type: "menu" as const,
          items: aiToolbarActions(ctx, buildActionGroupsForScope(scope)),
        }),
      },
    ],
  };
}

export function toolbarAIEntryConfig(): ToolbarModuleConfig {
  return buildToolbarModuleForScope("myoxus:ai:note-toolbar", "note");
}

export function edgelessToolbarAIEntryConfig(): ToolbarModuleConfig {
  return buildToolbarModuleForScope("myoxus:ai:edgeless-toolbar", "canvas");
}

export function imageToolbarAIEntryConfig(): ToolbarModuleConfig {
  return buildToolbarModuleForScope("myoxus:ai:image-toolbar", "image");
}

const SLASH_PRIMARY_FROM_ABOVE_IDS = new Set([
  "fix-spelling",
  "improve-grammar",
]);
const SLASH_PRIMARY_DIRECT_IDS = new Set(["summary", "continue-writing"]);
const SLASH_ACTION_WITH_ABOVE_SUB_IDS = new Set(["translate", "change-tone"]);
const SLASH_ACTION_WITH_ABOVE_ACTION_IDS = new Set([
  "improve-writing",
  "make-longer",
  "make-shorter",
  "write-outline",
  "find-actions",
]);

/** Registers the AI action entries inside the Virgultum Slash Menu. */
export function AiSlashMenuConfigExtension(): ExtensionType {
  const toSlashAction = (
    spec: CopilotActionSpec,
    t: I18nInstance,
    nameOverride?: string,
  ): SlashMenuActionItem => ({
    name: nameOverride ?? getCopilotActionLabel(spec, t),
    icon: spec.icon as unknown as never,
    searchAlias: ["ai", "ki"],
    when: ({ std }: SlashMenuContext) =>
      !std.store.readonly && (!spec.when || spec.when(std.host)),
    action: ({ std }: SlashMenuContext) => executeCopilotAction(std.host, spec),
  });

  const toSlashSubMenu = (
    spec: CopilotActionSpec,
    t: I18nInstance,
  ): SlashMenuSubMenu => ({
    name: getCopilotActionLabel(spec, t),
    icon: spec.icon as unknown as never,
    searchAlias: ["ai", "ki"],
    when: ({ std }: SlashMenuContext) =>
      !std.store.readonly && (!spec.when || spec.when(std.host)),
    subMenu: (spec.subChoices ?? []).map<SlashMenuActionItem>((choice) => ({
      name: getCopilotChoiceLabel(choice, t),
      action: ({ std }: SlashMenuContext) =>
        executeCopilotAction(
          std.host,
          spec,
          choice.paramKey === "lang"
            ? { lang: choice.key as (typeof TRANSLATION_LANGUAGES)[number] }
            : { tone: choice.key as (typeof WRITING_TONES)[number] },
        ),
    })),
  });

  return SlashMenuConfigExtension("myoxus-ai-slash", {
    items: ({ std }) => {
      if (std.store.readonly) return [];
      const t = chatI18n();
      const noteSpecs = COPILOT_ACTION_CATALOG.filter((s) =>
        s.scopes.includes("note"),
      );
      let index = 0;
      const items: SlashMenuItem[] = [
        {
          name: t["com.myoxus.editor.toolbar.ask-ai"](),
          description: t["com.myoxus.ai.action.slash-description"](),
          icon: "AiIcon" as unknown as never,
          searchAlias: ["ai", "ki"],
          group: `0_AI@${index++}`,
          action: () => {
            const host = std.host;
            const panel = std.getOptional(AIPanelControllerIdentifier);
            if (panel) {
              panel.config = buildDefaultPanelConfig(host);
              panel.setState("input", host);
            } else {
              AIProvider.slots.requestOpenWithChat.next({
                host,
                docId: std.store.id,
              });
            }
          },
        },
        ...noteSpecs
          .filter((s) => SLASH_PRIMARY_FROM_ABOVE_IDS.has(s.id))
          .map<SlashMenuActionItem>((s) => ({
            ...toSlashAction(
              s,
              t,
              t["com.myoxus.ai.action.from-above"]({
                action: getCopilotActionLabel(s, t),
              }),
            ),
            group: `0_AI@${index++}`,
          })),
        ...noteSpecs
          .filter((s) => SLASH_PRIMARY_DIRECT_IDS.has(s.id))
          .map<SlashMenuActionItem>((s) => ({
            ...toSlashAction(s, t),
            group: `0_AI@${index++}`,
          })),
        {
          name: t["com.myoxus.ai.action.action-with-above"](),
          icon: "MoreHorizontalIcon" as unknown as never,
          searchAlias: ["ai", "ki"],
          group: `0_AI@${index++}`,
          subMenu: [
            ...noteSpecs
              .filter((s) => SLASH_ACTION_WITH_ABOVE_SUB_IDS.has(s.id))
              .map((s) => toSlashSubMenu(s, t)),
            ...noteSpecs
              .filter((s) => SLASH_ACTION_WITH_ABOVE_ACTION_IDS.has(s.id))
              .map((s) => toSlashAction(s, t)),
          ],
        },
      ];
      return items;
    },
  });
}

/** Lifecycle watcher wiring AI actions into code block toolbars. */
export class AICodeBlockWatcher extends LifeCycleWatcher {
  static override key = "myoxus-ai-code-watcher";

  override mounted(): void {
    super.mounted();
    const { view } = this.std;
    view.viewUpdated.subscribe((payload) => {
      if (payload.type !== "widget" || payload.method !== "add") return;
      const component = payload.view;
      if (component instanceof MyoxusCodeToolbarWidget) {
        setupCodeToolbarAIEntry(component);
      }
    });
  }
}

function insertSpaceAtSelection(host: EditorHost): void {
  const textSelection = host.selection.find(TextSelection);
  if (!textSelection || !textSelection.isCollapsed()) return;
  const blockComponent = host.view.getBlock(textSelection.from.blockId);
  if (!blockComponent) return;
  const richText = blockComponent.querySelector("rich-text") as RichText | null;
  richText?.inlineEditor?.insertText(
    { index: textSelection.from.index, length: 0 },
    " ",
  );
}

/**
 * Lifecycle watcher for Edgeless root: initializes default AIPanelController
 * config and binds the IME-safe Space-on-empty-paragraph inline Copilot trigger.
 */
export class AIEdgelessRootWatcher extends LifeCycleWatcher {
  static override key = "myoxus-ai-edgeless-root-watcher";

  override mounted(): void {
    super.mounted();
    const panel = this.std.getOptional(AIPanelControllerIdentifier);
    if (panel && !panel.config) {
      panel.config = buildDefaultPanelConfig(this.std.host);
    }

    this.std.event.add("keyDown", (ctx) => {
      if (this.std.store.readonly) return false;
      const raw = ctx.get("keyboardState").raw;
      if (
        raw.isComposing ||
        raw.keyCode === 229 ||
        raw.key !== " " ||
        raw.ctrlKey ||
        raw.metaKey ||
        raw.altKey
      ) {
        return false;
      }
      const activePanel = this.std.getOptional(AIPanelControllerIdentifier);
      if (!activePanel) return false;

      // Space on an empty inline AI input inserts a literal space and closes the panel.
      if (activePanel.state === "input") {
        if ((activePanel.inputElement?.value.trim() ?? "") === "") {
          raw.preventDefault();
          insertSpaceAtSelection(this.std.host);
          activePanel.hide();
          return true;
        }
        return false;
      }

      if (activePanel.state !== "hidden") return false;
      const textSel = this.std.selection.find(TextSelection);
      if (!textSel || !textSel.isCollapsed() || textSel.from.index !== 0) {
        return false;
      }
      const model = this.std.store.getModelById(textSel.from.blockId);
      if (
        !model ||
        model.flavour !== "myoxus:paragraph" ||
        (model.text?.length ?? 0) > 0
      ) {
        return false;
      }
      const blockEl = this.std.host.view.getBlock(model.id);
      if (!blockEl) return false;

      raw.preventDefault();
      activePanel.config = buildDefaultPanelConfig(this.std.host);
      activePanel.setState("input", blockEl);
      return true;
    });
  }
}

export function getAIEdgelessRootWatcher(): typeof LifeCycleWatcher {
  return AIEdgelessRootWatcher;
}
