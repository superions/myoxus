// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  addMindmapNode,
  addMindmapSibling,
  deleteMindmapSubtrees,
  duplicateMindmapSubtrees,
  editMindmapNode,
  getMermaidBlockSource,
  moveMindmapSubtree,
  projectMindmapTree,
  readMindmapProjectionModel,
  readMindmapProjectionOptions,
  type MermaidMindmapModel,
  type MermaidMindmapShape,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type MindmapSelectedNode = {
  readonly sourceKey: string;
  readonly id: string;
  readonly label: string;
  readonly shape: MermaidMindmapShape;
  readonly isRoot: boolean;
  readonly parentKey: string | null;
  readonly canMoveUp: boolean;
  readonly canMoveDown: boolean;
};

export type MindmapStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly rootKey: string | null;
  readonly nodes: ReadonlyArray<{
    readonly sourceKey: string;
    readonly id: string;
    readonly label: string;
    readonly depth: number;
    readonly shape: MermaidMindmapShape;
    readonly isRoot: boolean;
  }>;
  readonly selectionKind: "none" | "node" | "multi-node";
  readonly selectedNodeKeys: readonly string[];
  readonly selectedNode: MindmapSelectedNode | null;
};

const EMPTY_SNAPSHOT: MindmapStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "mindmap\n",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  rootKey: null,
  nodes: [],
  selectionKind: "none",
  selectedNodeKeys: [],
  selectedNode: null,
};

/**
 * External-store controller bridging the docked Mindmap Studio Ribbon to
 * `@virgultum/block-mermaid` Mindmap source commands and native Edgeless GFX
 * projection.
 */
export class MindmapStudioController extends DiagramStudioBaseController<MindmapStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected override matchesDiagramType(
    diagramType: string | undefined,
  ): boolean {
    return diagramType === "mindmap";
  }

  protected override defaultStarterSource(): string {
    return "mindmap\n";
  }

  protected override defaultOwnerTitle(): string {
    return "Mindmap";
  }

  protected override computeSnapshot(): MindmapStudioSnapshot {
    if (!this.host) return EMPTY_SNAPSHOT;
    const store = this.host.store;
    const gfx = this.gfx;
    const activeTool =
      gfx?.tool.currentToolName$.peek() === "pan" ? "pan" : "default";
    const canUndo = store.canUndo;
    const canRedo = store.canRedo;
    const owner = this.findOwner();
    if (!owner) {
      return { ...EMPTY_SNAPSHOT, canUndo, canRedo, activeTool };
    }

    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readMindmapProjectionModel(source, visual ?? undefined);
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

    const { nodeIds } = this.getSelectionIdentities();
    const nodes = model.nodes.map((n) => ({
      sourceKey: n.sourceKey,
      id: n.id,
      label: n.label || n.id,
      depth: n.depth,
      shape: n.shape,
      isRoot: n.root,
    }));
    const rootNode = model.nodes.find((n) => n.root) ?? model.nodes[0] ?? null;

    const selectedNodeKeys = nodeIds
      .map(
        (id) =>
          model.nodes.find((n) => n.sourceKey === id || n.id === id)?.sourceKey,
      )
      .filter((key): key is string => Boolean(key));

    let selectionKind: MindmapStudioSnapshot["selectionKind"] = "none";
    let selectedNode: MindmapSelectedNode | null = null;

    if (selectedNodeKeys.length === 1) {
      const node = model.nodes.find((n) => n.sourceKey === selectedNodeKeys[0]);
      if (node) {
        selectionKind = "node";
        const parent = node.parentId
          ? model.nodes.find((n) => n.id === node.parentId)
          : null;
        const siblings = node.parentId
          ? model.nodes.filter((n) => n.parentId === node.parentId)
          : [];
        const siblingIndex = siblings.findIndex(
          (n) => n.sourceKey === node.sourceKey,
        );
        selectedNode = {
          sourceKey: node.sourceKey,
          id: node.id,
          label: node.label || node.id,
          shape: node.shape,
          isRoot: node.root,
          parentKey: parent?.sourceKey ?? null,
          canMoveUp: !node.root && siblingIndex > 0,
          canMoveDown:
            !node.root &&
            siblingIndex >= 0 &&
            siblingIndex < siblings.length - 1,
        };
      }
    } else if (selectedNodeKeys.length > 1) {
      selectionKind = "multi-node";
    }

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: model.nodes.length,
      edgeCount: Math.max(0, model.nodes.length - 1),
      subgraphCount: 0,
      canUndo,
      canRedo,
      activeTool,
      rootKey: rootNode?.sourceKey ?? null,
      nodes,
      selectionKind,
      selectedNodeKeys,
      selectedNode,
    };
  }

  private commitMindmapCommand(
    run: (model: MermaidMindmapModel) => {
      readonly status: string;
      readonly changed: boolean;
      readonly source: string;
      readonly model: MermaidMindmapModel;
      readonly selection?: string;
    },
    options?: {
      readonly selectResult?: boolean;
      readonly fitWhenPopulated?: boolean;
    },
  ): boolean {
    if (!this.host || this.host.store.readonly) return false;
    const owner = this.ensureOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readMindmapProjectionModel(source, visual ?? undefined);
    if (!model) return false;
    const wasBlank = model.nodes.length === 0;
    const res = run(model);
    if (!res.changed || res.status === "rejected") return false;
    const projectionOptions = readMindmapProjectionOptions(visual ?? undefined);
    const nextVisual = projectMindmapTree(res.model, projectionOptions);
    const applied = this.applySourceMutation(owner, res.source, {
      invalidSyntaxError: "Invalid Mermaid Mindmap syntax",
      fitWhenPopulated: options?.fitWhenPopulated ?? wasBlank,
      visualModel: nextVisual,
    });
    if (!applied.ok) return false;
    if (options?.selectResult !== false && res.selection) {
      this.selectGfxNode(owner, res.selection);
      this.refresh();
    }
    return true;
  }

  addRoot(shape: MermaidMindmapShape = "rounded"): boolean {
    return this.commitMindmapCommand(
      (model) => {
        if (model.nodes.length > 0) {
          const root = model.nodes.find((n) => n.root) ?? model.nodes[0]!;
          const count = model.nodes.length + 1;
          return addMindmapNode(model, `Topic ${count}`, root.sourceKey, shape);
        }
        return addMindmapNode(model, "Central Topic", undefined, shape);
      },
      { selectResult: true, fitWhenPopulated: true },
    );
  }

  addChild(shape: MermaidMindmapShape = "default"): boolean {
    const targetKey =
      this.snapshot.selectedNode?.sourceKey ?? this.snapshot.rootKey;
    if (!targetKey) {
      return this.addRoot(shape);
    }
    return this.commitMindmapCommand(
      (model) => {
        const count = model.nodes.length + 1;
        return addMindmapNode(model, `Topic ${count}`, targetKey, shape);
      },
      { selectResult: true },
    );
  }

  addSibling(shape: MermaidMindmapShape = "default"): boolean {
    const selected = this.snapshot.selectedNode;
    if (!selected || selected.isRoot) return false;
    return this.commitMindmapCommand(
      (model) => {
        const count = model.nodes.length + 1;
        return addMindmapSibling(
          model,
          `Topic ${count}`,
          selected.sourceKey,
          shape,
        );
      },
      { selectResult: true },
    );
  }

  renameSelected(label: string): boolean {
    const selected = this.snapshot.selectedNode;
    if (!selected || !label.trim()) return false;
    return this.commitMindmapCommand((model) =>
      editMindmapNode(model, selected.sourceKey, { label: label.trim() }),
    );
  }

  setSelectedShape(shape: MermaidMindmapShape): boolean {
    const selected = this.snapshot.selectedNode;
    if (!selected) {
      return this.snapshot.nodeCount === 0
        ? this.addRoot(shape)
        : this.addChild(shape);
    }
    return this.commitMindmapCommand((model) =>
      editMindmapNode(model, selected.sourceKey, { shape }),
    );
  }

  moveSelectedSibling(direction: "up" | "down"): boolean {
    const selected = this.snapshot.selectedNode;
    if (!selected || selected.isRoot || !selected.parentKey) return false;
    return this.commitMindmapCommand((model) => {
      const node = model.nodes.find((n) => n.sourceKey === selected.sourceKey);
      if (!node || !node.parentId) {
        return {
          status: "no-op",
          changed: false,
          source: model.sourceDocument.source,
          model,
        };
      }
      const siblings = model.nodes.filter((n) => n.parentId === node.parentId);
      const index = siblings.findIndex(
        (n) => n.sourceKey === selected.sourceKey,
      );
      if (direction === "up" && index > 0) {
        return moveMindmapSubtree(
          model,
          selected.sourceKey,
          selected.parentKey!,
          siblings[index - 1]!.sourceKey,
        );
      }
      if (direction === "down" && index >= 0 && index < siblings.length - 1) {
        const afterKey = siblings[index + 2]?.sourceKey;
        return moveMindmapSubtree(
          model,
          selected.sourceKey,
          selected.parentKey!,
          afterKey,
        );
      }
      return {
        status: "no-op",
        changed: false,
        source: model.sourceDocument.source,
        model,
      };
    });
  }

  duplicateSelected(): boolean {
    const keys = this.snapshot.selectedNodeKeys;
    if (!keys.length || this.snapshot.selectedNode?.isRoot) return false;
    return this.commitMindmapCommand(
      (model) => duplicateMindmapSubtrees(model, keys),
      { selectResult: true },
    );
  }

  rebalanceLayout(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readMindmapProjectionModel(source, visual ?? undefined);
    if (!model || model.nodes.length === 0) return false;
    const nextVisual = projectMindmapTree(model, {
      ...readMindmapProjectionOptions(visual ?? undefined),
      layout: 2,
      rootSides: new Map(),
    });
    const applied = this.applyModel(owner, nextVisual);
    if (applied) this.fitDiagram();
    return applied;
  }

  override deleteSelection(): boolean {
    const keys = this.snapshot.selectedNodeKeys;
    if (!keys.length) return super.deleteSelection();
    return this.commitMindmapCommand(
      (model) => deleteMindmapSubtrees(model, keys),
      { selectResult: true },
    );
  }
}
