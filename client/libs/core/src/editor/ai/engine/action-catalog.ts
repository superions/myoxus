// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { MyoxusIconExportName } from "@myoxus/icons/names";
import {
  ActionPlacement,
  type ToolbarActions,
  type ToolbarContext,
  type ToolbarModuleConfig,
  ToolbarRegistryIdentifier,
} from "@virgultum/editor/shared/services";
import {
  type EditorHost,
  LifeCycleWatcher,
  TextSelection,
} from "@virgultum/editor/std";
import type { ExtensionType } from "@virgultum/editor/store";
import { SlashMenuConfigExtension } from "@virgultum/editor/widgets/slash-menu";

import type { AIItemGroupConfig } from "../conversation/types";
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
    id: "fix-spelling",
    group: "edit",
    scopes: ["note", "selection", "canvas"],
    label: "Fix spelling & grammar",
    testId: "action-fix-spelling",
    icon: "ImproveWritingIcon",
    actionKey: "fixSpelling",
    promptKey: "Fix spelling for it",
    outputMode: "replace",
  },
  {
    id: "make-longer",
    group: "edit",
    scopes: ["note", "selection"],
    label: "Make longer",
    testId: "action-make-longer",
    icon: "LongerIcon",
    actionKey: "makeLonger",
    promptKey: "Make it longer",
    outputMode: "replace",
  },
  {
    id: "make-shorter",
    group: "edit",
    scopes: ["note", "selection"],
    label: "Make shorter",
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
    label: "Change tone",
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
    scopes: ["note", "selection"],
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
  const toMenuItems = (ctx: ToolbarContext): ToolbarActions =>
    groups
      .map((group, groupIdx) => ({
        id: `${id}:${groupIdx}:${group.name}`,
        actions: group.items
          .filter(
            (item) =>
              !item.showWhen || item.showWhen(ctx.chain, "edgeless", ctx.host),
          )
          .map((item) =>
            item.subItem?.length
              ? {
                  id: item.testId ?? item.name,
                  label: item.name,
                  icon: (item.iconName ?? "AiIcon") as MyoxusIconExportName,
                  control: {
                    type: "menu" as const,
                    items: item.subItem.map((sub) => ({
                      id: sub.testId ?? sub.type,
                      label: sub.type,
                      run: (runCtx: ToolbarContext) =>
                        sub.handler?.(runCtx.host),
                    })),
                  },
                }
              : {
                  id: item.testId ?? item.name,
                  label: item.name,
                  icon: (item.iconName ?? "AiIcon") as MyoxusIconExportName,
                  run: (runCtx: ToolbarContext) => item.handler?.(runCtx.host),
                },
          ),
      }))
      .filter((group) => group.actions.length > 0);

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
          items: toMenuItems(ctx),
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

/** Registers the AI action entries inside the Virgultum Slash Menu. */
export function AiSlashMenuConfigExtension(): ExtensionType {
  return SlashMenuConfigExtension("myoxus-ai-slash", {
    items: ({ std }) => {
      if (std.store.readonly) return [];
      return [
        {
          name: "Ask AI",
          description: "Ask Myoxus Copilot",
          icon: "AiIcon" as unknown as never,
          group: "0_AI@0",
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
        ...COPILOT_ACTION_CATALOG.filter(
          (spec) => spec.scopes.includes("note") && !spec.subChoices,
        ).map((spec, idx) => ({
          name: spec.label,
          icon: spec.icon as unknown as never,
          group: `0_AI@${idx + 1}` as const,
          action: () => executeCopilotAction(std.host, spec),
        })),
      ];
    },
  });
}

/** Lifecycle watcher wiring AI actions into code block toolbars. */
export class AICodeBlockWatcher extends LifeCycleWatcher {
  static override key = "myoxus-ai-code-watcher";

  override mounted(): void {
    void this.std.getOptional(ToolbarRegistryIdentifier);
  }
}

/**
 * Lifecycle watcher for Edgeless root: initializes default AIPanelController
 * config and binds the Space-on-empty-paragraph inline Copilot trigger.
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
      if (raw.key !== " " || raw.ctrlKey || raw.metaKey || raw.altKey) {
        return false;
      }
      const textSel = this.std.selection.find(TextSelection);
      if (!textSel || !textSel.isCollapsed()) return false;
      const model = this.std.store.getModelById(textSel.from.blockId);
      if (
        !model ||
        model.flavour !== "myoxus:paragraph" ||
        (model.text?.length ?? 0) > 0
      ) {
        return false;
      }
      const activePanel = this.std.getOptional(AIPanelControllerIdentifier);
      if (!activePanel || activePanel.state !== "hidden") return false;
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
