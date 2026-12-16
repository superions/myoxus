// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { effect } from "@preact/signals-core";
import {
  addFlowchartComment,
  addMermaidGfxEdgeCommand,
  addMermaidGfxNodeCommand,
  addMermaidGfxSubgraphCommand,
  applyMermaidVisualModelCommand,
  canReparentFlowchartGfxSubgraph,
  deleteFlowchartComment,
  deleteMermaidGfxSelectionCommand,
  duplicateFlowchartGfxSelection,
  flowchartCommentAnchorLabel,
  flowchartComments,
  flowchartNodeData,
  flowchartNodeLink,
  getMermaidBlockSource,
  getMermaidGfxConnector,
  getMermaidGfxNode,
  getMermaidVisualModel,
  getMermaidVisualModelFromProjectionOwner,
  insertMermaidEdgelessDiagramCommand,
  isMermaidBlockModel,
  layoutMeasuredFlowchart,
  normalizeMermaidExportFileName,
  parseMermaidSourceToGfxVisualModel,
  readFlowchartEdgeSemanticStyle,
  readFlowchartNodeSemanticStyle,
  readFlowchartTextFormat,
  readMermaidGfxEdgeId,
  readMermaidGfxNodeId,
  readMermaidGfxSubgraphId,
  renameFlowchartGfxEdge,
  renameFlowchartGfxSubgraph,
  renderMermaidSvg,
  reorderFlowchartGfxSubgraph,
  reparentFlowchartGfxNodes,
  reparentFlowchartGfxSubgraph,
  resolveMermaidProjectionGroup,
  setFlowchartNodeLink,
  setFlowchartTextFormat,
  setMermaidVisualEdgeLinkType,
  setMermaidVisualEdgeStyle,
  setMermaidVisualEdgeStyleStatement,
  setMermaidVisualNodeShape,
  setMermaidVisualNodeStyleClass,
  setMermaidVisualSubgraphDirection,
  withFlowchartNodeMarkdown,
  type FlowchartTextFormat,
  type FlowchartTextFormatPatch,
  type MermaidFlowchartCommentAnchor,
  type MermaidVisualDirection,
  type MermaidVisualEdgeLinkType,
  type MermaidVisualEdgeStyle,
  type MermaidVisualModel,
  type MermaidVisualNodeShape,
  type MermaidVisualSemanticStyle,
} from "@virgultum/block-mermaid";
import { DefaultTool, getSurfaceBlock } from "@virgultum/editor/blocks/surface";
import { PanTool } from "@virgultum/editor/gfx/pointer";
import { DisposableGroup } from "@virgultum/editor/global/disposable";
import { Bound } from "@virgultum/editor/global/gfx";
import type { MermaidBlockModel } from "@virgultum/editor/model";
import type { EditorHost } from "@virgultum/editor/std";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { FLOWCHART_FONT_SIZES } from "./shape-groups";

export type FlowchartSelectedNodeSnapshot = {
  readonly id: string;
  readonly label: string;
  readonly shape: MermaidVisualNodeShape;
  readonly style: MermaidVisualSemanticStyle | "";
  readonly markdown: boolean;
  readonly linkUrl: string;
  readonly subgraphId: string;
};

export type FlowchartSelectedEdgeSnapshot = {
  readonly id: string;
  readonly label: string;
  readonly style: MermaidVisualEdgeStyle;
  readonly linkType: MermaidVisualEdgeLinkType;
  readonly semanticStyle: MermaidVisualSemanticStyle | "";
};

export type FlowchartSelectedSubgraphSnapshot = {
  readonly id: string;
  readonly title: string;
  readonly direction?: MermaidVisualDirection;
  readonly parentId?: string;
  readonly canMoveUp: boolean;
  readonly canMoveDown: boolean;
  readonly parentOptions: ReadonlyArray<{
    readonly id: string;
    readonly title: string;
  }>;
};

export type FlowchartAuthoringSnapshot = {
  readonly hasOwner: boolean;
  readonly ownerId: string | null;
  readonly source: string;
  readonly direction: MermaidVisualDirection;
  readonly nodeCount: number;
  readonly edgeCount: number;
  readonly subgraphCount: number;
  readonly nodes: ReadonlyArray<{
    readonly id: string;
    readonly label: string;
    readonly shape: MermaidVisualNodeShape;
  }>;
  readonly subgraphs: ReadonlyArray<{
    readonly id: string;
    readonly title: string;
    readonly parentId?: string;
    readonly direction?: MermaidVisualDirection;
  }>;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly activeTool: "default" | "pan";
  readonly selectionKind: "none" | "node" | "multi-node" | "edge" | "subgraph";
  readonly selectedNodeIds: readonly string[];
  readonly selectedNode: FlowchartSelectedNodeSnapshot | null;
  readonly selectedEdge: FlowchartSelectedEdgeSnapshot | null;
  readonly selectedSubgraph: FlowchartSelectedSubgraphSnapshot | null;
  readonly textFormat: FlowchartTextFormat | null;
  readonly comments: ReadonlyArray<{
    readonly id: string;
    readonly text: string;
    readonly anchor: string;
  }>;
};

const EMPTY_SNAPSHOT: FlowchartAuthoringSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "flowchart TD\n",
  direction: "TD",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  nodes: [],
  subgraphs: [],
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  selectionKind: "none",
  selectedNodeIds: [],
  selectedNode: null,
  selectedEdge: null,
  selectedSubgraph: null,
  textFormat: null,
  comments: [],
};

function isFlowchartDiagramType(diagramType: string | undefined): boolean {
  return diagramType === "flowchart" || diagramType === "flowchart-elk";
}

function downloadBlob(blob: Blob, fileName: string) {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = fileName;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/**
 * External-store controller bridging the docked Flowchart Studio Ribbon and
 * bottom-left tool controls directly to `@virgultum/block-mermaid` commands.
 * Operates cleanly even when the Flowchart is completely blank (0 nodes) and
 * nothing is selected on canvas.
 */
export class FlowchartAuthoringController {
  private readonly listeners = new Set<() => void>();
  private readonly disposables = new DisposableGroup();
  private snapshot: FlowchartAuthoringSnapshot = EMPTY_SNAPSHOT;
  private rafHandle: number | null = null;

  constructor(private readonly host: EditorHost | null) {
    if (host) {
      this.bind(host);
      this.snapshot = this.computeSnapshot();
    }
  }

  private get gfx() {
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

  getSnapshot = (): FlowchartAuthoringSnapshot => this.snapshot;

  refresh() {
    this.snapshot = this.computeSnapshot();
    for (const listener of this.listeners) listener();
  }

  private findOwner(): MermaidBlockModel | null {
    if (!this.host) return null;
    const store = this.host.store;
    const mermaidBlocks = store
      .getBlocksByFlavour("myoxus:mermaid")
      .map((item) => item.model)
      .filter((model): model is MermaidBlockModel =>
        isMermaidBlockModel(model),
      );

    if (!mermaidBlocks.length) return null;

    // Prefer an owner matching the active canvas selection when multiple exist.
    const gfx = this.gfx;
    const selected = gfx?.selection.selectedElements ?? [];
    if (selected.length) {
      for (const owner of mermaidBlocks) {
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

    // Prefer native surface-level Flowchart owner.
    const surfaceOwner = mermaidBlocks.find((owner) => {
      const parent = store.getParent(owner.id);
      const parsed = parseMermaidSourceToGfxVisualModel(
        getMermaidBlockSource(owner.props),
      );
      return (
        parent?.flavour === "myoxus:surface" &&
        isFlowchartDiagramType(parsed.diagramType)
      );
    });
    if (surfaceOwner) return surfaceOwner;

    return (
      mermaidBlocks.find((owner) =>
        isFlowchartDiagramType(
          parseMermaidSourceToGfxVisualModel(getMermaidBlockSource(owner.props))
            .diagramType,
        ),
      ) ?? null
    );
  }

  private ensureOwner(): MermaidBlockModel | null {
    const existing = this.findOwner();
    if (existing) return existing;
    if (!this.host || this.host.store.readonly) return null;
    const [ok, result] = this.host.std.command.exec(
      insertMermaidEdgelessDiagramCommand,
      {
        source: "flowchart TD\n",
        title: "Flowchart",
      },
    );
    if (!ok || !result?.insertedMermaidBlockId) return null;
    const created = this.host.store.getBlock(
      result.insertedMermaidBlockId,
    )?.model;
    return isMermaidBlockModel(created) ? created : null;
  }

  private readVisualModel(owner: MermaidBlockModel): MermaidVisualModel | null {
    if (!this.host) return null;
    const fromOwner = getMermaidVisualModelFromProjectionOwner(
      this.host.std,
      owner,
    );
    if (fromOwner && isFlowchartDiagramType(fromOwner.diagramType)) {
      return fromOwner;
    }
    const cached = getMermaidVisualModel(owner);
    if (cached && isFlowchartDiagramType(cached.diagramType)) {
      return cached;
    }
    const parsed = parseMermaidSourceToGfxVisualModel(
      getMermaidBlockSource(owner.props),
    );
    return parsed.model && isFlowchartDiagramType(parsed.diagramType)
      ? parsed.model
      : null;
  }

  private getSelectionIdentities() {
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

  private computeSnapshot(): FlowchartAuthoringSnapshot {
    if (!this.host) return EMPTY_SNAPSHOT;
    const store = this.host.store;
    const gfx = this.gfx;
    const owner = this.findOwner();
    const activeTool =
      gfx?.tool.currentToolName$.peek() === "pan" ? "pan" : "default";
    const canUndo = store.canUndo;
    const canRedo = store.canRedo;

    if (!owner) {
      return {
        ...EMPTY_SNAPSHOT,
        canUndo,
        canRedo,
        activeTool,
      };
    }

    const source = getMermaidBlockSource(owner.props);
    const model = this.readVisualModel(owner);
    if (!model) {
      return {
        ...EMPTY_SNAPSHOT,
        hasOwner: true,
        ownerId: owner.id,
        source,
        canUndo,
        canRedo,
        activeTool,
      };
    }

    const { nodeIds, edgeIds, subgraphIds } = this.getSelectionIdentities();
    const nodes = model.nodes.map((node) => ({
      id: node.id,
      label: node.label || node.id,
      shape: node.shape,
    }));
    const subgraphs = (model.subgraphs ?? []).map((group) => ({
      id: group.id,
      title: group.title || group.id,
      parentId: group.parentId,
      direction: group.direction,
    }));

    let selectionKind: FlowchartAuthoringSnapshot["selectionKind"] = "none";
    let selectedNode: FlowchartSelectedNodeSnapshot | null = null;
    let selectedEdge: FlowchartSelectedEdgeSnapshot | null = null;
    let selectedSubgraph: FlowchartSelectedSubgraphSnapshot | null = null;
    const textTargets: Array<{
      kind: "node" | "edge" | "subgraph";
      editKey: string;
    }> = [];

    if (nodeIds.length === 1 && !edgeIds.length && !subgraphIds.length) {
      const node = model.nodes.find((item) => item.id === nodeIds[0]);
      if (node) {
        selectionKind = "node";
        const ownerSubgraph =
          (model.subgraphs ?? []).find((sg) => sg.nodeIds.includes(node.id))
            ?.id ?? "";
        selectedNode = {
          id: node.id,
          label: node.label || node.id,
          shape: node.shape,
          style: readFlowchartNodeSemanticStyle(model, node),
          markdown: flowchartNodeData(node).markdown,
          linkUrl: flowchartNodeLink(model, node.id)?.url ?? "",
          subgraphId: ownerSubgraph,
        };
        textTargets.push({ kind: "node", editKey: node.id });
      }
    } else if (nodeIds.length > 1) {
      selectionKind = "multi-node";
      for (const id of nodeIds) {
        textTargets.push({ kind: "node", editKey: id });
      }
    } else if (edgeIds.length === 1) {
      const edge = model.edges.find((item) => item.id === edgeIds[0]);
      if (edge) {
        selectionKind = "edge";
        selectedEdge = {
          id: edge.id,
          label: edge.label ?? "",
          style: edge.style ?? "solid",
          linkType: edge.linkType ?? "arrow",
          semanticStyle: readFlowchartEdgeSemanticStyle(model, edge),
        };
        textTargets.push({ kind: "edge", editKey: edge.id });
      }
    } else if (subgraphIds.length === 1) {
      const subgraphIndex = (model.subgraphs ?? []).findIndex(
        (item) => item.id === subgraphIds[0],
      );
      const subgraph =
        subgraphIndex >= 0 ? model.subgraphs?.[subgraphIndex] : undefined;
      if (subgraph) {
        selectionKind = "subgraph";
        const siblings = (model.subgraphs ?? []).filter(
          (item) => (item.parentId ?? "") === (subgraph.parentId ?? ""),
        );
        const siblingIndex = siblings.findIndex(
          (item) => item.id === subgraph.id,
        );
        const parentOptions = (model.subgraphs ?? [])
          .filter((candidate) =>
            canReparentFlowchartGfxSubgraph(model, subgraph.id, candidate.id),
          )
          .map((candidate) => ({
            id: candidate.id,
            title: candidate.title || candidate.id,
          }));
        selectedSubgraph = {
          id: subgraph.id,
          title: subgraph.title || subgraph.id,
          direction: subgraph.direction,
          parentId: subgraph.parentId,
          canMoveUp: siblingIndex > 0,
          canMoveDown: siblingIndex >= 0 && siblingIndex < siblings.length - 1,
          parentOptions,
        };
        textTargets.push({ kind: "subgraph", editKey: subgraph.id });
      }
    }

    const anchor = this.currentCommentAnchor();
    const visibleComments = flowchartComments(model)
      .filter(
        (comment) =>
          comment.anchorKind === anchor.anchorKind &&
          comment.anchorId === anchor.anchorId,
      )
      .map((comment) => ({
        id: comment.id,
        text: comment.line.replace(/^%%\s*/, ""),
        anchor: flowchartCommentAnchorLabel(model, comment),
      }));

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      direction: model.direction,
      nodeCount: model.nodes.length,
      edgeCount: model.edges.length,
      subgraphCount: model.subgraphs?.length ?? 0,
      nodes,
      subgraphs,
      canUndo,
      canRedo,
      activeTool,
      selectionKind,
      selectedNodeIds: nodeIds,
      selectedNode,
      selectedEdge,
      selectedSubgraph,
      textFormat: textTargets.length
        ? readFlowchartTextFormat(model, textTargets)
        : null,
      comments: visibleComments,
    };
  }

  private currentCommentAnchor(): MermaidFlowchartCommentAnchor {
    const { nodeIds, edgeIds, subgraphIds } = this.getSelectionIdentities();
    if (edgeIds[0]) return { anchorKind: "edge", anchorId: edgeIds[0] };
    if (subgraphIds[0]) {
      return { anchorKind: "subgraph", anchorId: subgraphIds[0] };
    }
    if (nodeIds[0]) return { anchorKind: "node", anchorId: nodeIds[0] };
    return { anchorKind: "diagram" };
  }

  private applyModel(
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

  private revealBound(xywh: string) {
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
        padding: [48, 48, 64, 48],
      });
    } else {
      gfx.fitToScreen();
    }
  }

  addNode(shape: MermaidVisualNodeShape): string | null {
    if (!this.host || this.host.store.readonly) return null;
    const owner = this.ensureOwner();
    if (!owner) return null;
    const [ok, result] = this.host.std.command.exec(addMermaidGfxNodeCommand, {
      model: owner,
      shape,
    });
    const nodeId = result?.nodeId ?? "";
    if (!ok || !nodeId) return null;
    const group = resolveMermaidProjectionGroup(owner);
    const gfx = this.gfx;
    if (group && gfx) {
      const nodeElement = getMermaidGfxNode(this.host.store, group, nodeId);
      if (nodeElement) {
        gfx.selection.set({ editing: false, elements: [nodeElement.id] });
        this.revealBound(nodeElement.xywh);
      }
    }
    this.refresh();
    return nodeId;
  }

  setSelectedNodeShape(shape: MermaidVisualNodeShape): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { nodeIds } = this.getSelectionIdentities();
    if (!model || !nodeIds.length) return false;
    let next = model;
    for (const nodeId of nodeIds) {
      next = setMermaidVisualNodeShape(next, nodeId, shape);
    }
    return this.applyModel(owner, next);
  }

  connectNodes(sourceNodeId: string, targetNodeId: string): string | null {
    if (!this.host || this.host.store.readonly) return null;
    const owner = this.findOwner();
    if (
      !owner ||
      !sourceNodeId ||
      !targetNodeId ||
      sourceNodeId === targetNodeId
    ) {
      return null;
    }
    const [ok, result] = this.host.std.command.exec(addMermaidGfxEdgeCommand, {
      model: owner,
      sourceNodeId,
      targetNodeId,
    });
    const edgeId = result?.edgeId ?? "";
    if (!ok || !edgeId) return null;
    const group = resolveMermaidProjectionGroup(owner);
    const gfx = this.gfx;
    if (group && gfx) {
      const connector = getMermaidGfxConnector(this.host.store, group, edgeId);
      if (connector) {
        gfx.selection.set({ editing: false, elements: [connector.id] });
      }
    }
    this.refresh();
    return edgeId;
  }

  addSubgraph(): boolean {
    if (!this.host || this.host.store.readonly) return false;
    const owner = this.ensureOwner();
    if (!owner) return false;
    const { nodeIds } = this.getSelectionIdentities();
    const [ok] = this.host.std.command.exec(addMermaidGfxSubgraphCommand, {
      model: owner,
      selectedNodeIds: nodeIds,
    });
    if (ok) this.refresh();
    return ok;
  }

  setDirection(direction: MermaidVisualDirection): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    if (!model || model.direction === direction) return false;
    const next = layoutMeasuredFlowchart({
      ...model,
      direction,
    });
    const applied = this.applyModel(owner, next);
    if (applied && next.nodes.length > 0) this.fitDiagram();
    return applied;
  }

  applyAutoLayout(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    if (!model || !model.nodes.length) return false;
    const applied = this.applyModel(owner, layoutMeasuredFlowchart(model));
    if (applied) this.fitDiagram();
    return applied;
  }

  setSemanticStyle(style: MermaidVisualSemanticStyle | ""): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    if (!model) return false;
    const { nodeIds, edgeIds } = this.getSelectionIdentities();
    if (nodeIds.length) {
      let next = model;
      for (const nodeId of nodeIds) {
        next = setMermaidVisualNodeStyleClass(next, nodeId, style);
      }
      return this.applyModel(owner, next);
    }
    if (edgeIds.length === 1) {
      return this.applyModel(
        owner,
        setMermaidVisualEdgeStyleStatement(model, edgeIds[0]!, style),
      );
    }
    return false;
  }

  setEdgeStyle(style: MermaidVisualEdgeStyle): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { edgeIds } = this.getSelectionIdentities();
    if (!model || edgeIds.length !== 1) return false;
    return this.applyModel(
      owner,
      setMermaidVisualEdgeStyle(model, edgeIds[0]!, style),
    );
  }

  setEdgeLinkType(linkType: MermaidVisualEdgeLinkType): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { edgeIds } = this.getSelectionIdentities();
    if (!model || edgeIds.length !== 1) return false;
    return this.applyModel(
      owner,
      setMermaidVisualEdgeLinkType(model, edgeIds[0]!, linkType),
    );
  }

  renameSelectedEdge(label: string): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { edgeIds } = this.getSelectionIdentities();
    if (!model || edgeIds.length !== 1) return false;
    return this.applyModel(
      owner,
      renameFlowchartGfxEdge(model, edgeIds[0]!, label),
    );
  }

  setTextFormat(patch: FlowchartTextFormatPatch): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    if (!model) return false;
    const { nodeIds, edgeIds, subgraphIds } = this.getSelectionIdentities();
    const targets: Array<{
      kind: "node" | "edge" | "subgraph";
      editKey: string;
    }> = [
      ...nodeIds.map((editKey) => ({ kind: "node" as const, editKey })),
      ...edgeIds.map((editKey) => ({ kind: "edge" as const, editKey })),
      ...subgraphIds.map((editKey) => ({ kind: "subgraph" as const, editKey })),
    ];
    if (!targets.length) return false;
    return this.applyModel(
      owner,
      setFlowchartTextFormat(model, targets, patch),
    );
  }

  stepFontSize(delta: -1 | 1): boolean {
    const current = this.snapshot.textFormat?.fontSize ?? 14;
    const sizes = [...FLOWCHART_FONT_SIZES];
    let index = sizes.findIndex((size) => size >= current);
    if (index < 0) index = sizes.length - 1;
    const target =
      delta > 0
        ? sizes[
            Math.min(
              sizes.length - 1,
              index + (sizes[index] === current ? 1 : 0),
            )
          ]
        : sizes[Math.max(0, index - 1)];
    if (!target || target === current) return false;
    return this.setTextFormat({ fontSize: target });
  }

  toggleNodeMarkdown(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { nodeIds } = this.getSelectionIdentities();
    if (!model || nodeIds.length !== 1) return false;
    const nodeId = nodeIds[0]!;
    const node = model.nodes.find((item) => item.id === nodeId);
    if (!node) return false;
    return this.applyModel(owner, {
      ...model,
      nodes: model.nodes.map((item) =>
        item.id === nodeId
          ? withFlowchartNodeMarkdown(item, !flowchartNodeData(item).markdown)
          : item,
      ),
    });
  }

  setNodeLink(url: string): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { nodeIds } = this.getSelectionIdentities();
    if (!model || nodeIds.length !== 1) return false;
    const next = setFlowchartNodeLink(model, nodeIds[0]!, url);
    if (!next) return false;
    return this.applyModel(owner, next);
  }

  assignNodeGroup(subgraphId: string): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { nodeIds } = this.getSelectionIdentities();
    if (!model || !nodeIds.length) return false;
    return this.applyModel(
      owner,
      reparentFlowchartGfxNodes(model, nodeIds, subgraphId),
    );
  }

  renameSelectedSubgraph(title: string): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { subgraphIds } = this.getSelectionIdentities();
    if (!model || subgraphIds.length !== 1 || !title.trim()) return false;
    return this.applyModel(
      owner,
      renameFlowchartGfxSubgraph(model, subgraphIds[0]!, title.trim()),
    );
  }

  setSubgraphDirection(direction: MermaidVisualDirection | ""): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { subgraphIds } = this.getSelectionIdentities();
    if (!model || subgraphIds.length !== 1) return false;
    return this.applyModel(
      owner,
      setMermaidVisualSubgraphDirection(model, subgraphIds[0]!, direction),
    );
  }

  reparentSelectedSubgraph(parentId: string): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { subgraphIds } = this.getSelectionIdentities();
    if (!model || subgraphIds.length !== 1) return false;
    const next = reparentFlowchartGfxSubgraph(model, subgraphIds[0]!, parentId);
    return next ? this.applyModel(owner, next) : false;
  }

  reorderSelectedSubgraph(direction: "up" | "down"): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { subgraphIds } = this.getSelectionIdentities();
    if (!model || subgraphIds.length !== 1) return false;
    const next = reorderFlowchartGfxSubgraph(
      model,
      subgraphIds[0]!,
      direction === "up" ? -1 : 1,
    );
    return next ? this.applyModel(owner, next) : false;
  }

  addComment(text: string): boolean {
    const owner = this.findOwner();
    if (!owner || !text.trim()) return false;
    const model = this.readVisualModel(owner);
    if (!model) return false;
    const next = addFlowchartComment(model, this.currentCommentAnchor(), text);
    return next ? this.applyModel(owner, next) : false;
  }

  deleteComment(commentId: string): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    if (!model) return false;
    const next = deleteFlowchartComment(model, commentId);
    return next ? this.applyModel(owner, next) : false;
  }

  duplicateSelection(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readVisualModel(owner);
    const { nodeIds } = this.getSelectionIdentities();
    if (!model || !nodeIds.length) return false;
    const duplicated = duplicateFlowchartGfxSelection(model, nodeIds, {
      x: 48,
      y: 48,
    });
    if (!duplicated) return false;
    const applied = this.applyModel(owner, duplicated.visualModel);
    if (applied) {
      const group = resolveMermaidProjectionGroup(owner);
      const gfx = this.gfx;
      if (group && gfx && this.host) {
        const elementIds = duplicated.nodeIds
          .map((id) => getMermaidGfxNode(this.host!.store, group, id)?.id)
          .filter((id): id is string => Boolean(id));
        if (elementIds.length) {
          gfx.selection.set({ editing: false, elements: elementIds });
        }
      }
    }
    return applied;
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

  applySource(nextSource: string): { ok: true } | { ok: false; error: string } {
    if (!this.host || this.host.store.readonly) {
      return { ok: false, error: "Read-only diagram" };
    }
    const owner = this.ensureOwner();
    if (!owner) {
      return { ok: false, error: "Diagram owner unavailable" };
    }
    const parsed = parseMermaidSourceToGfxVisualModel(nextSource);
    if (!parsed.model || !isFlowchartDiagramType(parsed.diagramType)) {
      return {
        ok: false,
        error: "Invalid Mermaid Flowchart syntax",
      };
    }
    const laidOut = layoutMeasuredFlowchart(parsed.model, { fromSource: true });
    const applied = this.applyModel(owner, laidOut);
    if (!applied) {
      return { ok: false, error: "Could not apply Mermaid source" };
    }
    if (laidOut.nodes.length > 0) this.fitDiagram();
    return { ok: true };
  }

  loadExampleTemplate(source: string): boolean {
    const result = this.applySource(source);
    return result.ok;
  }

  exportMmd(title: string) {
    const fileName = `${normalizeMermaidExportFileName(title)}.mmd`;
    downloadBlob(
      new Blob([this.snapshot.source], { type: "text/plain;charset=utf-8" }),
      fileName,
    );
  }

  async exportSvg(title: string) {
    const rendered = await renderMermaidSvg(this.snapshot.source);
    const fileName = `${normalizeMermaidExportFileName(title)}.svg`;
    downloadBlob(
      new Blob([rendered.svg], { type: "image/svg+xml;charset=utf-8" }),
      fileName,
    );
  }
}
