// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  addMermaidArchitectureEdge,
  addMermaidArchitectureGroup,
  addMermaidArchitectureJunction,
  addMermaidArchitectureService,
  architectureEdgeGfxData,
  convertMermaidArchitectureNode,
  deleteMermaidArchitectureEdge,
  deleteMermaidArchitectureGroup,
  deleteMermaidArchitectureJunction,
  deleteMermaidArchitectureService,
  generateMermaidArchitectureSource,
  getMermaidBlockSource,
  parseMermaidArchitectureSource,
  parseMermaidSourceToGfxVisualModel,
  setMermaidArchitectureAlignment,
  updateMermaidArchitectureEdge,
  updateMermaidArchitectureGroup,
  updateMermaidArchitectureJunction,
  updateMermaidArchitectureService,
  type MermaidArchitectureModel,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type ArchitecturePort = "L" | "R" | "T" | "B";

export type ArchitectureSelectedService = {
  readonly id: string;
  readonly label: string;
  readonly icon: string;
  readonly iconKind: "icon" | "none" | "text";
  readonly groupId: string;
};

export type ArchitectureSelectedJunction = {
  readonly id: string;
  readonly groupId: string;
};

export type ArchitectureSelectedGroup = {
  readonly id: string;
  readonly label: string;
  readonly icon: string;
  readonly parentId: string;
};

export type ArchitectureSelectedEdge = {
  readonly id: string;
  readonly from: string;
  readonly to: string;
  readonly fromPort: ArchitecturePort;
  readonly toPort: ArchitecturePort;
  readonly fromArrow: boolean;
  readonly toArrow: boolean;
  readonly label: string;
};

export type ArchitectureStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly nodes: ReadonlyArray<{
    readonly id: string;
    readonly label: string;
    readonly kind: "service" | "junction";
    readonly icon: string;
    readonly groupId: string;
  }>;
  readonly groups: ReadonlyArray<{
    readonly id: string;
    readonly label: string;
    readonly icon: string;
    readonly parentId: string;
  }>;
  readonly selectionKind:
    "none" | "service" | "junction" | "multi-node" | "group" | "edge";
  readonly selectedNodeIds: readonly string[];
  readonly selectedService: ArchitectureSelectedService | null;
  readonly selectedJunction: ArchitectureSelectedJunction | null;
  readonly selectedGroup: ArchitectureSelectedGroup | null;
  readonly selectedEdge: ArchitectureSelectedEdge | null;
};

const EMPTY_SNAPSHOT: ArchitectureStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "architecture-beta\n",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  nodes: [],
  groups: [],
  selectionKind: "none",
  selectedNodeIds: [],
  selectedService: null,
  selectedJunction: null,
  selectedGroup: null,
  selectedEdge: null,
};

const ICON_DEFAULT_LABEL: Record<string, string> = {
  "": "Service",
  server: "Server",
  database: "Database",
  cloud: "Cloud",
  disk: "Storage",
  internet: "Internet",
};

/**
 * External-store controller bridging the docked Architecture Studio Ribbon
 * directly to `@virgultum/block-mermaid` Architecture commands and native
 * Edgeless GFX projection.
 */
export class ArchitectureStudioController extends DiagramStudioBaseController<ArchitectureStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected override matchesDiagramType(
    diagramType: string | undefined,
  ): boolean {
    return (
      diagramType === "architecture" || diagramType === "architecture-beta"
    );
  }

  protected override defaultStarterSource(): string {
    return "architecture-beta\n";
  }

  protected override defaultOwnerTitle(): string {
    return "Architecture";
  }

  protected override computeSnapshot(): ArchitectureStudioSnapshot {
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
    const model = parseMermaidArchitectureSource(source);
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
    const nodes = [
      ...model.services.map((s) => ({
        id: s.id,
        label: s.label || s.id,
        kind: "service" as const,
        icon: s.hasIcon ? s.icon : "",
        groupId: s.groupId,
      })),
      ...model.junctions.map((j) => ({
        id: j.id,
        label: j.id,
        kind: "junction" as const,
        icon: "",
        groupId: j.groupId,
      })),
    ];
    const groups = model.groups.map((g) => ({
      id: g.id,
      label: g.label || g.id,
      icon: g.hasIcon ? g.icon : "",
      parentId: g.parentId,
    }));

    let selectionKind: ArchitectureStudioSnapshot["selectionKind"] = "none";
    let selectedService: ArchitectureSelectedService | null = null;
    let selectedJunction: ArchitectureSelectedJunction | null = null;
    let selectedGroup: ArchitectureSelectedGroup | null = null;
    let selectedEdge: ArchitectureSelectedEdge | null = null;

    if (edgeIds.length === 1) {
      const vEdge = visual?.edges.find((e) => e.id === edgeIds[0]);
      const sourceEdgeId =
        (vEdge ? architectureEdgeGfxData(vEdge)?.sourceId : undefined) ??
        edgeIds[0];
      const edge = model.edges.find((e) => e.id === sourceEdgeId);
      if (edge) {
        selectionKind = "edge";
        selectedEdge = {
          id: edge.id,
          from: edge.from,
          to: edge.to,
          fromPort: (edge.fromPort as ArchitecturePort) || "R",
          toPort: (edge.toPort as ArchitecturePort) || "L",
          fromArrow: edge.fromArrow,
          toArrow: edge.toArrow,
          label: edge.label,
        };
      }
    } else if (subgraphIds.length === 1 && nodeIds.length === 0) {
      const group = model.groups.find((g) => g.id === subgraphIds[0]);
      if (group) {
        selectionKind = "group";
        selectedGroup = {
          id: group.id,
          label: group.label || group.id,
          icon: group.hasIcon ? group.icon : "",
          parentId: group.parentId,
        };
      }
    } else if (nodeIds.length === 1) {
      const service = model.services.find((s) => s.id === nodeIds[0]);
      if (service) {
        selectionKind = "service";
        selectedService = {
          id: service.id,
          label: service.label || service.id,
          icon: service.hasIcon ? service.icon : "",
          iconKind: service.iconKind,
          groupId: service.groupId,
        };
      } else {
        const junction = model.junctions.find((j) => j.id === nodeIds[0]);
        if (junction) {
          selectionKind = "junction";
          selectedJunction = {
            id: junction.id,
            groupId: junction.groupId,
          };
        }
      }
    } else if (nodeIds.length > 1) {
      selectionKind = "multi-node";
    }

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: nodes.length,
      edgeCount: model.edges.length,
      subgraphCount: groups.length,
      canUndo,
      canRedo,
      activeTool,
      nodes,
      groups,
      selectionKind,
      selectedNodeIds: nodeIds,
      selectedService,
      selectedJunction,
      selectedGroup,
      selectedEdge,
    };
  }

  private commitArchitectureCommand(
    run: (model: MermaidArchitectureModel) => {
      readonly changed: boolean;
      readonly model: MermaidArchitectureModel;
      readonly selectionAfter?: {
        readonly id?: string;
        readonly kind: string;
      };
    },
    options?: { readonly fitWhenPopulated?: boolean },
  ): boolean {
    if (!this.host || this.host.store.readonly) return false;
    const owner = this.ensureOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const model = parseMermaidArchitectureSource(source);
    if (!model) return false;
    const wasBlank =
      model.services.length === 0 &&
      model.junctions.length === 0 &&
      model.groups.length === 0;
    const res = run(model);
    if (!res.changed) return false;
    const nextSource = generateMermaidArchitectureSource(res.model);
    const applied = this.applySourceMutation(owner, nextSource, {
      invalidSyntaxError: "Invalid Mermaid Architecture syntax",
      fitWhenPopulated: options?.fitWhenPopulated ?? wasBlank,
    });
    if (!applied.ok) return false;
    if (res.selectionAfter?.id) {
      if (
        res.selectionAfter.kind === "service" ||
        res.selectionAfter.kind === "junction"
      ) {
        this.selectGfxNode(owner, res.selectionAfter.id);
      } else if (res.selectionAfter.kind === "group") {
        this.selectGfxSubgraph(owner, res.selectionAfter.id);
      } else if (res.selectionAfter.kind === "edge") {
        const visual = this.readVisualModel(owner);
        const visualEdge = visual?.edges.find(
          (e) =>
            e.id === res.selectionAfter?.id ||
            architectureEdgeGfxData(e)?.sourceId === res.selectionAfter?.id,
        );
        this.selectGfxEdge(owner, visualEdge?.id ?? res.selectionAfter.id);
      }
      this.refresh();
    }
    return true;
  }

  addService(icon = ""): boolean {
    const labelBase = ICON_DEFAULT_LABEL[icon] ?? "Service";
    const groupId = this.snapshot.selectedGroup?.id ?? "";
    return this.commitArchitectureCommand((model) => {
      const count = model.services.length + 1;
      const label = count === 1 ? labelBase : `${labelBase} ${count}`;
      return addMermaidArchitectureService(model, {
        groupId,
        hasIcon: Boolean(icon),
        icon,
        iconKind: icon ? "icon" : "none",
        hasLabel: true,
        label,
      });
    });
  }

  addJunction(): boolean {
    const groupId = this.snapshot.selectedGroup?.id ?? "";
    return this.commitArchitectureCommand((model) =>
      addMermaidArchitectureJunction(model, { groupId }),
    );
  }

  addGroup(icon = ""): boolean {
    const labelBase = icon
      ? `${ICON_DEFAULT_LABEL[icon] ?? "Group"} Group`
      : "Group";
    const selectedMembers =
      this.snapshot.selectedNodeIds.length >= 2
        ? [...this.snapshot.selectedNodeIds]
        : [];
    return this.commitArchitectureCommand((model) => {
      const count = model.groups.length + 1;
      const label = count === 1 ? labelBase : `${labelBase} ${count}`;
      return addMermaidArchitectureGroup(
        model,
        {
          hasIcon: Boolean(icon),
          icon,
          hasLabel: true,
          label,
        },
        selectedMembers,
      );
    });
  }

  connectNodes(params: {
    from: string;
    to: string;
    fromPort?: ArchitecturePort;
    toPort?: ArchitecturePort;
    fromArrow?: boolean;
    toArrow?: boolean;
    label?: string;
  }): boolean {
    if (!params.from || !params.to || params.from === params.to) return false;
    return this.commitArchitectureCommand((model) =>
      addMermaidArchitectureEdge(model, params.from, params.to, {
        fromPort: params.fromPort ?? "R",
        toPort: params.toPort ?? "L",
        fromArrow: params.fromArrow ?? false,
        toArrow: params.toArrow ?? true,
        label: params.label ?? "",
      }),
    );
  }

  alignSelected(direction: "row" | "column"): boolean {
    if (this.snapshot.selectedNodeIds.length < 2) return false;
    return this.commitArchitectureCommand((model) =>
      setMermaidArchitectureAlignment(
        model,
        this.snapshot.selectedNodeIds,
        direction,
      ),
    );
  }

  applyAutoLayout(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const parsed = parseMermaidSourceToGfxVisualModel(source);
    if (!parsed.model || parsed.model.nodes.length === 0) {
      return false;
    }
    const applied = this.applyModel(owner, parsed.model);
    if (applied) this.fitDiagram();
    return applied;
  }

  updateSelectedService(patch: {
    label?: string;
    icon?: string;
    groupId?: string;
  }): boolean {
    const selected = this.snapshot.selectedService;
    if (!selected) return false;
    return this.commitArchitectureCommand((model) =>
      updateMermaidArchitectureService(model, selected.id, {
        ...(patch.label !== undefined
          ? { hasLabel: Boolean(patch.label.trim()), label: patch.label.trim() }
          : {}),
        ...(patch.icon !== undefined
          ? {
              hasIcon: Boolean(patch.icon),
              icon: patch.icon,
              iconKind: patch.icon ? "icon" : "none",
            }
          : {}),
        ...(patch.groupId !== undefined ? { groupId: patch.groupId } : {}),
      }),
    );
  }

  updateSelectedJunctionGroup(groupId: string): boolean {
    const selected = this.snapshot.selectedJunction;
    if (!selected) return false;
    return this.commitArchitectureCommand((model) =>
      updateMermaidArchitectureJunction(model, selected.id, { groupId }),
    );
  }

  convertSelectedNode(kind: "service" | "junction"): boolean {
    const id =
      this.snapshot.selectedService?.id ?? this.snapshot.selectedJunction?.id;
    if (!id) return false;
    return this.commitArchitectureCommand((model) =>
      convertMermaidArchitectureNode(model, id, kind),
    );
  }

  updateSelectedGroup(patch: {
    label?: string;
    icon?: string;
    parentId?: string;
  }): boolean {
    const selected = this.snapshot.selectedGroup;
    if (!selected) return false;
    return this.commitArchitectureCommand((model) =>
      updateMermaidArchitectureGroup(model, selected.id, {
        ...(patch.label !== undefined
          ? { hasLabel: Boolean(patch.label.trim()), label: patch.label.trim() }
          : {}),
        ...(patch.icon !== undefined
          ? { hasIcon: Boolean(patch.icon), icon: patch.icon }
          : {}),
        ...(patch.parentId !== undefined ? { parentId: patch.parentId } : {}),
      }),
    );
  }

  updateSelectedEdge(patch: {
    label?: string;
    fromPort?: ArchitecturePort;
    toPort?: ArchitecturePort;
    fromArrow?: boolean;
    toArrow?: boolean;
  }): boolean {
    const selected = this.snapshot.selectedEdge;
    if (!selected) return false;
    return this.commitArchitectureCommand((model) =>
      updateMermaidArchitectureEdge(model, selected.id, patch),
    );
  }

  override deleteSelection(): boolean {
    const state = this.snapshot;
    if (state.selectedEdge) {
      return this.commitArchitectureCommand((model) =>
        deleteMermaidArchitectureEdge(model, state.selectedEdge!.id),
      );
    }
    if (state.selectedGroup) {
      return this.commitArchitectureCommand((model) =>
        deleteMermaidArchitectureGroup(model, state.selectedGroup!.id),
      );
    }
    if (state.selectedService) {
      return this.commitArchitectureCommand((model) =>
        deleteMermaidArchitectureService(model, state.selectedService!.id),
      );
    }
    if (state.selectedJunction) {
      return this.commitArchitectureCommand((model) =>
        deleteMermaidArchitectureJunction(model, state.selectedJunction!.id),
      );
    }
    return super.deleteSelection();
  }
}
