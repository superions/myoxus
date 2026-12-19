// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  addFlowchartComment,
  addMermaidGfxEdgeCommand,
  addMermaidGfxNodeCommand,
  addMermaidGfxSubgraphCommand,
  canReparentFlowchartGfxSubgraph,
  deleteFlowchartComment,
  duplicateFlowchartGfxSelection,
  flowchartCommentAnchorLabel,
  flowchartComments,
  flowchartNodeData,
  flowchartNodeLink,
  getMermaidBlockSource,
  getMermaidGfxNode,
  layoutMeasuredFlowchart,
  readFlowchartEdgeSemanticStyle,
  readFlowchartNodeSemanticStyle,
  readFlowchartTextFormat,
  renameFlowchartGfxEdge,
  renameFlowchartGfxSubgraph,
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
  type MermaidVisualNodeShape,
  type MermaidVisualSemanticStyle,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramSourceApplyResult,
  type DiagramStudioBaseSnapshot,
} from "../diagram-studio/base-controller";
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

export type FlowchartAuthoringSnapshot = DiagramStudioBaseSnapshot & {
  readonly direction: MermaidVisualDirection;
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
  readonly selectionKind:
    "none" | "node" | "multi-node" | "edge" | "subgraph" | "multi";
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

/**
 * External-store controller bridging the docked Flowchart Studio Ribbon
 * directly to `@virgultum/block-mermaid` Flowchart commands. Operates cleanly
 * even when the Flowchart is completely blank (0 nodes) and nothing is selected.
 */
export class FlowchartAuthoringController extends DiagramStudioBaseController<FlowchartAuthoringSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected override matchesDiagramType(
    diagramType: string | undefined,
  ): boolean {
    return diagramType === "flowchart" || diagramType === "flowchart-elk";
  }

  protected override defaultStarterSource(): string {
    return "flowchart TD\n";
  }

  protected override defaultOwnerTitle(): string {
    return "Flowchart";
  }

  protected override computeSnapshot(): FlowchartAuthoringSnapshot {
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
    } else if (nodeIds.length > 1 && !edgeIds.length && !subgraphIds.length) {
      selectionKind = "multi-node";
      for (const id of nodeIds) {
        textTargets.push({ kind: "node", editKey: id });
      }
    } else if (edgeIds.length === 1 && !nodeIds.length && !subgraphIds.length) {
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
    } else if (subgraphIds.length === 1 && !nodeIds.length && !edgeIds.length) {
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
    } else if (nodeIds.length + edgeIds.length + subgraphIds.length > 0) {
      selectionKind = "multi";
      for (const id of nodeIds) {
        textTargets.push({ kind: "node", editKey: id });
      }
      for (const id of edgeIds) {
        textTargets.push({ kind: "edge", editKey: id });
      }
      for (const id of subgraphIds) {
        textTargets.push({ kind: "subgraph", editKey: id });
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
    this.selectGfxNode(owner, nodeId);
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
    this.selectGfxEdge(owner, edgeId);
    this.refresh();
    return edgeId;
  }

  addSubgraph(): boolean {
    if (!this.host || this.host.store.readonly) return false;
    const owner = this.ensureOwner();
    if (!owner) return false;
    const { nodeIds } = this.getSelectionIdentities();
    let [ok, result] = this.host.std.command.exec(
      addMermaidGfxSubgraphCommand,
      {
        model: owner,
        selectedNodeIds: nodeIds,
      },
    );
    if (!ok && nodeIds.length > 0) {
      // Selected nodes span different parent groups; create an empty top-level group instead of silently no-oping.
      [ok, result] = this.host.std.command.exec(addMermaidGfxSubgraphCommand, {
        model: owner,
        selectedNodeIds: [],
      });
    }
    if (!ok) return false;
    if (result?.subgraphId) {
      const createdModel = this.readVisualModel(owner);
      const created = createdModel?.subgraphs?.find(
        (sg) => sg.id === result.subgraphId,
      );
      if (createdModel && created && created.nodeIds.length > 0) {
        const members = new Set(created.nodeIds);
        const overlapsSibling = createdModel.nodes.some(
          (node) =>
            !members.has(node.id) &&
            node.x < created.x + created.width + 12 &&
            node.x + node.width + 12 > created.x &&
            node.y < created.y + created.height + 12 &&
            node.y + node.height + 12 > created.y,
        );
        const clippedMember = createdModel.nodes.some(
          (node) =>
            members.has(node.id) &&
            (node.x - created.x < 16 || node.y - created.y < 32),
        );
        if (overlapsSibling || clippedMember) {
          this.applyModel(owner, layoutMeasuredFlowchart(createdModel));
        }
      }
      this.selectGfxSubgraph(owner, result.subgraphId);
    }
    this.refresh();
    return true;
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

  override applySource(nextSource: string): DiagramSourceApplyResult {
    if (!this.host || this.host.store.readonly) {
      return { ok: false, error: "Read-only diagram" };
    }
    const owner = this.ensureOwner();
    if (!owner) {
      return { ok: false, error: "Diagram owner unavailable" };
    }
    return this.applySourceMutation(owner, nextSource, {
      invalidSyntaxError: "Invalid Mermaid Flowchart syntax",
      fitWhenPopulated: true,
      preserveSourceBytes: false,
      transformVisualModel: (model) =>
        layoutMeasuredFlowchart(model, { fromSource: true }),
    });
  }
}
