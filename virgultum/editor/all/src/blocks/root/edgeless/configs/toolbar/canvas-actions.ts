// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { MyoxusIconExportName } from "@myoxus/icons/names";
import {
  EdgelessFrameManagerIdentifier,
  isFrameBlock,
} from "@virgultum/canvas/blocks";
import {
  ConnectorTool,
  createGroupCommand,
  createGroupFromSelectedCommand,
  ungroupCommand,
} from "@virgultum/canvas/gfx";
import {
  EdgelessCRUDIdentifier,
  getSurfaceBlock,
  getSurfaceComponent,
  isNoteBlock,
} from "@virgultum/canvas-runtime/surface";
import { replaceIdMiddleware } from "@virgultum/core/adapters";
import {
  AttachmentBlockModel,
  BookmarkBlockModel,
  ConnectorElementModel,
  DEFAULT_CONNECTOR_MODE,
  EmbedLinkedDocBlockSchema,
  EmbedLinkedDocModel,
  EmbedSyncedDocBlockSchema,
  EmbedSyncedDocModel,
  type FrameBlockModel,
  FrameBlockModel as FrameBlockModelClass,
  GroupElementModel,
  ImageBlockModel,
  NoteBlockModel,
  NoteDisplayMode,
  ParagraphBlockModel,
  isExternalEmbedModel,
} from "@virgultum/core/models";
import {
  Bound,
  getCommonBoundWithRotation,
} from "@virgultum/core/primitives/gfx";
import type { BlockComponent, EditorHost } from "@virgultum/core/runtime";
import {
  GfxBlockElementModel,
  type GfxModel,
  batchAddChildren,
  batchRemoveChildren,
  getGfxManagedOwner,
  isGfxGroupCompatibleModel,
} from "@virgultum/core/runtime/gfx";
import {
  ActionPlacement,
  DocModeProvider,
  type ElementLockEvent,
  type ToolbarAction,
  type ToolbarActions,
  type ToolbarContext,
  type ToolbarModuleConfig,
  blockCommentToolbarButton,
  editorMessage,
} from "@virgultum/core/services";
import { type Store, Text } from "@virgultum/core/store";
import {
  type ReorderingType,
  getBlockProps,
  matchModels,
} from "@virgultum/core/utils";
import {
  AttachmentBlockComponent,
  BookmarkBlockComponent,
  ImageBlockComponent,
  isExternalEmbedBlockComponent,
  notifyDocCreated,
  promptDocTitle,
} from "@virgultum/embeds/blocks";

import { EdgelessRootBlockComponent } from "../..";
import { EdgelessClipboardController } from "../../clipboard/clipboard";
import { duplicate } from "../../utils/clipboard-utils";
import {
  getElementProps,
  getSortedCloneElements,
  mapFrameIds,
  sortEdgelessElements,
} from "../../utils/clone-utils";
import { moveConnectors } from "../../utils/connector";
import { deleteElements } from "../../utils/crud";
import { buildAlignmentMenuControl } from "./align-actions";

const LINKED_CARD_SIZE = { width: 364, height: 390 } as const;

const REFRESHABLE_MODELS = [
  AttachmentBlockModel,
  BookmarkBlockModel,
  ImageBlockModel,
] as const;

const REFRESHABLE_VIEWS = [
  AttachmentBlockComponent,
  BookmarkBlockComponent,
  ImageBlockComponent,
] as const;

const LAYER_ORDER_SPECS: readonly (readonly [
  id: string,
  direction: ReorderingType,
  key: string,
  fallback: string,
  icon: MyoxusIconExportName,
])[] = [
  [
    "a.bring-to-front",
    "front",
    "com.myoxus.editor.toolbar.bring-to-front",
    "Bring to Front",
    "ArrowUpBigTopIcon",
  ],
  [
    "b.bring-forward",
    "forward",
    "com.myoxus.editor.toolbar.bring-forward",
    "Bring Forward",
    "ArrowUpBigIcon",
  ],
  [
    "c.send-backward",
    "backward",
    "com.myoxus.editor.toolbar.send-backward",
    "Send Backward",
    "ArrowDownBigIcon",
  ],
  [
    "c.send-to-back",
    "back",
    "com.myoxus.editor.toolbar.send-to-back",
    "Send to Back",
    "ArrowDownBigBottomIcon",
  ],
];

function canvasAction(
  id: string,
  icon: MyoxusIconExportName,
  i18nKey: string,
  fallback: string,
  spec: Omit<ToolbarAction, "id" | "icon" | "label"> = {},
): ToolbarAction {
  return {
    id,
    icon,
    label: editorMessage(i18nKey, fallback),
    ...spec,
  };
}

function findEdgelessRoot(
  ctx: ToolbarContext,
): EdgelessRootBlockComponent | undefined {
  const root = ctx.store.root;
  if (!root) return undefined;
  const view = ctx.view.getBlock(root.id);
  return ctx.matchBlock(view, EdgelessRootBlockComponent) ? view : undefined;
}

function createEmptyDocument(
  store: Store,
  title: string | undefined,
  onReady: (pageId: string, surfaceId: string) => void,
): void {
  store.load(() => {
    const pageId = store.addBlock("myoxus:page", { title: new Text(title) });
    const surfaceId = store.addBlock("myoxus:surface", {}, pageId);
    onReady(pageId, surfaceId);
  });
}

function cloneNoteToStandaloneDoc(
  sourceStore: Store,
  note: NoteBlockModel,
  title?: string,
): Store | undefined {
  const transformer = sourceStore.getTransformer([
    replaceIdMiddleware(sourceStore.workspace.idGenerator),
  ]);
  const snapshot = transformer.blockToSnapshot(note);
  if (!snapshot) return undefined;

  snapshot.props.displayMode = NoteDisplayMode.DocAndEdgeless;
  const createdStore = sourceStore.workspace
    .createDoc()
    .getStore({ id: sourceStore.id });
  createEmptyDocument(createdStore, title, (pageId) => {
    transformer
      .snapshotToBlock(snapshot, createdStore, pageId)
      .catch(console.error);
  });
  return createdStore;
}

async function cloneCanvasModelsToDoc(
  host: EditorHost,
  models: GfxModel[],
  title?: string,
): Promise<Store> {
  const transformer = host.store.getTransformer();
  const createdStore = host.store.workspace.createDoc().getStore();
  try {
    let pageId = "";
    let surfaceId = "";
    createEmptyDocument(createdStore, title, (pId, sId) => {
      pageId = pId;
      surfaceId = sId;
    });

    const targetSurface = getSurfaceBlock(createdStore);
    if (!targetSurface || !pageId || !surfaceId) {
      throw new Error("Failed to initialize target linked document surface");
    }

    const idTable = new Map<string, string>();
    const mermaidOwnedIds: Array<{
      elementId: string;
      oldOwnerId: string;
    }> = [];
    const deferredConnectors: Array<{
      elementId: string;
      source?: { id?: string; position?: [number, number] };
      target?: { id?: string; position?: [number, number] };
    }> = [];

    for (const model of sortEdgelessElements(models)) {
      let nextId = model.id;
      if (model instanceof GfxBlockElementModel) {
        if (
          isNoteBlock(model) ||
          (!isFrameBlock(model) && model.children.length > 0)
        ) {
          const snap = transformer.blockToSnapshot(model);
          if (!snap) {
            throw new Error(
              `Failed to serialize canvas block ${model.flavour} (${model.id})`,
            );
          }
          const parentId = isNoteBlock(model) ? pageId : surfaceId;
          const created = await transformer.snapshotToBlock(
            snap,
            createdStore,
            parentId,
          );
          if (!created) {
            throw new Error(`Failed to clone block ${snap.id} into linked doc`);
          }
          nextId = created.id;
        } else {
          const props = getBlockProps(model);
          if (isFrameBlock(model) || isGfxGroupCompatibleModel(model)) {
            mapFrameIds(props as FrameBlockModel["props"], idTable);
          }
          nextId = createdStore.addBlock(model.flavour, props, surfaceId);
        }
      } else {
        const pendingSource =
          model instanceof ConnectorElementModel &&
          model.source.id &&
          !idTable.has(model.source.id)
            ? { ...model.source }
            : undefined;
        const pendingTarget =
          model instanceof ConnectorElementModel &&
          model.target.id &&
          !idTable.has(model.target.id)
            ? { ...model.target }
            : undefined;
        nextId = targetSurface.addElement(getElementProps(model, idTable));
        if (pendingSource || pendingTarget) {
          deferredConnectors.push({
            elementId: nextId,
            source: pendingSource,
            target: pendingTarget,
          });
        }
        const clonedEl = targetSurface.getElementById(nextId);
        if (clonedEl && "yMap" in model && model.yMap) {
          for (const [key, value] of model.yMap.entries()) {
            if (key.startsWith("mermaid")) {
              clonedEl.yMap.set(key, value);
              if (key === "mermaidOwnerId" && typeof value === "string") {
                mermaidOwnedIds.push({
                  elementId: nextId,
                  oldOwnerId: value,
                });
              }
            }
          }
        }
      }
      idTable.set(model.id, nextId);
    }

    for (const { elementId, source, target } of deferredConnectors) {
      const patch: Record<string, unknown> = {};
      if (source?.id) {
        const mapped = idTable.get(source.id);
        if (mapped) patch.source = { ...source, id: mapped };
      }
      if (target?.id) {
        const mapped = idTable.get(target.id);
        if (mapped) patch.target = { ...target, id: mapped };
      }
      if (Object.keys(patch).length > 0) {
        targetSurface.updateElement(elementId, patch);
      }
    }

    for (const { elementId, oldOwnerId } of mermaidOwnedIds) {
      const mappedOwnerId = idTable.get(oldOwnerId);
      if (mappedOwnerId) {
        targetSurface
          .getElementById(elementId)
          ?.yMap.set("mermaidOwnerId", mappedOwnerId);
      }
    }

    createdStore.resetHistory();
    host.std.get(DocModeProvider).setPrimaryMode("edgeless", createdStore.id);
    return createdStore;
  } catch (err) {
    host.store.workspace.removeDoc(createdStore.id);
    throw err;
  }
}

function canArrangeModels(models: readonly GfxModel[]): boolean {
  if (models.length < 2) return false;
  if (models.some((m) => Boolean(getGfxManagedOwner(m)))) return false;
  return models.some((m) => !(m instanceof ConnectorElementModel));
}

function emitLockEvent(
  ctx: ToolbarContext,
  model: GfxModel,
  control: ElementLockEvent["control"],
): void {
  const kind =
    "type" in model
      ? model.type
      : (model.flavour.split(":")[1] ?? model.flavour);
  ctx.track("EdgelessElementLocked", { control, type: kind });
}

function emitLinkedDocMetrics(
  ctx: ToolbarContext,
  cardType: "embed-linked-doc" | "embed-synced-doc",
  sourceAction: "turn into linked doc" | "create linked doc",
): void {
  ctx.track("CanvasElementAdded", { control: "context-menu", type: cardType });
  ctx.track("DocCreated", { control: sourceAction, type: "embed-linked-doc" });
  ctx.track("LinkedDocCreated", {
    control: sourceAction,
    type: "embed-linked-doc",
    other: "new doc",
  });
}

function isSelectionBlockedByFixedText(
  ctx: ToolbarContext,
  models: readonly GfxModel[],
): boolean {
  return ctx.store.readonly || models.some((m) => ctx.store.hasFixedText(m.id));
}

function isRefreshableSurfaceModel(model: GfxModel): boolean {
  return (
    isExternalEmbedModel(model) ||
    REFRESHABLE_MODELS.some((ctor) => model instanceof ctor)
  );
}

function triggerViewRefresh(view: BlockComponent | null): void {
  if (!view) return;
  if (
    isExternalEmbedBlockComponent(view) ||
    REFRESHABLE_VIEWS.some((ctor) => view instanceof ctor)
  ) {
    (view as unknown as { refreshData: () => void }).refreshData();
  }
}

function frameCurrentSelection(ctx: ToolbarContext): void {
  const frame = ctx.std
    .get(EdgelessFrameManagerIdentifier)
    .createFrameOnSelected();
  if (!frame) return;
  getSurfaceComponent(ctx.std)?.fitToViewport(Bound.deserialize(frame.xywh));
  ctx.track("CanvasElementAdded", { control: "context-menu", type: "frame" });
}

function reorderLayerIndices(
  ctx: ToolbarContext,
  models: readonly GfxModel[],
  direction: ReorderingType,
): void {
  for (const model of models) {
    const targetIndex = ctx.gfx.layer.getReorderedIndex(model, direction);
    if (model instanceof GfxBlockElementModel) {
      ctx.store.transact(() => {
        model.index = targetIndex;
      });
    } else {
      model.index = targetIndex;
    }
  }
}

function detachFromGroup(ctx: ToolbarContext): void {
  const models = ctx.getSurfaceModels();
  if (models.length !== 1) return;
  const target = models[0];
  if (target.isLocked() || !ctx.matchModel(target.group, GroupElementModel)) {
    return;
  }

  const enclosing = target.group;
  batchRemoveChildren(enclosing, [target]);
  target.index = ctx.gfx.layer.generateIndex();
  if (enclosing.group instanceof GroupElementModel) {
    batchAddChildren(enclosing.group, [target]);
  }
}

function lockSelectionSet(ctx: ToolbarContext): void {
  const selected = ctx.getSurfaceModels();
  if (selected.length === 0) return;

  const owners = Array.from(
    new Set(selected.map((m) => getGfxManagedOwner(m) ?? m)),
  );
  const topOwner = owners.reduce((shallow, candidate) =>
    candidate.groups.length < shallow.groups.length ? candidate : shallow,
  );
  const others = owners.filter((m) => m !== topOwner);

  ctx.store.captureSync();
  for (const item of others) {
    if (item.group) batchRemoveChildren(item.group, [item]);
    if (topOwner.group) batchAddChildren(topOwner.group, [item]);
  }

  if (others.length === 0) {
    topOwner.lock();
    ctx.gfx.selection.set({ editing: false, elements: [topOwner.id] });
    emitLockEvent(ctx, topOwner, "lock");
    return;
  }

  const [, { groupId }] = ctx.command.exec(createGroupCommand, {
    elements: [topOwner, ...others],
  });
  const groupModel = groupId
    ? ctx.std.get(EdgelessCRUDIdentifier).getElementById(groupId)
    : null;
  if (groupModel && groupId) {
    groupModel.lock();
    ctx.gfx.selection.set({ editing: false, elements: [groupId] });
    emitLockEvent(ctx, groupModel, "group-lock");
    return;
  }

  for (const item of owners) {
    item.lock();
    emitLockEvent(ctx, item, "lock");
  }
  ctx.gfx.selection.set({
    editing: false,
    elements: owners.map((m) => m.id),
  });
}

function unlockSelectionSet(ctx: ToolbarContext): void {
  const selected = ctx.getSurfaceModels();
  if (selected.length === 0) return;

  const owners = new Set(selected.map((m) => getGfxManagedOwner(m) ?? m));
  ctx.store.captureSync();
  for (const owner of owners) {
    if (owner instanceof GroupElementModel) {
      ctx.command.exec(ungroupCommand, { group: owner });
    } else {
      owner.lockedBySelf = false;
    }
    emitLockEvent(ctx, owner, "unlock");
  }
}

async function turnNoteIntoSyncedDoc(
  ctx: ToolbarContext,
  note: NoteBlockModel,
): Promise<void> {
  let defaultTitle = "";
  for (const child of note.children) {
    if (matchModels(child, [ParagraphBlockModel])) {
      if (child.props.text.length === 0) continue;
      defaultTitle = child.props.text.toString();
      break;
    }
    break;
  }

  const title = await promptDocTitle(ctx.std, defaultTitle);
  if (
    title === null ||
    ctx.store.readonly ||
    ctx.store.getModelById(note.id) !== note ||
    ctx.store.hasFixedText(note)
  ) {
    return;
  }

  const surfaceId = findEdgelessRoot(ctx)?.surfaceBlockModel.id;
  if (!surfaceId) return;

  const targetStore = cloneNoteToStandaloneDoc(ctx.store, note, title);
  if (!targetStore) return;

  const crud = ctx.std.get(EdgelessCRUDIdentifier);
  const syncedCardId = crud.addBlock(
    EmbedSyncedDocBlockSchema.model.flavour,
    {
      xywh: note.xywh,
      style: "syncedDoc",
      pageId: targetStore.id,
      index: note.index,
    },
    surfaceId,
  );

  emitLinkedDocMetrics(ctx, "embed-synced-doc", "turn into linked doc");
  moveConnectors(note.id, syncedCardId, ctx.std);
  ctx.store.transact(() => {
    ctx.store.deleteBlock(note);
  });
  ctx.gfx.selection.set({ elements: [syncedCardId], editing: false });
}

async function turnCanvasSelectionIntoLinkedDoc(
  ctx: ToolbarContext,
  models: GfxModel[],
): Promise<void> {
  const title = await promptDocTitle(ctx.std);
  if (title === null) return;

  const root = findEdgelessRoot(ctx);
  const surface = root?.surfaceBlockModel;
  const surfaceId = surface?.id;
  if (!root || !surface || !surfaceId) return;

  // Verify models are still live after the async title prompt, then expand
  // frames/groups BEFORE checking fixed-text protection so protected children
  // inside selected frames/groups fail closed without partial doc creation.
  const liveModels = models.filter((model) =>
    model instanceof GfxBlockElementModel
      ? ctx.store.getBlock(model.id)?.model === model
      : surface.getElementById(model.id) === model,
  );
  if (liveModels.length === 0) return;

  const ordered = getSortedCloneElements(liveModels, ctx.std);
  if (isSelectionBlockedByFixedText(ctx, ordered)) return;

  let targetStore: Store;
  try {
    targetStore = await cloneCanvasModelsToDoc(ctx.host, ordered, title);
  } catch (error) {
    console.error(error);
    return;
  }

  // Re-validate connection, writability, live models, and fixed-text protection
  // after async cloning, and compute selection bounds BEFORE deleting elements
  // (GroupElementModel bounds collapse to [0,0,0,0] once children are removed).
  const currentRoot = findEdgelessRoot(ctx);
  const currentSurface = currentRoot?.surfaceBlockModel;
  const currentSurfaceId = currentSurface?.id;
  const allStillLive =
    !!currentSurface &&
    ordered.every((model) =>
      model instanceof GfxBlockElementModel
        ? ctx.store.getBlock(model.id)?.model === model
        : currentSurface.getElementById(model.id) === model,
    );
  if (
    !currentRoot ||
    !currentRoot.isConnected ||
    !currentSurface ||
    !currentSurfaceId ||
    ctx.store.readonly ||
    !allStillLive ||
    isSelectionBlockedByFixedText(ctx, ordered)
  ) {
    ctx.host.store.workspace.removeDoc(targetStore.id);
    return;
  }

  const bounds = getCommonBoundWithRotation(ordered);
  const x = bounds.center[0] - LINKED_CARD_SIZE.width / 2;
  const y = bounds.center[1] - LINKED_CARD_SIZE.height / 2;
  const crud = ctx.std.get(EdgelessCRUDIdentifier);
  let linkedCardId = "";
  ctx.store.captureSync();
  ctx.store.transact(() => {
    deleteElements(currentRoot, ordered);
    linkedCardId = crud.addBlock(
      EmbedLinkedDocBlockSchema.model.flavour,
      {
        xywh: `[${x}, ${y}, ${LINKED_CARD_SIZE.width}, ${LINKED_CARD_SIZE.height}]`,
        style: "vertical",
        pageId: targetStore.id,
      },
      currentSurfaceId,
    );
  });
  ctx.store.captureSync();

  ctx.gfx.selection.set({ elements: [linkedCardId], editing: false });
  emitLinkedDocMetrics(ctx, "embed-linked-doc", "create linked doc");
  notifyDocCreated(ctx.std);
}

function createCanvasOverflowGroups(): ToolbarActions {
  return [
    {
      id: "Z.a.selection",
      actions: [
        canvasAction(
          "a.create-frame",
          "FrameIcon",
          "com.myoxus.editor.toolbar.frame-section",
          "Frame section",
          { run: frameCurrentSelection },
        ),
        canvasAction(
          "b.create-group",
          "GroupIcon",
          "com.myoxus.editor.toolbar.group-section",
          "Group section",
          {
            when: (ctx) => {
              const models = ctx.getSurfaceModels();
              return (
                models.length > 0 &&
                !models.some((m) => ctx.matchModel(m, FrameBlockModelClass))
              );
            },
            run: (ctx) => {
              ctx.command.exec(createGroupFromSelectedCommand);
            },
          },
        ),
      ],
    },
    {
      id: "Z.b.reordering",
      actions: LAYER_ORDER_SPECS.map(([id, dir, key, fallback, icon]) =>
        canvasAction(id, icon, key, fallback, {
          run: (ctx) => reorderLayerIndices(ctx, ctx.getSurfaceModels(), dir),
        }),
      ),
    },
    {
      id: "a.clipboard",
      actions: [
        canvasAction("copy", "CopyIcon", "Copy", "Copy", {
          run: (ctx) => {
            if (ctx.getSurfaceModels().length > 0) {
              ctx.std.getOptional(EdgelessClipboardController)?.copy();
            }
          },
        }),
        canvasAction(
          "duplicate",
          "DuplicateIcon",
          "com.myoxus.editor.keyboard.duplicate",
          "Duplicate",
          {
            run: (ctx) => {
              const models = ctx.getSurfaceModels();
              const root = findEdgelessRoot(ctx);
              if (models.length && root) {
                duplicate(root, models).catch(console.error);
              }
            },
          },
        ),
        canvasAction(
          "reload",
          "ResetIcon",
          "com.myoxus.editor.toolbar.reload",
          "Reload",
          {
            when: (ctx) => {
              const models = ctx.getSurfaceModels();
              return (
                models.length > 0 && models.every(isRefreshableSurfaceModel)
              );
            },
            run: (ctx) => {
              for (const m of ctx.getSurfaceModels()) {
                triggerViewRefresh(ctx.view.getBlock(m.id));
              }
            },
          },
        ),
      ],
    },
    {
      id: "d.conversions",
      actions: [
        canvasAction(
          "a.turn-into-linked-doc",
          "LinkedPageIcon",
          "com.myoxus.editor.toolbar.turn-into-linked-doc",
          "Turn into linked doc",
          {
            disabled: (ctx) =>
              isSelectionBlockedByFixedText(ctx, ctx.getSurfaceModels()),
            when: (ctx) => {
              const models = ctx.getSurfaceModels();
              return (
                models.length === 1 && ctx.matchModel(models[0], NoteBlockModel)
              );
            },
            run: (ctx) => {
              const note = ctx.getCurrentModelByType(NoteBlockModel);
              if (
                note &&
                !ctx.store.readonly &&
                !ctx.store.hasFixedText(note)
              ) {
                turnNoteIntoSyncedDoc(ctx, note).catch(console.error);
              }
            },
          },
        ),
        canvasAction(
          "b.create-linked-doc",
          "LinkedPageIcon",
          "com.myoxus.editor.toolbar.create-linked-doc",
          "Create linked doc",
          {
            disabled: (ctx) =>
              isSelectionBlockedByFixedText(ctx, ctx.getSurfaceModels()),
            when: (ctx) => {
              const models = ctx.getSurfaceModels();
              if (models.length === 0) return false;
              if (models.length > 1) return true;
              const single = models[0];
              return (
                !ctx.matchModel(single, NoteBlockModel) &&
                !ctx.matchModel(single, EmbedLinkedDocModel) &&
                !ctx.matchModel(single, EmbedSyncedDocModel)
              );
            },
            run: (ctx) => {
              const models = ctx.getSurfaceModels();
              if (
                models.length &&
                !isSelectionBlockedByFixedText(ctx, models)
              ) {
                turnCanvasSelectionIntoLinkedDoc(ctx, models).catch(
                  console.error,
                );
              }
            },
          },
        ),
      ],
    },
    canvasAction("e.delete", "DeleteIcon", "Delete", "Delete", {
      variant: "destructive",
      run: (ctx) => {
        const models = ctx.getSurfaceModels();
        const root = findEdgelessRoot(ctx);
        if (!models.length || !root) return;
        ctx.store.captureSync();
        deleteElements(root, models);
        ctx.select("surface");
        ctx.reset();
      },
    }),
  ];
}

function canvasTooltipAction(
  id: string,
  icon: MyoxusIconExportName,
  i18nKey: string,
  fallback: string,
  spec: Omit<ToolbarAction, "id" | "icon" | "tooltip"> = {},
): ToolbarAction {
  return {
    id,
    icon,
    tooltip: editorMessage(i18nKey, fallback),
    ...spec,
  };
}

export const canvasElementToolbarConfig: ToolbarModuleConfig = {
  when: (ctx) => {
    const models = ctx.getSurfaceModels();
    return models.length > 0 && models.every((item) => !item.isLocked());
  },
  actions: [
    canvasTooltipAction(
      "a.release-from-group",
      "ReleaseFromGroupIcon",
      "com.myoxus.editor.toolbar.release-from-group",
      "Release from group",
      {
        placement: ActionPlacement.Start,
        when: (ctx) => {
          const models = ctx.getSurfaceModels();
          return (
            models.length === 1 &&
            ctx.matchModel(models[0].group, GroupElementModel)
          );
        },
        run: detachFromGroup,
      },
    ),
    canvasAction(
      "b.add-frame",
      "FrameIcon",
      "com.myoxus.editor.slash.frame",
      "Frame",
      {
        placement: ActionPlacement.Start,
        showLabel: true,
        tooltip: editorMessage("com.myoxus.editor.slash.frame", "Frame"),
        when: (ctx) => canArrangeModels(ctx.getSurfaceModels()),
        run: (ctx) => {
          if (ctx.getSurfaceModels().length >= 2) frameCurrentSelection(ctx);
        },
      },
    ),
    canvasAction(
      "c.add-group",
      "GroupingIcon",
      "com.myoxus.keyboardShortcuts.group",
      "Group",
      {
        placement: ActionPlacement.Start,
        showLabel: true,
        tooltip: editorMessage("com.myoxus.keyboardShortcuts.group", "Group"),
        when: (ctx) => {
          const models = ctx.getSurfaceModels();
          return (
            canArrangeModels(models) &&
            !ctx.matchModel(models[0], GroupElementModel)
          );
        },
        run: (ctx) => {
          if (ctx.getSurfaceModels().length >= 2) {
            ctx.command.exec(createGroupFromSelectedCommand);
          }
        },
      },
    ),
    canvasAction(
      "d.alignment",
      "AlignLeftIcon",
      "com.myoxus.editor.toolbar.align-objects",
      "Align objects",
      {
        placement: ActionPlacement.Start,
        when: (ctx) => canArrangeModels(ctx.getSurfaceModels()),
        control: (ctx) => {
          const models = ctx.getSurfaceModels();
          return models.length < 2
            ? null
            : buildAlignmentMenuControl(ctx, models);
        },
      },
    ),
    canvasAction(
      "a.draw-connector",
      "ConnectorCIcon",
      "com.myoxus.editor.toolbar.draw-connector",
      "Draw connector",
      {
        placement: ActionPlacement.End,
        tooltip: editorMessage(
          "com.myoxus.editor.toolbar.draw-connector",
          "Draw connector",
        ),
        when: (ctx) => {
          const models = ctx.getSurfaceModels();
          return (
            models.length === 1 &&
            !ctx.matchModel(models[0], ConnectorElementModel)
          );
        },
        run: (ctx, _anchor, event) => {
          const models = ctx.getSurfaceModels();
          if (!models.length || !event) return;
          event.stopPropagation();
          const coords = ctx.gfx.viewport.toViewCoordFromClientCoord([
            event.x,
            event.y,
          ]);
          ctx.store.captureSync();
          ctx.gfx.tool.setTool(ConnectorTool, { mode: DEFAULT_CONNECTOR_MODE });
          ctx.gfx.tool.get(ConnectorTool).quickConnect(coords, models[0]);
        },
      },
    ),
    canvasTooltipAction(
      "b.lock",
      "LockIcon",
      "com.myoxus.editor.toolbar.lock",
      "Lock",
      {
        placement: ActionPlacement.End,
        run: lockSelectionSet,
      },
    ),
    {
      placement: ActionPlacement.End,
      id: "c.comment",
      ...blockCommentToolbarButton,
    },
    ...createCanvasOverflowGroups().map((entry) => ({
      ...entry,
      placement: ActionPlacement.More,
    })),
  ],
};

export const canvasLockedToolbarConfig: ToolbarModuleConfig = {
  when: (ctx) => ctx.getSurfaceModels().some((item) => item.isLocked()),
  actions: [
    canvasAction(
      "b.unlock",
      "UnlockIcon",
      "com.myoxus.editor.toolbar.click-to-unlock",
      "Click to unlock",
      {
        placement: ActionPlacement.End,
        showLabel: true,
        run: unlockSelectionSet,
      },
    ),
  ],
};
