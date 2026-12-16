// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  c4ModelToGfxVisualModel,
  getMermaidBlockSource,
  prepareC4BatchDelete,
  prepareC4ElementFields,
  prepareC4Grouping,
  prepareC4RelationshipNotation,
  readC4BoundaryFields,
  readC4ElementFields,
  readC4ProjectionModel,
  runC4Command,
  type MermaidC4BoundaryKind,
  type MermaidC4ElementKind,
  type MermaidC4Header,
  type MermaidC4Model,
  type MermaidC4RelationshipKind,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type C4SelectedElement = {
  readonly selectionId: string;
  readonly alias: string;
  readonly kind: MermaidC4ElementKind;
  readonly label: string;
  readonly technology: string;
  readonly description: string;
};

export type C4SelectedBoundary = {
  readonly selectionId: string;
  readonly alias: string;
  readonly kind: MermaidC4BoundaryKind;
  readonly label: string;
  readonly type: string;
};

export type C4SelectedRelationship = {
  readonly selectionId: string;
  readonly recordKey: string;
  readonly from: string;
  readonly to: string;
  readonly kind: MermaidC4RelationshipKind;
  readonly label: string;
  readonly technology: string;
};

export type C4StudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly header: MermaidC4Header;
  readonly elements: ReadonlyArray<{
    readonly selectionId: string;
    readonly alias: string;
    readonly kind: MermaidC4ElementKind;
    readonly label: string;
  }>;
  readonly boundaries: ReadonlyArray<{
    readonly selectionId: string;
    readonly alias: string;
    readonly kind: MermaidC4BoundaryKind;
    readonly label: string;
    readonly declarationKey: string;
  }>;
  readonly selectionKind:
    "none" | "element" | "multi-element" | "boundary" | "relationship";
  readonly selectedElementIds: readonly string[];
  readonly selectedElement: C4SelectedElement | null;
  readonly selectedBoundary: C4SelectedBoundary | null;
  readonly selectedRelationship: C4SelectedRelationship | null;
};

const EMPTY_SNAPSHOT: C4StudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "C4Context\n",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  header: "C4Context",
  elements: [],
  boundaries: [],
  selectionKind: "none",
  selectedElementIds: [],
  selectedElement: null,
  selectedBoundary: null,
  selectedRelationship: null,
};

const C4_DEFAULT_LABEL_BY_KIND: Record<string, string> = {
  Person: "User",
  Person_Ext: "External User",
  System: "Software System",
  System_Ext: "External System",
  SystemDb: "System Database",
  SystemDb_Ext: "External Database",
  SystemQueue: "System Queue",
  SystemQueue_Ext: "External Queue",
  Container: "Container",
  Container_Ext: "External Container",
  ContainerDb: "Container DB",
  ContainerDb_Ext: "External DB",
  ContainerQueue: "Container Queue",
  ContainerQueue_Ext: "External Queue",
  Component: "Component",
  Component_Ext: "External Component",
  ComponentDb: "Component DB",
  ComponentDb_Ext: "External DB",
  ComponentQueue: "Component Queue",
  ComponentQueue_Ext: "External Queue",
  Boundary: "Boundary",
  Enterprise_Boundary: "Enterprise",
  System_Boundary: "System Boundary",
  Container_Boundary: "Container Boundary",
  Node: "Deployment Node",
  Node_L: "Left Node",
  Node_R: "Right Node",
  Deployment_Node: "Deployment Node",
  Deployment_Node_L: "Left Deployment Node",
  Deployment_Node_R: "Right Deployment Node",
};

/**
 * External-store controller bridging the docked C4 Architecture Studio Ribbon
 * directly to `@virgultum/block-mermaid` C4 commands and native Edgeless GFX
 * projection.
 */
export class C4StudioController extends DiagramStudioBaseController<C4StudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected override matchesDiagramType(
    diagramType: string | undefined,
  ): boolean {
    if (!diagramType) return false;
    const lower = diagramType.toLowerCase();
    return (
      lower === "c4" ||
      lower === "c4context" ||
      lower === "c4container" ||
      lower === "c4component" ||
      lower === "c4dynamic" ||
      lower === "c4deployment"
    );
  }

  protected override defaultStarterSource(): string {
    return "C4Context\n";
  }

  protected override defaultOwnerTitle(): string {
    return "C4";
  }

  protected override computeSnapshot(): C4StudioSnapshot {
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
    const model = readC4ProjectionModel(source, visual ?? undefined);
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
    const elements = model.elements
      .filter((e) => Boolean(e.resolution?.selectionId))
      .map((e) => ({
        selectionId: e.resolution!.selectionId,
        alias: e.alias,
        kind: e.kind as MermaidC4ElementKind,
        label: e.label || e.alias,
      }));
    const boundaries = model.boundaries
      .filter((b) => Boolean(b.resolution?.selectionId))
      .map((b) => ({
        selectionId: b.resolution!.selectionId,
        alias: b.alias,
        kind: b.kind as MermaidC4BoundaryKind,
        label: b.label || b.alias,
        declarationKey: b.resolution!.declarationKey,
      }));

    let selectionKind: C4StudioSnapshot["selectionKind"] = "none";
    let selectedElement: C4SelectedElement | null = null;
    let selectedBoundary: C4SelectedBoundary | null = null;
    let selectedRelationship: C4SelectedRelationship | null = null;

    if (edgeIds.length === 1) {
      const rel = model.relationships.find(
        (r) => r.resolution?.selectionId === edgeIds[0] || r.id === edgeIds[0],
      );
      if (rel?.resolution) {
        selectionKind = "relationship";
        selectedRelationship = {
          selectionId: rel.resolution.selectionId,
          recordKey: rel.resolution.declarationKey,
          from: rel.from,
          to: rel.to,
          kind: rel.kind as MermaidC4RelationshipKind,
          label: rel.label,
          technology: rel.technology,
        };
      }
    } else if (subgraphIds.length === 1 && nodeIds.length === 0) {
      const b = model.boundaries.find(
        (item) =>
          item.resolution?.selectionId === subgraphIds[0] ||
          item.id === subgraphIds[0],
      );
      if (b?.resolution) {
        const fields = readC4BoundaryFields(model, b.resolution.selectionId);
        selectionKind = "boundary";
        selectedBoundary = {
          selectionId: b.resolution.selectionId,
          alias: b.alias,
          kind: b.kind as MermaidC4BoundaryKind,
          label: fields.label ?? (b.label || b.alias),
          type: fields.type ?? "",
        };
      }
    } else if (nodeIds.length === 1) {
      const el = model.elements.find(
        (item) =>
          item.resolution?.selectionId === nodeIds[0] || item.id === nodeIds[0],
      );
      if (el?.resolution) {
        selectionKind = "element";
        selectedElement = {
          selectionId: el.resolution.selectionId,
          alias: el.alias,
          kind: el.kind as MermaidC4ElementKind,
          label: el.label || el.alias,
          technology: el.technology,
          description: el.description,
        };
      }
    } else if (nodeIds.length > 1) {
      selectionKind = "multi-element";
    }

    const selectedElementIds = nodeIds
      .map(
        (id) =>
          model.elements.find(
            (e) => e.resolution?.selectionId === id || e.id === id,
          )?.resolution?.selectionId,
      )
      .filter((id): id is string => Boolean(id));

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: elements.length,
      edgeCount: model.relationships.length,
      subgraphCount: boundaries.length,
      canUndo,
      canRedo,
      activeTool,
      header: (model.headerLine as MermaidC4Header) || "C4Context",
      elements,
      boundaries,
      selectionKind,
      selectedElementIds,
      selectedElement,
      selectedBoundary,
      selectedRelationship,
    };
  }

  private commitC4Command(
    run: (model: MermaidC4Model) => {
      readonly status: string;
      readonly source: string;
      readonly model?: MermaidC4Model;
      readonly selection?: string;
    },
    options?: {
      readonly selectKind?: "node" | "edge" | "subgraph";
      readonly fitWhenPopulated?: boolean;
    },
  ): boolean {
    if (!this.host || this.host.store.readonly) return false;
    const owner = this.ensureOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readC4ProjectionModel(source, visual ?? undefined);
    if (!model) return false;
    const wasBlank =
      model.elements.length === 0 && model.boundaries.length === 0;
    const res = run(model);
    if (res.status !== "changed") return false;
    const applied = this.applySourceMutation(owner, res.source, {
      invalidSyntaxError: "Invalid Mermaid C4 syntax",
      fitWhenPopulated: options?.fitWhenPopulated ?? wasBlank,
    });
    if (!applied.ok) return false;
    if (res.selection) {
      const freshSource = getMermaidBlockSource(owner.props);
      const freshVisual = this.readVisualModel(owner);
      const freshModel = readC4ProjectionModel(
        freshSource,
        freshVisual ?? undefined,
      );
      if (options?.selectKind === "edge") {
        const createdRel = res.model?.relationships.find(
          (r) =>
            r.resolution?.selectionId === res.selection ||
            r.id === res.selection,
        );
        const targetId =
          freshModel?.relationships.find(
            (r) =>
              r.resolution?.selectionId === res.selection ||
              (createdRel &&
                r.from === createdRel.from &&
                r.to === createdRel.to &&
                r.label === createdRel.label),
          )?.resolution?.selectionId ?? res.selection;
        this.selectGfxEdge(owner, targetId);
      } else if (options?.selectKind === "subgraph") {
        const createdBoundary = res.model?.boundaries.find(
          (b) =>
            b.resolution?.selectionId === res.selection ||
            b.id === res.selection,
        );
        const targetId =
          freshModel?.boundaries.find(
            (b) =>
              b.resolution?.selectionId === res.selection ||
              (createdBoundary && b.alias === createdBoundary.alias),
          )?.resolution?.selectionId ?? res.selection;
        this.selectGfxSubgraph(owner, targetId);
      } else if (options?.selectKind === "node") {
        const createdElement = res.model?.elements.find(
          (e) =>
            e.resolution?.selectionId === res.selection ||
            e.id === res.selection,
        );
        const targetId =
          freshModel?.elements.find(
            (e) =>
              e.resolution?.selectionId === res.selection ||
              (createdElement && e.alias === createdElement.alias),
          )?.resolution?.selectionId ?? res.selection;
        this.selectGfxNode(owner, targetId);
      }
      this.refresh();
    }
    return true;
  }

  setHeader(header: MermaidC4Header): boolean {
    return this.commitC4Command((model) =>
      runC4Command(model, "changeC4Header", [header]),
    );
  }

  addElement(kind: MermaidC4ElementKind): boolean {
    const parentBoundary = this.snapshot.selectedBoundary
      ? (this.snapshot.boundaries.find(
          (b) => b.selectionId === this.snapshot.selectedBoundary?.selectionId,
        )?.declarationKey ?? null)
      : null;
    const labelBase = C4_DEFAULT_LABEL_BY_KIND[kind] ?? kind;
    return this.commitC4Command(
      (model) => {
        const count = model.elements.length + 1;
        const label = count === 1 ? labelBase : `${labelBase} ${count}`;
        return runC4Command(model, "createC4Element", [
          { kind, label, target: { parentKey: parentBoundary } },
        ]);
      },
      { selectKind: "node" },
    );
  }

  addBoundary(kind: MermaidC4BoundaryKind): boolean {
    const selectedIds = this.snapshot.selectedElementIds;
    const labelBase = C4_DEFAULT_LABEL_BY_KIND[kind] ?? kind;
    if (selectedIds.length >= 2) {
      return this.commitC4Command(
        (model) => {
          const count = model.boundaries.length + 1;
          const label = count === 1 ? labelBase : `${labelBase} ${count}`;
          const prepared = prepareC4Grouping(model, selectedIds, {
            kind,
            label,
          });
          if (!prepared.draft) {
            return {
              status: "rejected",
              source: model.sourceDocument.source,
            };
          }
          return runC4Command(model, "groupC4Elements", [prepared.draft, true]);
        },
        { selectKind: "subgraph" },
      );
    }
    const parentKey = this.snapshot.selectedBoundary
      ? (this.snapshot.boundaries.find(
          (b) => b.selectionId === this.snapshot.selectedBoundary?.selectionId,
        )?.declarationKey ?? null)
      : null;
    return this.commitC4Command(
      (model) => {
        const count = model.boundaries.length + 1;
        const label = count === 1 ? labelBase : `${labelBase} ${count}`;
        return runC4Command(model, "createC4Boundary", [
          { kind, label, target: { parentKey } },
        ]);
      },
      { selectKind: "subgraph" },
    );
  }

  addRelationship(params: {
    fromAlias: string;
    toAlias: string;
    kind?: MermaidC4RelationshipKind;
    label?: string;
  }): boolean {
    if (!params.fromAlias || !params.toAlias) return false;
    return this.commitC4Command(
      (model) =>
        runC4Command(model, "createC4Relationship", [
          {
            from: params.fromAlias,
            to: params.toAlias,
            kind: params.kind ?? "Rel",
            label: params.label?.trim() || "Uses",
            target: { parentKey: null },
          },
        ]),
      { selectKind: "edge" },
    );
  }

  editSelectedElement(patch: {
    kind?: MermaidC4ElementKind;
    label?: string;
    technology?: string;
    description?: string;
  }): boolean {
    const selected = this.snapshot.selectedElement;
    if (!selected) return false;
    return this.commitC4Command((model) => {
      const el = model.elements.find(
        (e) => e.resolution?.selectionId === selected.selectionId,
      );
      if (!el) {
        return { status: "rejected", source: model.sourceDocument.source };
      }
      const current = readC4ElementFields(el);
      const nextValues = {
        ...current,
        ...(patch.kind !== undefined ? { kind: patch.kind } : {}),
        ...(patch.label !== undefined ? { label: patch.label } : {}),
        ...(patch.technology !== undefined
          ? { technology: patch.technology }
          : {}),
        ...(patch.description !== undefined
          ? { description: patch.description }
          : {}),
      };
      const prepared = prepareC4ElementFields(
        model,
        selected.selectionId,
        nextValues,
      );
      if (!prepared.draft) {
        return { status: "rejected", source: model.sourceDocument.source };
      }
      return runC4Command(model, "editC4ElementFields", [prepared.draft, true]);
    });
  }

  editSelectedBoundary(patch: { label?: string; type?: string }): boolean {
    const selected = this.snapshot.selectedBoundary;
    if (!selected) return false;
    return this.commitC4Command((model) =>
      runC4Command(model, "editC4BoundaryFields", [
        selected.selectionId,
        patch,
      ]),
    );
  }

  editSelectedRelationship(patch: {
    label?: string;
    technology?: string;
    kind?: MermaidC4RelationshipKind;
  }): boolean {
    const selected = this.snapshot.selectedRelationship;
    if (!selected) return false;
    if (patch.kind && patch.kind !== selected.kind) {
      return this.commitC4Command((model) => {
        const prepared = prepareC4RelationshipNotation(
          model,
          selected.recordKey,
          patch.kind!,
        );
        if (!prepared.draft) {
          return { status: "rejected", source: model.sourceDocument.source };
        }
        return runC4Command(model, "changeC4RelationshipNotation", [
          prepared.draft,
          true,
        ]);
      });
    }
    return this.commitC4Command((model) =>
      runC4Command(model, "editC4RelationshipFields", [
        selected.selectionId,
        {
          ...(patch.label !== undefined ? { label: patch.label } : {}),
          ...(patch.technology !== undefined
            ? { technology: patch.technology }
            : {}),
        },
      ]),
    );
  }

  applyAutoLayout(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readC4ProjectionModel(source, visual ?? undefined);
    if (
      !model ||
      (model.elements.length === 0 && model.boundaries.length === 0)
    ) {
      return false;
    }
    const nextVisual = c4ModelToGfxVisualModel(model);
    const applied = this.applyModel(owner, nextVisual);
    if (applied) this.fitDiagram();
    return applied;
  }

  override deleteSelection(): boolean {
    const state = this.snapshot;
    const targets: Array<{ selectionId: string }> = [];
    if (state.selectedRelationship) {
      targets.push({ selectionId: state.selectedRelationship.selectionId });
    } else if (state.selectedBoundary) {
      targets.push({ selectionId: state.selectedBoundary.selectionId });
    } else {
      for (const selectionId of state.selectedElementIds) {
        targets.push({ selectionId });
      }
    }
    if (!targets.length) return super.deleteSelection();
    return this.commitC4Command((model) => {
      const prepared = prepareC4BatchDelete(model, targets);
      if (!prepared.draft) {
        return { status: "rejected", source: model.sourceDocument.source };
      }
      return runC4Command(model, "deleteC4Selection", [prepared.draft, true]);
    });
  }
}
