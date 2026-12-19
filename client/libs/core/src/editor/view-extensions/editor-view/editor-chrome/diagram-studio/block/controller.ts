// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  blockCommandReflowScopes,
  blockGroupAllowed,
  blockModelToVisual,
  getMermaidBlockSource,
  readBlockProjectionModel,
  reconcileBlockVisual,
  runBlockCommand,
  type BlockCommandArgs,
  type BlockCommandName,
  type MermaidBlockDiagramModel,
  type MermaidBlockDirection,
  type MermaidBlockNodeSyntax,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type BlockNodeSummary = {
  readonly sourceKey: string;
  readonly id: string;
  readonly label: string;
  readonly syntax: MermaidBlockNodeSyntax;
  readonly span: number;
  readonly parentKey: string | null;
  readonly directions: readonly MermaidBlockDirection[];
};

export type BlockGroupSummary = {
  readonly sourceKey: string;
  readonly bodyKey: string;
  readonly id: string;
  readonly label: string;
  readonly columns: number;
  readonly span: number;
  readonly explicitId: boolean;
  readonly parentKey: string | null;
};

export type BlockSpaceSummary = {
  readonly sourceKey: string;
  readonly id: string;
  readonly span: number;
  readonly parentKey: string | null;
};

export type BlockEdgeSummary = {
  readonly sourceKey: string;
  readonly from: string;
  readonly to: string;
  readonly label: string;
  readonly token: string;
};

export type BlockConnectableItem = {
  readonly id: string;
  readonly label: string;
  readonly sourceKey: string;
};

export type BlockStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly columns: number;
  readonly nodes: readonly BlockNodeSummary[];
  readonly groups: readonly BlockGroupSummary[];
  readonly spaces: readonly BlockSpaceSummary[];
  readonly edges: readonly BlockEdgeSummary[];
  readonly connectableItems: readonly BlockConnectableItem[];
  readonly selectedNode: BlockNodeSummary | null;
  readonly selectedGroup: BlockGroupSummary | null;
  readonly selectedSpace: BlockSpaceSummary | null;
  readonly selectedEdge: BlockEdgeSummary | null;
  readonly selectedCount: number;
};

const EMPTY_SNAPSHOT: BlockStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  columns: 3,
  nodes: [],
  groups: [],
  spaces: [],
  edges: [],
  connectableItems: [],
  selectedNode: null,
  selectedGroup: null,
  selectedSpace: null,
  selectedEdge: null,
  selectedCount: 0,
};

export class BlockStudioController extends DiagramStudioBaseController<BlockStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected matchesDiagramType(diagramType: string | undefined): boolean {
    return diagramType === "block";
  }

  protected defaultStarterSource(): string {
    return "block-beta\n  columns 3\n";
  }

  protected defaultOwnerTitle(): string {
    return "Block";
  }

  private readDomainModel(
    owner = this.findOwner(),
  ): MermaidBlockDiagramModel | null {
    if (!owner) return null;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner) ?? undefined;
    return readBlockProjectionModel(source, visual);
  }

  private nextIdentifier(
    model: MermaidBlockDiagramModel,
    prefix: string,
  ): string {
    const used = new Set([
      ...model.nodes.map((n) => n.id),
      ...model.groups.map((g) => g.id),
    ]);
    let index = 1;
    while (used.has(`${prefix}${index}`)) index++;
    return `${prefix}${index}`;
  }

  protected computeSnapshot(): BlockStudioSnapshot {
    if (!this.host) return EMPTY_SNAPSHOT;
    const owner = this.findOwner();
    const gfx = this.gfx;
    const activeTool =
      gfx?.tool.currentToolName$.value === "pan" ? "pan" : "default";
    if (!owner) {
      return {
        ...EMPTY_SNAPSHOT,
        canUndo: this.host.store.canUndo,
        canRedo: this.host.store.canRedo,
        activeTool,
      };
    }

    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const domain = readBlockProjectionModel(source, visual ?? undefined);
    const { nodeIds, edgeIds, subgraphIds } = this.getSelectionIdentities();

    const nodes: BlockNodeSummary[] = (domain?.nodes ?? []).map((n) => ({
      sourceKey: n.sourceKey,
      id: n.id,
      label: n.label,
      syntax: n.syntax,
      span: n.span,
      parentKey: n.parentKey,
      directions: n.directions,
    }));

    const groups: BlockGroupSummary[] = (domain?.groups ?? []).map((g) => ({
      sourceKey: g.sourceKey,
      bodyKey: g.bodyKey,
      id: g.id,
      label: g.label,
      columns: g.columns,
      span: g.span,
      explicitId: g.explicitId,
      parentKey: g.parentKey,
    }));

    const spaces: BlockSpaceSummary[] = (domain?.spaces ?? []).map((s) => ({
      sourceKey: s.sourceKey,
      id: s.id,
      span: s.span,
      parentKey: s.parentKey,
    }));

    const edges: BlockEdgeSummary[] = (domain?.edges ?? []).map((e) => ({
      sourceKey: e.sourceKey,
      from: e.from,
      to: e.to,
      label: e.label,
      token: e.token,
    }));

    const connectableItems: BlockConnectableItem[] = [
      ...nodes.map((n) => ({
        id: n.id,
        label: n.label || n.id,
        sourceKey: n.sourceKey,
      })),
      ...groups
        .filter((g) => g.explicitId)
        .map((g) => ({
          id: g.id,
          label: g.label || g.id,
          sourceKey: g.sourceKey,
        })),
    ];

    const selectedNode =
      nodeIds.length === 1 && edgeIds.length === 0 && subgraphIds.length === 0
        ? (nodes.find((n) => n.sourceKey === nodeIds[0]) ?? null)
        : null;
    const selectedSpace =
      nodeIds.length === 1 && edgeIds.length === 0 && subgraphIds.length === 0
        ? (spaces.find((s) => s.sourceKey === nodeIds[0]) ?? null)
        : null;
    const selectedGroup =
      subgraphIds.length === 1 && nodeIds.length === 0 && edgeIds.length === 0
        ? (groups.find((g) => g.sourceKey === subgraphIds[0]) ?? null)
        : null;
    const selectedEdge =
      edgeIds.length === 1 && nodeIds.length === 0 && subgraphIds.length === 0
        ? (edges.find((e) => e.sourceKey === edgeIds[0]) ?? null)
        : null;

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: nodes.length,
      edgeCount: edges.length,
      subgraphCount: groups.length,
      canUndo: this.host.store.canUndo,
      canRedo: this.host.store.canRedo,
      activeTool,
      columns: domain?.columns ?? 3,
      nodes,
      groups,
      spaces,
      edges,
      connectableItems,
      selectedNode,
      selectedGroup,
      selectedSpace,
      selectedEdge,
      selectedCount: nodeIds.length + edgeIds.length + subgraphIds.length,
    };
  }

  private commitCommand<K extends BlockCommandName>(
    owner: NonNullable<ReturnType<BlockStudioController["findOwner"]>>,
    name: K,
    args: BlockCommandArgs<K>,
    selectKind?: "node" | "edge" | "subgraph",
  ): boolean {
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const wasBlank =
      model.nodes.length === 0 &&
      model.groups.length === 0 &&
      model.spaces.length === 0;
    const res = runBlockCommand(model, name, args);
    if (res.status === "rejected" || !res.changed) return false;

    const currentVisual = this.readVisualModel(owner);
    const nextVisual = blockModelToVisual(res.model);
    const reflowScopes = blockCommandReflowScopes(name, args, res);
    // Always reconcile against currentVisual so non-reflow edits (renames,
    // connection edits) preserve manual canvas positions.
    const reconciled = currentVisual
      ? reconcileBlockVisual(nextVisual, currentVisual, true, reflowScopes)
      : nextVisual;

    const applied = this.applySourceMutation(owner, res.source, {
      visualModel: reconciled,
      fitWhenPopulated: wasBlank,
    });
    if (!applied.ok) return false;

    if (res.selection) {
      if (selectKind === "node") {
        this.selectGfxNode(owner, res.selection);
        this.refresh();
      } else if (selectKind === "edge") {
        this.selectGfxEdge(owner, res.selection);
        this.refresh();
      } else if (selectKind === "subgraph") {
        this.selectGfxSubgraph(owner, res.selection);
        this.refresh();
      }
    }
    return true;
  }

  addBlock(
    syntax: MermaidBlockNodeSyntax,
    directions?: MermaidBlockDirection[],
  ): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const id = this.nextIdentifier(model, "Block");
    const parent = this.snapshot.selectedGroup?.bodyKey ?? null;
    return this.commitCommand(
      owner,
      "addBlock",
      [
        {
          id,
          label: id,
          syntax,
          parent,
          span: 1,
          directions:
            syntax === "block-arrow" ? (directions ?? ["right"]) : undefined,
        },
      ],
      "node",
    );
  }

  addComposite(): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const id = this.nextIdentifier(model, "Group");
    const { nodeIds } = this.getSelectionIdentities();
    if (blockGroupAllowed(model, nodeIds)) {
      const firstParent =
        [...model.nodes, ...model.spaces].find(
          (item) => item.sourceKey === nodeIds[0],
        )?.parentKey ?? null;
      return this.commitCommand(
        owner,
        "addBlockComposite",
        [
          {
            id,
            label: id,
            parent: firstParent,
            children: nodeIds,
          },
        ],
        "subgraph",
      );
    }
    const parent = this.snapshot.selectedGroup?.bodyKey ?? null;
    return this.commitCommand(
      owner,
      "addBlockComposite",
      [{ id, label: id, parent }],
      "subgraph",
    );
  }

  addSpace(): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    const parent = this.snapshot.selectedGroup?.bodyKey ?? null;
    return this.commitCommand(
      owner,
      "addBlockSpace",
      [{ parent, span: 1 }],
      "node",
    );
  }

  addConnection(args: {
    readonly from: string;
    readonly to: string;
    readonly token?: string;
    readonly label?: string;
  }): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    return this.commitCommand(
      owner,
      "addBlockConnection",
      [
        {
          from: args.from,
          to: args.to,
          token: args.token ?? "-->",
          label: args.label?.trim() || undefined,
        },
      ],
      "edge",
    );
  }

  setColumns(columns: number, forSelectedGroup = false): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    const parent = forSelectedGroup
      ? (this.snapshot.selectedGroup?.bodyKey ?? null)
      : null;
    return this.commitCommand(owner, "updateBlockColumns", [parent, columns]);
  }

  updateSelectedBlock(changes: {
    readonly label?: string;
    readonly syntax?: MermaidBlockNodeSyntax;
    readonly span?: number;
    readonly directions?: MermaidBlockDirection[];
  }): boolean {
    const owner = this.findOwner();
    const target = this.snapshot.selectedNode ?? this.snapshot.selectedGroup;
    if (!owner || !target) return false;
    const selectKind = this.snapshot.selectedGroup ? "subgraph" : "node";
    let patch: {
      id?: string;
      label?: string;
      syntax?: MermaidBlockNodeSyntax;
      span?: number;
      directions?: MermaidBlockDirection[];
    } = { ...changes };
    if (
      this.snapshot.selectedGroup &&
      !this.snapshot.selectedGroup.explicitId &&
      (changes.label !== undefined || changes.syntax !== undefined)
    ) {
      const model = this.readDomainModel(owner);
      if (!model) return false;
      patch = {
        ...patch,
        id: this.nextIdentifier(model, "Group"),
      };
    }
    return this.commitCommand(
      owner,
      "updateBlock",
      [target.sourceKey, patch],
      selectKind,
    );
  }

  updateSelectedSpace(span: number): boolean {
    const owner = this.findOwner();
    const space = this.snapshot.selectedSpace;
    if (!owner || !space) return false;
    return this.commitCommand(
      owner,
      "updateBlockSpace",
      [space.sourceKey, span],
      "node",
    );
  }

  updateSelectedEdge(changes: {
    readonly label?: string;
    readonly token?: string;
  }): boolean {
    const owner = this.findOwner();
    const edge = this.snapshot.selectedEdge;
    if (!owner || !edge) return false;
    return this.commitCommand(
      owner,
      "updateBlockConnection",
      [edge.sourceKey, changes],
      "edge",
    );
  }

  override deleteSelection(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const { nodeIds, edgeIds, subgraphIds } = this.getSelectionIdentities();
    const keys = [...nodeIds, ...edgeIds, ...subgraphIds];
    if (!keys.length) return super.deleteSelection();
    return this.commitCommand(owner, "deleteBlockSelection", [keys]);
  }
}
