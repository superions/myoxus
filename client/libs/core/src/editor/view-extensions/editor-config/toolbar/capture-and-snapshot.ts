// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { createTaskReferenceInserter } from "@myoxus/core/modules/database/tasks/task-reference-insertion";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocLinksService } from "@myoxus/core/modules/doc-link";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { EditorService } from "@myoxus/core/modules/editor";
import { getDownloadUrl } from "@myoxus/core/modules/open-in-app/get-download-url-pure";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { getDesktopBridge } from "@myoxus/desktop-api-contract/bridge";
import { I18n } from "@myoxus/i18n";
import type { FrameworkProvider } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import { getSurfaceComponent } from "@virgultum/editor/blocks/surface";
import type { MenuContext } from "@virgultum/editor/components/toolbar";
import { Bound, getCommonBound } from "@virgultum/editor/global/gfx";
import { getSelectedModelsCommand } from "@virgultum/editor/shared/commands";
import {
  DocModeProvider,
  type ToolbarAction,
  type ToolbarContext,
  editorMessage,
} from "@virgultum/editor/shared/services";
import type { BlockStdScope } from "@virgultum/editor/std";
import {
  type GfxBlockElementModel,
  GfxControllerIdentifier,
  type GfxModel,
  GfxPrimitiveElementModel,
  getGfxManagedOwner,
  isGfxGroupCompatibleModel,
} from "@virgultum/editor/std/gfx";
import type { BlockModel } from "@virgultum/editor/store";

import { snapshotTaskCaptureSelection } from "./task-capture-selection";

const SNAPSHOT_PAD = 20;
const SNAPSHOT_DELAY_MS = 100;
const HIDDEN_MARKER = "copy-as-image-transparent";

const CAPTURE_CSS = [
  `myoxus-edgeless-root .widgets-container, .${HIDDEN_MARKER} { opacity: 0; }`,
  `.edgeless-background { background-image: none; }`,
].join("\n");

class CanvasCaptureMask {
  private readonly domNodes: Element[] = [];
  private readonly restoreSurface?: () => void;
  private readonly styleEl: HTMLStyleElement;

  constructor(std: BlockStdScope, maskedModels: readonly GfxModel[]) {
    const surface = getSurfaceComponent(std);
    this.restoreSurface = surface?.renderer.excludeElementsTemporarily(
      new Set(maskedModels.map((m) => m.id)),
    );
    for (const model of maskedModels) {
      if (model instanceof GfxPrimitiveElementModel) continue;
      const view = std.view.getBlock(model.id);
      if (!view) continue;
      view.classList.add(HIDDEN_MARKER);
      this.domNodes.push(view);
    }
    this.styleEl = document.createElement("style");
    this.styleEl.textContent = CAPTURE_CSS;
    document.head.append(this.styleEl);
  }

  release(): void {
    this.styleEl.remove();
    this.restoreSurface?.();
    for (const node of this.domNodes) {
      node.classList.remove(HIDDEN_MARKER);
    }
  }
}

function padRect(box: Bound, delta: number): Bound {
  return new Bound(
    box.x - delta,
    box.y - delta,
    box.w + delta * 2,
    box.h + delta * 2,
  );
}

function boxesOverlap(left: Bound, right: Bound): boolean {
  return (
    right.x < left.x + left.w &&
    right.y < left.y + left.h &&
    right.x + right.w > left.x &&
    right.y + right.h > left.y
  );
}

function boxEncloses(outer: Bound, inner: Bound): boolean {
  return (
    inner.x >= outer.x &&
    inner.y >= outer.y &&
    inner.x + inner.w <= outer.x + outer.w &&
    inner.y + inner.h <= outer.y + outer.h
  );
}

function expandGroupSelection(items: readonly GfxModel[]): GfxModel[] {
  const unique = new Set<GfxModel>();
  for (const item of items) {
    if (unique.has(item)) continue;
    unique.add(item);
    if (isGfxGroupCompatibleModel(item)) {
      for (const descendant of item.descendantElements) {
        unique.add(descendant);
      }
    }
  }
  return Array.from(unique);
}

/** Captures the active canvas selection as a PNG via the Electron desktop bridge. */
export function copyAsImage(std: BlockStdScope): void {
  const desktopApi = getDesktopBridge()?.apis;
  if (!desktopApi) {
    notify.error({
      title: I18n.t("com.myoxus.copy.asImage.notAvailable.title"),
      message: I18n.t("com.myoxus.copy.asImage.notAvailable.message"),
      actions: [
        {
          key: "download",
          label: I18n.t("com.myoxus.copy.asImage.notAvailable.action"),
          onClick: () => {
            window.open(getDownloadUrl());
          },
        },
      ],
    });
    return;
  }

  const gfx = std.get(GfxControllerIdentifier);
  const initial = gfx.selection.selectedElements;
  const managedOwner =
    initial.length === 1 ? getGfxManagedOwner(initial[0]) : null;
  if (managedOwner) {
    gfx.selection.set({ elements: [managedOwner.id] });
  }

  const selection = gfx.selection.selectedElements;
  const targets = expandGroupSelection(selection);
  const targetSet = new Set(targets);
  const unionBound = getCommonBound(
    targets.map((item) => Bound.deserialize(item.xywh)),
  );
  if (!unionBound) return;

  const zoom = gfx.viewport.zoom;
  const captureBound = padRect(unionBound, SNAPSHOT_PAD * zoom);
  if (!boxEncloses(gfx.viewport.viewportBounds, captureBound) || zoom < 1) {
    gfx.viewport.setViewportByBound(unionBound, [20, 20, 20, 20], false);
    if (gfx.viewport.zoom > 1) gfx.viewport.setZoom(1);
  }

  const occluders = gfx.gfxElements.filter((el) => {
    if (targetSet.has(el)) return false;
    const expanded = padRect(Bound.deserialize(el.xywh), SNAPSHOT_PAD * zoom);
    return boxesOverlap(captureBound, expanded);
  });

  const mask = new CanvasCaptureMask(std, occluders);
  setTimeout(() => {
    try {
      const overlayEl = document
        .querySelector("edgeless-selected-rect")
        ?.shadowRoot?.querySelector(".myoxus-edgeless-selected-rect");
      if (!overlayEl) throw new Error("Selection rectangle missing");

      const rect = overlayEl.getBoundingClientRect();
      const singleFrame =
        selection.length === 1 &&
        (selection[0] as GfxBlockElementModel).flavour === "myoxus:frame";
      const margin = singleFrame ? -2 : SNAPSHOT_PAD * gfx.viewport.zoom;

      gfx.selection.clear();

      desktopApi.ui
        .captureArea({
          x: rect.left - margin,
          y: rect.top - margin,
          width: rect.width + margin * 2,
          height: rect.height + margin * 2,
        })
        .then(() => {
          notify.success({ title: I18n.t("com.myoxus.copy.asImage.success") });
        })
        .catch((err) => {
          notify.error({
            title: I18n.t("com.myoxus.copy.asImage.failed"),
            message: String(err),
          });
        })
        .finally(() => mask.release());
    } catch (err) {
      mask.release();
      notify.error({
        title: I18n.t("com.myoxus.copy.asImage.failed"),
        message: String(err),
      });
    }
  }, SNAPSHOT_DELAY_MS);
}

export function createCopyAsPngMenuItem(framework: FrameworkProvider) {
  return {
    type: "copy-as-image" as const,
    icon: "CopyAsImgaeIcon" as const,
    label: editorMessage(
      "com.myoxus.editor.toolbar.copy-as-image",
      "Copy as Image",
    ),
    when: (ctx: MenuContext) =>
      !ctx.isEmpty() &&
      framework.get(EditorService).editor.mode$.value === "edgeless",
    action: (ctx: MenuContext) => copyAsImage(ctx.std),
  };
}

type TaskActionKind = "capture" | "insert";

/** Captures only text/block selections so canvas Note shells are excluded. */
export function taskCaptureModels(std: BlockStdScope): BlockModel[] {
  const [ok, data] = std.command.exec(getSelectedModelsCommand, {
    types: ["text", "block"],
  });
  return ok ? (data.selectedModels ?? []) : [];
}

class TaskCaptureSessionFence {
  readonly ownerIdentity: string;
  readonly workspaceId: string;
  readonly host: HTMLElement;
  readonly editorMode: string;
  readonly externalDocId: string;

  private constructor(
    private readonly servers: WorkspaceServerService,
    private readonly std: BlockStdScope,
    externalDocId: string,
    ownerIdentity: string,
  ) {
    this.ownerIdentity = ownerIdentity;
    this.workspaceId = std.workspace.id;
    this.host = std.host;
    this.editorMode =
      std.getOptional(DocModeProvider)?.getEditorMode() ?? "page";
    this.externalDocId = externalDocId;
  }

  static create(
    framework: FrameworkProvider,
    std: BlockStdScope,
    externalDocId: string,
  ): TaskCaptureSessionFence | null {
    const servers = framework.get(WorkspaceServerService);
    const identity = TaskCaptureSessionFence.computeKey(
      servers,
      std.workspace.id,
    );
    return identity
      ? new TaskCaptureSessionFence(servers, std, externalDocId, identity)
      : null;
  }

  static computeKey(
    servers: WorkspaceServerService,
    workspaceId: string,
  ): string | null {
    const srv = servers.server;
    const actor = srv?.account$.value?.id;
    return srv && actor
      ? JSON.stringify([srv.id, srv.baseUrl, actor, workspaceId])
      : null;
  }

  isIntact(): boolean {
    const currentMode =
      this.std.getOptional(DocModeProvider)?.getEditorMode() ?? "page";
    return (
      this.std.host === this.host &&
      this.host.isConnected &&
      this.std.store.doc.id === this.externalDocId &&
      currentMode === this.editorMode &&
      TaskCaptureSessionFence.computeKey(
        this.servers,
        this.std.workspace.id,
      ) === this.ownerIdentity
    );
  }

  matchesWorkspaceAndDoc(): boolean {
    return (
      this.std.host.isConnected &&
      this.std.workspace.id === this.workspaceId &&
      this.std.store.doc.id === this.externalDocId &&
      TaskCaptureSessionFence.computeKey(
        this.servers,
        this.std.workspace.id,
      ) === this.ownerIdentity
    );
  }
}

function locateReturnFocusElement(std: BlockStdScope): {
  current: HTMLElement;
} {
  const active = document.activeElement;
  const usable =
    active instanceof HTMLElement &&
    std.host.contains(active) &&
    !active.closest("[data-range-sync-exclude]");
  return {
    current: usable
      ? active
      : (std.host.querySelector<HTMLElement>('[contenteditable="true"]') ??
        std.host),
  };
}

function lookupDocId(
  cache: DocumentMetadataCacheService,
  externalId: string,
): string | undefined {
  return (
    cache.getModel(externalId)?.metadata.docId ??
    cache.getIndexRowByExternalId(externalId)?.docId
  );
}

/** Opens the task-capture or existing-task insertion dialog behind an identity & permission fence. */
export async function openTaskCapture(
  framework: FrameworkProvider,
  std: BlockStdScope,
  models: BlockModel[],
  onClose?: () => void,
  kind: TaskActionKind = "capture",
): Promise<boolean> {
  const returnFocusRef = locateReturnFocusElement(std);
  const frozen = snapshotTaskCaptureSelection(std, models);
  if (!frozen) return false;

  const fence = TaskCaptureSessionFence.create(
    framework,
    std,
    frozen.sourceExternalId,
  );
  if (!fence) return false;

  const cache = framework.get(DocumentMetadataCacheService);
  let docId: string | undefined;
  try {
    if (!fence.isIntact()) return false;
    const cachedModel = cache.getModel(frozen.sourceExternalId);
    if (cachedModel && cachedModel.metadata.workspaceId !== fence.workspaceId) {
      throw new Error("Workspace scope drifted");
    }
    docId = lookupDocId(cache, frozen.sourceExternalId);
    if (!docId) {
      const hydrated = await cache.hydrateModel(frozen.sourceExternalId);
      if (
        !fence.isIntact() ||
        hydrated.metadata.workspaceId !== fence.workspaceId ||
        !hydrated.metadata.docId
      ) {
        throw new Error("Document metadata missing");
      }
      docId = hydrated.metadata.docId;
    }
  } catch {
    notify.error({ title: I18n["com.myoxus.database.embed.unavailable"]() });
    return false;
  }

  const guard = framework.get(GuardService);
  try {
    if (!fence.isIntact()) return false;
    const [canRead, canCopy] = await Promise.all([
      guard.can("Doc_Read", frozen.sourceExternalId),
      guard.can("Doc_Copy", frozen.sourceExternalId),
    ]);

    const currentMeta = cache.getModel(frozen.sourceExternalId)?.metadata;
    const currentIndexId = cache.getIndexRowByExternalId(
      frozen.sourceExternalId,
    )?.docId;
    const drifted =
      !fence.isIntact() ||
      (currentIndexId && currentIndexId !== docId) ||
      (currentMeta &&
        (currentMeta.workspaceId !== fence.workspaceId ||
          currentMeta.docId !== docId));

    if (!canRead || !canCopy || drifted) {
      throw new Error("Permission or document identity rejected");
    }

    const inserter = createTaskReferenceInserter(
      framework,
      std,
      fence.ownerIdentity,
    );
    const dialogs = framework.get(WorkspaceDialogService);
    const handleClose = () => {
      if (kind === "insert") inserter.releaseConfirmed();
      onClose?.();
    };

    if (kind === "insert") {
      dialogs.open(
        "task-reference-insert",
        {
          openingOwnerIdentity: fence.ownerIdentity,
          source: {
            sourceDocumentId: docId,
            sourceExternalId: frozen.sourceExternalId,
            blockId: frozen.blockId,
            selectionAnchor: frozen.selectionAnchor,
          },
          returnFocusRef,
          onInsertReference: inserter,
        },
        handleClose,
      );
      return true;
    }

    const backlinks = framework.get(DocLinksService).backlinks;
    let syncedBacklinks = false;
    const verifiedDocId = docId;

    dialogs.open(
      "task-capture",
      {
        ...frozen,
        sourceDocumentId: verifiedDocId,
        openingOwnerIdentity: fence.ownerIdentity,
        onInsertReference: inserter,
        onCaptureReleased: (reqId) => inserter.releaseConfirmed(reqId),
        onConfirmed: () => {
          if (syncedBacklinks || !fence.matchesWorkspaceAndDoc()) return;
          if (lookupDocId(cache, frozen.sourceExternalId) !== verifiedDocId) {
            return;
          }
          syncedBacklinks = true;
          backlinks.revalidateFromCloud();
        },
        returnFocusRef,
      },
      handleClose,
    );
    return true;
  } catch {
    notify.error({ title: I18n["com.myoxus.database.row_detail.forbidden"]() });
    return false;
  }
}

export function createTaskToolbarActions(framework?: FrameworkProvider): {
  captureAction: ToolbarAction;
  insertExistingAction: ToolbarAction;
} {
  const hasEligibleSelection = (ctx: ToolbarContext): boolean =>
    Boolean(
      framework &&
      !ctx.flags.isHovering() &&
      snapshotTaskCaptureSelection(ctx.std, taskCaptureModels(ctx.std)),
    );

  const launch = async (ctx: ToolbarContext, kind: TaskActionKind) => {
    if (!framework) return;
    const models = taskCaptureModels(ctx.std);
    if (!snapshotTaskCaptureSelection(ctx.std, models)) return;

    ctx.hide();
    try {
      const opened = await openTaskCapture(
        framework,
        ctx.std,
        models,
        () => ctx.show(),
        kind,
      );
      if (!opened) ctx.show();
    } catch {
      ctx.show();
      notify.error({ title: I18n["com.myoxus.database.embed.unavailable"]() });
    }
  };

  const buildTaskAction = (
    id: string,
    key: string,
    fallback: string,
    kind: TaskActionKind,
    requireWritable: boolean,
  ): ToolbarAction => ({
    id,
    icon: "CopyIcon",
    label: editorMessage(key, fallback),
    when: (ctx) =>
      (!requireWritable || !ctx.readonly) && hasEligibleSelection(ctx),
    run: (ctx) => launch(ctx, kind),
  });

  return {
    captureAction: buildTaskAction(
      "capture-as-task",
      "com.myoxus.database.tasks.capture",
      "Capture as Task",
      "capture",
      false,
    ),
    insertExistingAction: buildTaskAction(
      "insert-existing-task",
      "com.myoxus.database.tasks.insert-existing",
      "Insert existing Task",
      "insert",
      true,
    ),
  };
}
