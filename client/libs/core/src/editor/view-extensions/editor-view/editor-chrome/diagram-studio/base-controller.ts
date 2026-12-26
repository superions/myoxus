// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import { I18n } from "@myoxus/i18n";
import { downloadBlob, notify } from "@myoxus/ui-facade";
import { effect } from "@preact/signals-core";
import {
  applyMermaidVisualModelCommand,
  deleteMermaidGfxSelectionCommand,
  getMermaidBlockSource,
  getMermaidGfxConnector,
  getMermaidGfxNode,
  getMermaidGfxSubgraph,
  getMermaidVisualModel,
  getMermaidVisualModelFromProjectionOwner,
  insertMermaidEdgelessDiagramCommand,
  isMermaidBlockModel,
  normalizeMermaidExportFileName,
  parseMermaidSourceToGfxVisualModel,
  prepareMermaidFamilySource,
  readMermaidGfxEdgeId,
  readMermaidGfxNodeId,
  readMermaidGfxSubgraphId,
  renderMermaidSvg,
  resolveMermaidProjectionGroup,
  type MermaidVisualModel,
} from "@virgultum/block-mermaid";
import { DefaultTool, getSurfaceBlock } from "@virgultum/editor/blocks/surface";
import { PanTool } from "@virgultum/editor/gfx/pointer";
import { DisposableGroup } from "@virgultum/editor/global/disposable";
import { Bound } from "@virgultum/editor/global/gfx";
import type { MermaidBlockModel } from "@virgultum/editor/model";
import type { EditorHost } from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";

export type DiagramStudioBaseSnapshot = {
  readonly hasOwner: boolean;
  readonly ownerId: string | null;
  readonly source: string;
  readonly nodeCount: number;
  readonly edgeCount: number;
  readonly subgraphCount: number;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly activeTool: "default" | "pan";
};

export type DiagramStudioSelectionIdentities = {
  readonly nodeIds: readonly string[];
  readonly edgeIds: readonly string[];
  readonly subgraphIds: readonly string[];
};

export type DiagramSourceApplyResult =
  { readonly ok: true } | { readonly ok: false; readonly error: string };

export function downloadDiagramBlob(blob: Blob, fileName: string) {
  downloadBlob(blob, fileName, { revokeDelayMs: 1000 });
}

/**
 * Shared external-store controller foundation for Edgeless Diagram Studio
 * ribbons. Owns host subscription batching, native `myoxus:surface` Mermaid
 * owner discovery/creation, undo/redo, viewport framing, GFX selection
 * identity resolution, atomic visual-model & source-write commits, and
 * `.mmd` / `.svg` export.
 */
export abstract class DiagramStudioBaseController<
  TSnapshot extends DiagramStudioBaseSnapshot,
> {
  private readonly listeners = new Set<() => void>();
  private readonly disposables = new DisposableGroup();
  protected snapshot: TSnapshot;
  private rafHandle: number | null = null;

  protected constructor(
    protected readonly host: EditorHost | null,
    emptySnapshot: TSnapshot,
  ) {
    this.snapshot = emptySnapshot;
    if (host) {
      this.bind(host);
      this.snapshot = this.computeSnapshot();
    }
  }

  protected abstract matchesDiagramType(
    diagramType: string | undefined,
  ): boolean;
  protected abstract defaultStarterSource(): string;
  protected abstract defaultOwnerTitle(): string;
  protected abstract computeSnapshot(): TSnapshot;

  protected get gfx() {
    if (!this.host) return null;
    try {
      return this.host.std.get(GfxControllerIdentifier);
    } catch {
      return null;
    }
  }

  private bind(host: EditorHost) {
    const schedule = () => {
      if (this.rafHandle !== null) return;
      if (typeof requestAnimationFrame === "function") {
        this.rafHandle = requestAnimationFrame(() => {
          this.rafHandle = null;
          this.refresh();
        });
      } else {
        this.refresh();
      }
    };

    const store = host.store;
    this.disposables.add(store.slots.blockUpdated.subscribe(schedule));
    this.disposables.add(store.history.onUpdated.subscribe(schedule));

    const gfx = this.gfx;
    if (gfx) {
      this.disposables.add(gfx.selection.slots.updated.subscribe(schedule));
      this.disposables.add(
        effect(() => {
          void gfx.tool.currentToolName$.value;
          schedule();
        }),
      );
    }

    const surface = getSurfaceBlock(store);
    if (surface) {
      this.disposables.add(surface.elementAdded.subscribe(schedule));
      this.disposables.add(surface.elementUpdated.subscribe(schedule));
      this.disposables.add(surface.elementRemoved.subscribe(schedule));
    }

    // Ensure lazy Mermaid family runtime hooks are registered on cold reloads
    // of existing diagrams (when initial-diagram insertion does not run).
    void prepareMermaidFamilySource(this.defaultStarterSource()).then(() => {
      this.refresh();
    });
  }

  dispose() {
    if (this.rafHandle !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.rafHandle);
      this.rafHandle = null;
    }
    this.disposables.dispose();
    this.listeners.clear();
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = (): TSnapshot => this.snapshot;

  refresh() {
    this.snapshot = this.computeSnapshot();
    for (const listener of this.listeners) listener();
  }

  private matchesOwner(owner: MermaidBlockModel): boolean {
    return this.matchesDiagramType(
      parseMermaidSourceToGfxVisualModel(getMermaidBlockSource(owner.props))
        .diagramType,
    );
  }

  protected findOwner(): MermaidBlockModel | null {
    if (!this.host) return null;
    const store = this.host.store;
    const matchingOwners = store
      .getBlocksByFlavour("myoxus:mermaid")
      .map((item) => item.model)
      .filter(
        (model): model is MermaidBlockModel =>
          isMermaidBlockModel(model) && this.matchesOwner(model),
      );

    if (!matchingOwners.length) return null;

    // Prefer an owner matching the active canvas selection when multiple exist.
    const gfx = this.gfx;
    const selected = gfx?.selection.selectedElements ?? [];
    if (selected.length) {
      for (const owner of matchingOwners) {
        if (selected.some((el) => el.id === owner.id)) {
          return owner;
        }
        const group = resolveMermaidProjectionGroup(owner);
        if (group) {
          const descendants = new Set(
            group.descendantElements.map((el) => el.id),
          );
          if (selected.some((el) => descendants.has(el.id))) {
            return owner;
          }
        }
      }
    }

    // Prefer a native surface-level owner matching this diagram family.
    const surfaceOwner = matchingOwners.find((owner) => {
      const parent = store.getParent(owner.id);
      return parent?.flavour === "myoxus:surface";
    });
    if (surfaceOwner) return surfaceOwner;

    return matchingOwners[0] ?? null;
  }

  protected ensureOwner(): MermaidBlockModel | null {
    const existing = this.findOwner();
    if (existing) return existing;
    if (!this.host || this.host.store.readonly) return null;
    const [ok, result] = this.host.std.command.exec(
      insertMermaidEdgelessDiagramCommand,
      {
        source: this.defaultStarterSource(),
        title: this.defaultOwnerTitle(),
      },
    );
    if (!ok || !result?.insertedMermaidBlockId) return null;
    const created = this.host.store.getBlock(
      result.insertedMermaidBlockId,
    )?.model;
    return isMermaidBlockModel(created) ? created : null;
  }

  protected readVisualModel(
    owner: MermaidBlockModel,
  ): MermaidVisualModel | null {
    if (!this.host) return null;
    const fromOwner = getMermaidVisualModelFromProjectionOwner(
      this.host.std,
      owner,
    );
    if (fromOwner && this.matchesDiagramType(fromOwner.diagramType)) {
      return fromOwner;
    }
    const cached = getMermaidVisualModel(owner);
    if (cached && this.matchesDiagramType(cached.diagramType)) {
      return cached;
    }
    const parsed = parseMermaidSourceToGfxVisualModel(
      getMermaidBlockSource(owner.props),
    );
    return parsed.model && this.matchesDiagramType(parsed.diagramType)
      ? parsed.model
      : null;
  }

  protected getSelectionIdentities(): DiagramStudioSelectionIdentities {
    const gfx = this.gfx;
    const selected = gfx?.selection.selectedElements ?? [];
    const nodeIds: string[] = [];
    const edgeIds: string[] = [];
    const subgraphIds: string[] = [];
    for (const element of selected) {
      const nodeId = readMermaidGfxNodeId(element);
      if (nodeId && !nodeIds.includes(nodeId)) {
        nodeIds.push(nodeId);
        continue;
      }
      const edgeId = readMermaidGfxEdgeId(element);
      if (edgeId && !edgeIds.includes(edgeId)) {
        edgeIds.push(edgeId);
        continue;
      }
      const subgraphId = readMermaidGfxSubgraphId(element);
      if (subgraphId && !subgraphIds.includes(subgraphId)) {
        subgraphIds.push(subgraphId);
      }
    }
    return { nodeIds, edgeIds, subgraphIds };
  }

  protected selectGfxNode(
    owner: MermaidBlockModel,
    nodeId: string,
    reveal = true,
  ) {
    const group = resolveMermaidProjectionGroup(owner);
    const gfx = this.gfx;
    if (!group || !gfx || !this.host) return;
    const element = getMermaidGfxNode(this.host.store, group, nodeId);
    if (!element) return;
    gfx.selection.set({ editing: false, elements: [element.id] });
    if (reveal && typeof element.xywh === "string") {
      this.revealBound(element.xywh);
    }
  }

  protected selectGfxEdge(owner: MermaidBlockModel, edgeId: string) {
    const group = resolveMermaidProjectionGroup(owner);
    const gfx = this.gfx;
    if (!group || !gfx || !this.host) return;
    const connector = getMermaidGfxConnector(this.host.store, group, edgeId);
    if (connector) {
      gfx.selection.set({ editing: false, elements: [connector.id] });
    }
  }

  protected selectGfxSubgraph(
    owner: MermaidBlockModel,
    subgraphId: string,
    reveal = true,
  ) {
    const group = resolveMermaidProjectionGroup(owner);
    const gfx = this.gfx;
    if (!group || !gfx || !this.host) return;
    const element = getMermaidGfxSubgraph(this.host.store, group, subgraphId);
    if (!element) return;
    gfx.selection.set({ editing: false, elements: [element.id] });
    if (reveal && typeof element.xywh === "string") {
      this.revealBound(element.xywh);
    }
  }

  protected applyModel(
    owner: MermaidBlockModel,
    visualModel: MermaidVisualModel,
  ): boolean {
    if (!this.host || this.host.store.readonly) return false;
    const [, result] = this.host.std.command.exec(
      applyMermaidVisualModelCommand,
      {
        model: owner,
        visualModel,
      },
    );
    const applied = result?.applied === true;
    if (applied) this.refresh();
    return applied;
  }

  /**
   * Commits a validated Mermaid source update atomically through
   * `applyMermaidVisualModelCommand` with `sourceWrite`, reconciling native
   * Edgeless GFX elements, persisting source bytes, and capturing a single
   * undo/redo transaction.
   */
  protected applySourceMutation(
    owner: MermaidBlockModel,
    nextSource: string,
    options?: {
      readonly invalidSyntaxError?: string;
      readonly fitWhenPopulated?: boolean;
      readonly visualModel?: MermaidVisualModel;
      readonly transformVisualModel?: (
        model: MermaidVisualModel,
      ) => MermaidVisualModel;
      readonly preserveSourceBytes?: boolean;
    },
  ): DiagramSourceApplyResult {
    if (!this.host || this.host.store.readonly) {
      return { ok: false, error: "Read-only diagram" };
    }
    const baseSource = getMermaidBlockSource(owner.props);
    let candidateVisualModel: MermaidVisualModel | null = null;
    if (
      options?.visualModel &&
      this.matchesDiagramType(options.visualModel.diagramType)
    ) {
      candidateVisualModel = options.visualModel;
    } else {
      const parsed = parseMermaidSourceToGfxVisualModel(nextSource);
      if (parsed.model && this.matchesDiagramType(parsed.diagramType)) {
        candidateVisualModel = parsed.model;
      }
    }
    if (!candidateVisualModel) {
      return {
        ok: false,
        error: options?.invalidSyntaxError ?? "Invalid Mermaid syntax",
      };
    }
    const visualModel = options?.transformVisualModel
      ? options.transformVisualModel(candidateVisualModel)
      : candidateVisualModel;
    const [, result] = this.host.std.command.exec(
      applyMermaidVisualModelCommand,
      {
        model: owner,
        visualModel,
        ...(options?.preserveSourceBytes !== false
          ? { sourceWrite: { baseSource, source: nextSource } }
          : {}),
      },
    );
    if (result?.applied !== true) {
      return {
        ok: false,
        error: result?.diagnostic ?? "Could not apply Mermaid source",
      };
    }
    this.refresh();
    if (options?.fitWhenPopulated && visualModel.nodes.length > 0) {
      this.fitDiagram();
    }
    return { ok: true };
  }

  protected revealBound(xywh: string) {
    const gfx = this.gfx;
    if (!gfx || gfx.viewport.locked) return;
    const bound = Bound.deserialize(xywh);
    const [left, top] = gfx.viewport.toViewCoord(bound.x, bound.y);
    const [right, bottom] = gfx.viewport.toViewCoord(bound.maxX, bound.maxY);
    const inset = 64;
    const dx =
      left < inset
        ? left - inset
        : Math.max(0, right - (gfx.viewport.width - inset));
    const dy =
      top < inset
        ? top - inset
        : Math.max(0, bottom - (gfx.viewport.height - inset));
    if (dx || dy) {
      gfx.viewport.setCenter(
        gfx.viewport.centerX + dx / gfx.viewport.zoom,
        gfx.viewport.centerY + dy / gfx.viewport.zoom,
      );
    }
  }

  undo() {
    if (!this.host || this.host.store.readonly || !this.host.store.canUndo) {
      return;
    }
    this.host.store.undo();
    this.refresh();
  }

  redo() {
    if (!this.host || this.host.store.readonly || !this.host.store.canRedo) {
      return;
    }
    this.host.store.redo();
    this.refresh();
  }

  setCanvasTool(tool: "default" | "pan") {
    const gfx = this.gfx;
    if (!gfx) return;
    if (tool === "pan") {
      gfx.tool.setTool(PanTool);
    } else {
      gfx.tool.setTool(DefaultTool);
    }
    this.refresh();
  }

  fitDiagram() {
    const gfx = this.gfx;
    const owner = this.findOwner();
    if (!gfx || !owner) return;
    if (typeof owner.xywh === "string" && owner.xywh) {
      gfx.fitToScreen({
        bounds: [Bound.deserialize(owner.xywh)],
        padding: [48, 48, 108, 48],
      });
    } else {
      gfx.fitToScreen();
    }
  }

  deleteSelection(): boolean {
    if (!this.host || this.host.store.readonly) return false;
    const owner = this.findOwner();
    if (!owner) return false;
    const { nodeIds, edgeIds, subgraphIds } = this.getSelectionIdentities();
    if (!nodeIds.length && !edgeIds.length && !subgraphIds.length) return false;
    const [ok] = this.host.std.command.exec(deleteMermaidGfxSelectionCommand, {
      model: owner,
      nodeIds,
      edgeIds,
      subgraphIds,
    });
    if (ok) this.refresh();
    return ok;
  }

  applySource(nextSource: string): DiagramSourceApplyResult {
    if (!this.host || this.host.store.readonly) {
      return { ok: false, error: "Read-only diagram" };
    }
    const owner = this.ensureOwner();
    if (!owner) {
      return { ok: false, error: "Diagram owner unavailable" };
    }
    return this.applySourceMutation(owner, nextSource, {
      fitWhenPopulated: true,
    });
  }

  loadExampleTemplate(source: string): boolean {
    return this.applySource(source).ok;
  }

  exportMmd(title: string) {
    const fileName = `${normalizeMermaidExportFileName(title)}.mmd`;
    downloadDiagramBlob(
      new Blob([this.snapshot.source], { type: "text/plain;charset=utf-8" }),
      fileName,
    );
  }

  async exportSvg(title: string): Promise<boolean> {
    try {
      const rendered = await renderMermaidSvg(this.snapshot.source);
      const fileName = `${normalizeMermaidExportFileName(title)}.svg`;
      downloadDiagramBlob(
        new Blob([rendered.svg], { type: "image/svg+xml;charset=utf-8" }),
        fileName,
      );
      return true;
    } catch (error) {
      const detail =
        error instanceof Error && error.message.trim()
          ? error.message.trim()
          : undefined;
      notify.error({
        title: I18n.t("Export failed"),
        ...(detail ? { message: detail } : {}),
      });
      return false;
    }
  }
}
