// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { MyoxusIconExportName } from "@myoxus/icons/names";
import { deleteTextCommand } from "@virgultum/content/inlines";
import {
  focusTextModel,
  openTemplateFieldPicker,
} from "@virgultum/content/rich-text";
import {
  copySelectedModelsCommand,
  deleteSelectedModelsCommand,
  draftSelectedModelsCommand,
  duplicateSelectedModelsCommand,
  getBlockSelectionsCommand,
  getImageSelectionsCommand,
  getSelectedBlocksCommand,
  getSelectedModelsCommand,
  getTextSelectionCommand,
} from "@virgultum/core/commands";
import {
  EmbedLinkedDocBlockSchema,
  EmbedSyncedDocBlockSchema,
} from "@virgultum/core/models";
import { BlockSelection, BlockViewIdentifier } from "@virgultum/core/runtime";
import {
  ActionPlacement,
  EditorI18nProvider,
  MyoxusHostServiceIdentifier,
  type ToolbarAction,
  type ToolbarActionGenerator,
  type ToolbarActionGroup,
  type ToolbarContext,
  editorMessage,
  templateRepeatActions,
  templateRepeatLabel,
  templateVariableLabel,
  textProtectionMessages,
} from "@virgultum/core/services";
import { toDraftModel } from "@virgultum/core/store";
import { editorToast } from "@virgultum/core/utils";
import {
  convertSelectedBlocksToLinkedDoc,
  getTitleFromSelectedModels,
  notifyDocCreated,
  promptDocTitle,
} from "@virgultum/embeds/blocks";

const TEMPLATE_TEXT_FLAVOURS = new Set(["myoxus:paragraph", "myoxus:list"]);
const PROTECTABLE_FLAVOURS = new Set([
  "myoxus:paragraph",
  "myoxus:list",
  "myoxus:callout",
]);

function queryModels(
  ctx: ToolbarContext,
  types: ("text" | "block" | "image")[],
  mode: "flat" | "highest",
) {
  const [ok, payload] = ctx.chain
    .pipe(getSelectedModelsCommand, { types, mode })
    .run();
  return { ok, models: payload.selectedModels ?? [] };
}

function hostService(ctx: ToolbarContext) {
  return ctx.std.getOptional(MyoxusHostServiceIdentifier);
}

function readProtectionMode(
  props: Record<string, unknown>,
): string | undefined {
  const value = "textProtection" in props ? props.textProtection : undefined;
  return typeof value === "string" ? value : undefined;
}

function withHistoryCheckpoint(ctx: ToolbarContext, mutate: () => void): void {
  ctx.store.captureSync();
  mutate();
  ctx.store.captureSync();
}

function makeMoreGroup(
  id: string,
  when: (ctx: ToolbarContext) => boolean,
  actions: ToolbarAction[],
): ToolbarActionGroup {
  return { placement: ActionPlacement.More, id, when, actions };
}

function makeLabeledAction(
  id: string,
  icon: MyoxusIconExportName,
  i18nKey: string,
  fallback: string,
  extra: Omit<ToolbarAction, "id" | "icon" | "label">,
): ToolbarAction {
  return {
    id,
    icon,
    label: editorMessage(i18nKey, fallback),
    ...extra,
  };
}

function restoreBlockEditorFocus(ctx: ToolbarContext, blockId: string): void {
  const doc = ctx.std.host.ownerDocument;
  const blockView = ctx.std.view.getBlock(blockId);
  const anchorNode = doc.getSelection()?.anchorNode ?? null;
  if (!blockView?.contains(anchorNode)) return;

  const activeEl = doc.activeElement;
  if (
    activeEl?.matches("input,textarea,select") &&
    !blockView.contains(activeEl)
  ) {
    return;
  }
  blockView
    .closest<HTMLElement>('[contenteditable="true"]')
    ?.focus({ preventScroll: true });
  focusTextModel(ctx.std, blockId);
}

function resolveProtectionCopy(mode: string | undefined) {
  if (mode === "fixed") {
    return {
      label: textProtectionMessages.fixed,
      tooltip: textProtectionMessages.fixedDescription,
    };
  }
  return {
    label:
      mode === "source"
        ? textProtectionMessages.unprotect
        : textProtectionMessages.protect,
    tooltip: textProtectionMessages.sourceDescription,
  };
}

export function createTemplateVariableAction(): ToolbarActionGenerator {
  const docFields = editorMessage(
    "com.myoxus.editor.field.document-fields",
    "Document fields",
  );

  return {
    id: "d.template-variable",
    when: (ctx) =>
      !ctx.readonly && Boolean(hostService(ctx)?.openTemplateVariablePicker),
    generate(ctx) {
      const { ok, models } = queryModels(ctx, ["text", "block"], "flat");
      if (!ok || models.length !== 1) return null;
      const target = models[0];
      if (!target.text || !TEMPLATE_TEXT_FLAVOURS.has(target.flavour)) {
        return null;
      }
      if (readProtectionMode(target.props) === "fixed") return null;

      const bridge = hostService(ctx);
      if (!bridge?.openTemplateVariablePicker) return null;

      return {
        label: bridge.isTemplateDocument() ? templateVariableLabel : docFields,
        icon: "TextTypeIcon",
        run: (_ctx, anchor) => {
          if (anchor) openTemplateFieldPicker(ctx.std, target);
        },
      };
    },
  };
}

export function createTemplateRepeatAction(): ToolbarActionGenerator {
  return {
    id: "d.template-repeat",
    when: (ctx) =>
      !ctx.readonly && Boolean(hostService(ctx)?.isTemplateDocument()),
    generate(ctx) {
      const { ok, models } = queryModels(ctx, ["text", "block"], "flat");
      if (!ok || models.length !== 1) return null;
      const target = models[0];
      if (
        ctx.store.hasFixedText(target) ||
        !TEMPLATE_TEXT_FLAVOURS.has(target.flavour)
      ) {
        return null;
      }

      const verifyLiveWritable = () => {
        if (!ctx.std.host.isConnected || ctx.store.readonly) return false;
        if (ctx.store.hasFixedText(target)) return false;
        if (ctx.store.getModelById(target.id) !== target) return false;
        if (!hostService(ctx)?.isTemplateDocument()) return false;
        const live = queryModels(ctx, ["text", "block"], "flat");
        return live.ok && live.models.length === 1 && live.models[0] === target;
      };

      return {
        label: templateRepeatLabel,
        icon: "RefreshCwIcon",
        control: {
          type: "menu",
          onClose: () => {
            if (verifyLiveWritable()) restoreBlockEditorFocus(ctx, target.id);
          },
          items: templateRepeatActions({
            i18n: ctx.std.getOptional(EditorI18nProvider) ?? undefined,
            canWrite: verifyLiveWritable,
            unit: () => ({
              binding:
                "repeat" in target.props ? target.props.repeat : undefined,
              texts: [target.text?.toString() ?? ""],
              leaf: target.children.length === 0,
            }),
            change: (repeat) =>
              withHistoryCheckpoint(ctx, () => {
                if (repeat === undefined) {
                  ctx.store.updateBlock(target, () => {
                    Reflect.deleteProperty(target.props, "repeat");
                  });
                } else {
                  ctx.store.updateBlock(target, { repeat });
                }
              }),
          }),
        },
      };
    },
  };
}

export function createTextProtectionAction(): ToolbarActionGenerator {
  return {
    id: "d.text-protection",
    generate(ctx) {
      const { ok, models } = queryModels(ctx, ["text", "block"], "flat");
      if (!ok || models.length !== 1) return null;
      const target = models[0];
      if (!PROTECTABLE_FLAVOURS.has(target.flavour)) return null;

      const mode = readProtectionMode(target.props);
      if (mode !== undefined && mode !== "source" && mode !== "fixed") {
        return null;
      }

      const isFixed = mode === "fixed";
      if (
        !isFixed &&
        (ctx.readonly || !hostService(ctx)?.isTemplateDocument())
      ) {
        return null;
      }

      const copy = resolveProtectionCopy(mode);
      return {
        ...copy,
        icon: "LockIcon",
        disabled: ctx.readonly || isFixed,
        active: mode === "source" || isFixed,
        run() {
          const liveMode = readProtectionMode(target.props);
          if (
            ctx.store.readonly ||
            ctx.store.getModelById(target.id) !== target ||
            liveMode !== mode ||
            liveMode === "fixed" ||
            !hostService(ctx)?.isTemplateDocument()
          ) {
            return;
          }
          withHistoryCheckpoint(ctx, () => {
            ctx.store.updateBlock(target, () => {
              if (mode === "source") {
                Reflect.deleteProperty(target.props, "textProtection");
              } else {
                Reflect.set(target.props, "textProtection", "source");
              }
            });
          });
          focusTextModel(ctx.std, target.id);
        },
      };
    },
  };
}

export function createBuildingBlockGroup(): ToolbarActionGroup {
  return makeMoreGroup(
    "b.building-block",
    (ctx) =>
      !ctx.readonly && Boolean(hostService(ctx)?.openBuildingBlockPicker),
    [
      makeLabeledAction(
        "insert-building-block",
        "TemplateIcon",
        "com.myoxus.templates.blocks.insert",
        "Insert building block…",
        {
          run: (ctx) => hostService(ctx)?.openBuildingBlockPicker?.(ctx.std),
        },
      ),
      makeLabeledAction(
        "save-building-block-selection",
        "TemplateIcon",
        "com.myoxus.templates.blocks.save-selection",
        "Save selection as building block…",
        {
          when: (ctx) => Boolean(hostService(ctx)?.saveBuildingBlockSelection),
          run: (ctx) => hostService(ctx)?.saveBuildingBlockSelection?.(ctx.std),
        },
      ),
    ],
  );
}

async function runLinkedDocCreation(
  ctx: ToolbarContext,
  drafts: Parameters<typeof convertSelectedBlocksToLinkedDoc>[2],
  initialTitle: string | undefined,
): Promise<void> {
  const title = await promptDocTitle(ctx.std, initialTitle);
  if (title === null) return;
  const created = await convertSelectedBlocksToLinkedDoc(
    ctx.std,
    ctx.store,
    drafts,
    title,
  );
  if (!created) return;
  notifyDocCreated(ctx.std);

  const telemetry = {
    segment: "doc" as const,
    page: "doc editor" as const,
    module: "toolbar" as const,
    control: "create linked doc" as const,
    type: "embed-linked-doc" as const,
  };
  ctx.track("DocCreated", telemetry);
  ctx.track("LinkedDocCreated", telemetry);
}

export function createLinkedDocConversionAction(): ToolbarAction {
  const embedFlavours = [
    EmbedLinkedDocBlockSchema.model.flavour,
    EmbedSyncedDocBlockSchema.model.flavour,
  ];

  return {
    id: "f.convert-to-linked-doc",
    icon: "LinkedPageIcon",
    tooltip: editorMessage(
      "com.myoxus.editor.toolbar.create-linked-doc",
      "Create Linked Doc",
    ),
    when(ctx) {
      if (ctx.store.readonly) return false;
      if (
        embedFlavours.some((f) => !ctx.std.getOptional(BlockViewIdentifier(f)))
      ) {
        return false;
      }
      const { ok, models } = queryModels(ctx, ["block", "text"], "flat");
      return (
        ok &&
        models.length > 0 &&
        models.every((item) => !ctx.store.hasFixedText(item))
      );
    },
    run(ctx) {
      const [ready, data] = ctx.chain
        .pipe(getSelectedModelsCommand, {
          types: ["block", "text"],
          mode: "flat",
        })
        .pipe(draftSelectedModelsCommand)
        .run();
      const selected = data.selectedModels ?? [];
      if (
        !ready ||
        !data.draftedModels ||
        selected.length === 0 ||
        ctx.store.readonly ||
        selected.some((item) => ctx.store.hasFixedText(item))
      ) {
        return;
      }

      ctx.selection.clear();
      const suggested = getTitleFromSelectedModels(selected.map(toDraftModel));
      runLinkedDocCreation(ctx, data.draftedModels, suggested).catch(
        console.error,
      );
    },
  };
}

export function createClipboardGroup(): ToolbarActionGroup {
  return makeMoreGroup("a.clipboard", (ctx) => !ctx.flags.isNative(), [
    makeLabeledAction("copy", "CopyIcon", "Copy", "Copy", {
      run(ctx) {
        const [ok] = ctx.chain
          .pipe(getSelectedModelsCommand)
          .pipe(draftSelectedModelsCommand)
          .pipe(copySelectedModelsCommand)
          .run();
        if (ok) {
          editorToast(
            ctx.host,
            editorMessage("Copied to clipboard", "Copied to clipboard"),
          );
        }
      },
    }),
    makeLabeledAction(
      "duplicate",
      "DuplicateIcon",
      "com.myoxus.editor.keyboard.duplicate",
      "Duplicate",
      {
        run(ctx) {
          ctx.store.captureSync();
          const [hasText, { selectedBlocks = [] }] = ctx.chain
            .pipe(getTextSelectionCommand)
            .pipe(getSelectedBlocksCommand, {
              types: ["text"],
              mode: "highest",
            })
            .run();

          if (hasText && selectedBlocks.length > 0) {
            ctx.selection.setGroup(
              "note",
              selectedBlocks.map((b) =>
                ctx.selection.create(BlockSelection, { blockId: b.model.id }),
              ),
            );
          }

          ctx.chain
            .pipe(getSelectedModelsCommand, {
              types: ["block", "image"],
              mode: "highest",
            })
            .pipe(duplicateSelectedModelsCommand)
            .run();
        },
      },
    ),
  ]);
}

export function createDeleteGroup(): ToolbarActionGroup {
  return makeMoreGroup("c.delete", (ctx) => !ctx.flags.isNative(), [
    makeLabeledAction("delete", "DeleteIcon", "Delete", "Delete", {
      variant: "destructive",
      disabled: (ctx) =>
        ctx.store.readonly ||
        queryModels(ctx, ["text", "block", "image"], "highest").models.some(
          (m) => ctx.store.hasFixedText(m),
        ),
      run(ctx) {
        if (
          ctx.chain
            .pipe(getTextSelectionCommand)
            .pipe(deleteTextCommand)
            .run()[0]
        ) {
          return;
        }
        ctx.chain
          .tryAll((branch) => [
            branch.pipe(getBlockSelectionsCommand),
            branch.pipe(getImageSelectionsCommand),
          ])
          .pipe(getSelectedModelsCommand)
          .pipe(deleteSelectedModelsCommand)
          .run();
      },
    }),
  ]);
}
