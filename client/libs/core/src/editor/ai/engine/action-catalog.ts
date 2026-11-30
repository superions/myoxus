// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { MyoxusCodeToolbarWidget } from "@virgultum/editor/blocks/code";
import { ImageBlockModel } from "@virgultum/editor/model";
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
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import type { ExtensionType } from "@virgultum/editor/store";
import {
  type SlashMenuActionItem,
  SlashMenuConfigExtension,
  type SlashMenuContext,
  type SlashMenuItem,
  type SlashMenuSubMenu,
} from "@virgultum/editor/widgets/slash-menu";

import { sourceMindmapSelection } from "../actions/mindmap-source";
import type { AIItemGroupConfig } from "../conversation/types";
import { setupCodeToolbarAIEntry } from "../entries/code-toolbar/code-toolbar-actions";
import { aiToolbarActions } from "../entries/toolbar-actions";
import { AIPanelControllerIdentifier } from "../widgets/ai-panel/controller";
import { buildDefaultPanelConfig, executeCopilotAction } from "./action-runner";
import { extractSelectedContent } from "./editor-context";
import { AIProvider } from "./runtime";
import {
  type CopilotActionScope,
  type CopilotActionSpec,
  TRANSLATION_LANGUAGES,
  WRITING_TONES,
} from "./types";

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
  return selected.length === 1 && selected[0] instanceof ImageBlockModel;
}

function hasSelectedMindmap(host: EditorHost): boolean {
  const gfx = host.std.getOptional(GfxControllerIdentifier);
  const selected = gfx?.selection.selectedElements ?? [];
  return selected.length === 1 && sourceMindmapSelection(selected[0]) !== null;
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
    testId: "action-summary",
    icon: "AiOutlineIcon",
    actionKey: "summary",
    promptKey: "Summary",
    outputMode: "stream-text",
  },
  {
    id: "explain",
    group: "review",
    scopes: ["canvas", "note", "selection"],
    label: "Explain this",
    testId: "action-explain",
    icon: "ExplainIcon",
    actionKey: "explain",
    promptKey: "Explain this",
    outputMode: "stream-text",
  },
  {
    id: "explain-image",
    group: "review",
    scopes: ["image", "canvas"],
    label: "Explain this image",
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
    testId: "action-improve-writing",
    icon: "ImproveWritingIcon",
    actionKey: "improveWriting",
    promptKey: "Improve writing for it",
    outputMode: "replace",
  },
  {
    id: "improve-grammar",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Fix grammar",
    testId: "action-fix-grammar",
    icon: "ImproveWritingIcon",
    actionKey: "improveGrammar",
    promptKey: "Improve grammar for it",
    outputMode: "replace",
  },
  {
    id: "fix-spelling",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Fix spelling",
    testId: "action-fix-spelling",
    icon: "ImproveWritingIcon",
    actionKey: "fixSpelling",
    promptKey: "Fix spelling for it",
    outputMode: "replace",
  },
  {
    id: "create-headings",
    group: "edit",
    scopes: ["note", "selection"],
    label: "Create headings",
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
    testId: "action-make-longer",
    icon: "LongerIcon",
    actionKey: "makeLonger",
    promptKey: "Make it longer",
    outputMode: "replace",
  },
  {
    id: "make-shorter",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Make it shorter",
    testId: "action-make-shorter",
    icon: "ShorterIcon",
    actionKey: "makeShorter",
    promptKey: "Make it shorter",
    outputMode: "replace",
  },
  {
    id: "translate",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Translate to",
    testId: "action-translate",
    icon: "LanguageIcon",
    actionKey: "translate",
    promptKey: "Translate to",
    outputMode: "replace",
    subChoices: TRANSLATION_LANGUAGES.map((lang) => ({
      key: lang,
      label: lang,
      testId: `action-translate-${lang.toLowerCase().replace(/\s+/g, "-")}`,
      paramKey: "lang" as const,
    })),
  },
  {
    id: "change-tone",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Change tone to",
    testId: "action-change-tone",
    icon: "ToneIcon",
    actionKey: "changeTone",
    promptKey: "Change tone to",
    outputMode: "replace",
    subChoices: WRITING_TONES.map((tone) => ({
      key: tone,
      label: tone,
      testId: `action-tone-${tone.toLowerCase()}`,
      paramKey: "tone" as const,
    })),
  },
  {
    id: "continue-writing",
    group: "draft",
    scopes: ["note", "selection", "canvas"],
    label: "Continue writing",
    testId: "action-continue-writing",
    icon: "PenIcon",
    actionKey: "continueWriting",
    promptKey: "Continue writing",
    outputMode: "insert",
  },
  {
    id: "write-outline",
    group: "draft",
    scopes: ["note", "selection", "canvas"],
    label: "Write outline",
    testId: "action-write-outline",
    icon: "AiOutlineIcon",
    actionKey: "writeOutline",
    promptKey: "Write outline",
    outputMode: "insert",
  },
  {
    id: "write-article",
    group: "draft",
    scopes: ["note", "selection", "canvas"],
    label: "Write an article",
    testId: "action-write-article",
    icon: "PenIcon",
    actionKey: "writeArticle",
    promptKey: "Write an article about this",
    outputMode: "insert",
  },
  {
    id: "write-twitter-post",
    group: "draft",
    scopes: ["note", "selection", "canvas"],
    label: "Write a twitter post",
    testId: "action-write-twitter-post",
    icon: "PenIcon",
    actionKey: "writeTwitterPost",
    promptKey: "Write a twitter about this",
    outputMode: "insert",
  },
  {
    id: "write-poem",
    group: "draft",
    scopes: ["note", "selection", "canvas"],
    label: "Write a poem",
    testId: "action-write-poem",
    icon: "PenIcon",
    actionKey: "writePoem",
    promptKey: "Write a poem about this",
    outputMode: "insert",
  },
  {
    id: "write-blog-post",
    group: "draft",
    scopes: ["note", "selection", "canvas"],
    label: "Write a blog post",
    testId: "action-write-blog-post",
    icon: "PenIcon",
    actionKey: "writeBlogPost",
    promptKey: "Write a blog post about this",
    outputMode: "insert",
  },
  {
    id: "brainstorm",
    group: "draft",
    scopes: ["note", "selection", "canvas"],
    label: "Brainstorm ideas",
    testId: "action-brainstorm",
    icon: "PenIcon",
    actionKey: "brainstorm",
    promptKey: "Brainstorm ideas about this",
    outputMode: "insert",
  },
  {
    id: "find-actions",
    group: "draft",
    scopes: ["note", "selection", "canvas"],
    label: "Find action items",
    testId: "action-find-actions",
    icon: "CheckBoxCheckLinearIcon",
    actionKey: "findActions",
    promptKey: "Find action items from it",
    outputMode: "insert",
  },
  {
    id: "brainstorm-mindmap",
    group: "generate",
    scopes: ["canvas", "note"],
    label: "Brainstorm mindmap",
    testId: "action-brainstorm-mindmap",
    icon: "MindmapIcon",
    actionKey: "brainstormMindmap",
    promptKey: "workflow:brainstorm",
    outputMode: "mindmap",
  },
  {
    id: "expand-mindmap",
    group: "generate",
    scopes: ["canvas"],
    label: "Expand mind map",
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
    testId: "action-regenerate-mindmap",
    icon: "MindmapIcon",
    actionKey: "brainstormMindmap",
    promptKey: "workflow:brainstorm",
    outputMode: "mindmap",
    regenerate: true,
    when: hasSelectedMindmap,
  },
  {
    id: "create-slides",
    group: "generate",
    scopes: ["canvas"],
    label: "Create presentation",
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
    testId: "action-make-it-real",
    icon: "MakeItRealIcon",
    actionKey: "makeItReal",
    promptKey: "Make it real",
    outputMode: "html",
    beta: true,
  },
  {
    id: "check-code-error",
    group: "review",
    scopes: ["selection"],
    label: "Check code error",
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
    testId: "action-explain-code",
    icon: "ExplainIcon",
    actionKey: "explainCode",
    promptKey: "Explain this code",
    outputMode: "stream-text",
  },
];

const GROUP_ORDER: ReadonlyArray<CopilotActionSpec["group"]> = [
  "review",
  "edit",
  "draft",
  "generate",
  "others",
];

/** Projects the declarative catalog into AIItemGroupConfig[] for a given scope. */
export function buildActionGroupsForScope(
  scope: CopilotActionScope,
  anchor?: HTMLElement | null,
): AIItemGroupConfig[] {
  const groups: AIItemGroupConfig[] = [];
  for (const groupName of GROUP_ORDER) {
    const specs = COPILOT_ACTION_CATALOG.filter(
      (s) => s.group === groupName && s.scopes.includes(scope),
    );
    if (specs.length === 0) continue;
    groups.push({
      name: groupName,
      items: specs.map((spec) => ({
        name: spec.label,
        testId: spec.testId,
        iconName: spec.icon,
        beta: spec.beta,
        showWhen: spec.when
          ? (_chain, _mode, host) => spec.when!(host)
          : undefined,
        handler: spec.subChoices
          ? undefined
          : (host: EditorHost) =>
              executeCopilotAction(host, spec, undefined, anchor),
        subItem: spec.subChoices?.map((choice) => ({
          type: choice.label,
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
      })),
    });
  }
  groups.push({
    name: "others",
    items: [
      {
        name: "Ask AI in chat",
        testId: "action-continue-in-chat",
        iconName: "AiIcon",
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
  });
  return groups;
}

function buildToolbarModuleForScope(
  id: string,
  scope: CopilotActionScope,
): ToolbarModuleConfig {
  const groups = buildActionGroupsForScope(scope);
  return {
    actions: [
      {
        id,
        placement: ActionPlacement.Start,
        score: 10,
        label: "Ask AI",
        showLabel: true,
        icon: "AiIcon",
        when: (ctx: ToolbarContext) => !ctx.store.readonly,
        control: (ctx: ToolbarContext) => ({
          type: "menu" as const,
          items: aiToolbarActions(ctx, groups),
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
    nameOverride?: string,
  ): SlashMenuActionItem => ({
    name: nameOverride ?? spec.label,
    icon: spec.icon as unknown as never,
    searchAlias: ["ai"],
    when: ({ std }: SlashMenuContext) =>
      !std.store.readonly && (!spec.when || spec.when(std.host)),
    action: ({ std }: SlashMenuContext) => executeCopilotAction(std.host, spec),
  });

  const toSlashSubMenu = (spec: CopilotActionSpec): SlashMenuSubMenu => ({
    name: spec.label,
    icon: spec.icon as unknown as never,
    searchAlias: ["ai"],
    when: ({ std }: SlashMenuContext) =>
      !std.store.readonly && (!spec.when || spec.when(std.host)),
    subMenu: (spec.subChoices ?? []).map<SlashMenuActionItem>((choice) => ({
      name: choice.label,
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
      const noteSpecs = COPILOT_ACTION_CATALOG.filter((s) =>
        s.scopes.includes("note"),
      );
      let index = 0;
      const items: SlashMenuItem[] = [
        {
          name: "Ask AI",
          description: "Ask Myoxus Copilot",
          icon: "AiIcon" as unknown as never,
          searchAlias: ["ai"],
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
            ...toSlashAction(s, `${s.label} from above`),
            group: `0_AI@${index++}`,
          })),
        ...noteSpecs
          .filter((s) => SLASH_PRIMARY_DIRECT_IDS.has(s.id))
          .map<SlashMenuActionItem>((s) => ({
            ...toSlashAction(s),
            group: `0_AI@${index++}`,
          })),
        {
          name: "Action with above",
          icon: "MoreHorizontalIcon" as unknown as never,
          searchAlias: ["ai"],
          group: `0_AI@${index++}`,
          subMenu: [
            ...noteSpecs
              .filter((s) => SLASH_ACTION_WITH_ABOVE_SUB_IDS.has(s.id))
              .map(toSlashSubMenu),
            ...noteSpecs
              .filter((s) => SLASH_ACTION_WITH_ABOVE_ACTION_IDS.has(s.id))
              .map((s) => toSlashAction(s)),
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
