// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  erModelToVisual,
  getMermaidBlockSource,
  readErProjectionModel,
  runErCommand,
  type ErCardinality,
  type ErDirection,
  type ErKey,
  type MermaidErModel,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type ErAttributeSnapshot = {
  readonly id: string;
  readonly name: string;
  readonly type: string;
  readonly keys: readonly ErKey[];
  readonly optional: boolean;
  readonly comment: string;
};

export type ErSelectedEntity = {
  readonly sourceKey: string;
  readonly id: string;
  readonly label: string;
  readonly subgraphId: string | null;
  readonly attributes: readonly ErAttributeSnapshot[];
};

export type ErSelectedRelationship = {
  readonly id: string;
  readonly from: string;
  readonly to: string;
  readonly cardinalityA: ErCardinality;
  readonly cardinalityB: ErCardinality;
  readonly identification: "--" | "..";
  readonly label: string;
};

export type ErSelectedSubgraph = {
  readonly sourceKey: string;
  readonly id: string;
  readonly label: string;
};

export type ErStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly direction: ErDirection;
  readonly entities: ReadonlyArray<{
    readonly sourceKey: string;
    readonly id: string;
    readonly label: string;
  }>;
  readonly subgraphs: ReadonlyArray<{
    readonly sourceKey: string;
    readonly id: string;
    readonly label: string;
  }>;
  readonly selectionKind:
    "none" | "entity" | "multi-entity" | "relationship" | "subgraph";
  readonly selectedEntityKeys: readonly string[];
  readonly selectedEntity: ErSelectedEntity | null;
  readonly selectedRelationship: ErSelectedRelationship | null;
  readonly selectedSubgraph: ErSelectedSubgraph | null;
};

const EMPTY_SNAPSHOT: ErStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "erDiagram\n",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  direction: "TB",
  entities: [],
  subgraphs: [],
  selectionKind: "none",
  selectedEntityKeys: [],
  selectedEntity: null,
  selectedRelationship: null,
  selectedSubgraph: null,
};

function nextEntityId(model: MermaidErModel): string {
  const used = new Set([
    ...model.entities.map((e) => e.id.toUpperCase()),
    ...model.subgraphs.map((g) => g.id.toUpperCase()),
  ]);
  let index = 1;
  while (used.has(`ENTITY_${index}`)) index += 1;
  return `ENTITY_${index}`;
}

function nextSubgraphId(model: MermaidErModel): string {
  const used = new Set([
    ...model.entities.map((e) => e.id.toUpperCase()),
    ...model.subgraphs.map((g) => g.id.toUpperCase()),
  ]);
  let index = 1;
  while (used.has(`GROUP_${index}`)) index += 1;
  return `GROUP_${index}`;
}

/**
 * External-store controller bridging the docked ER Studio Ribbon directly to
 * `@virgultum/block-mermaid` ER commands and native Edgeless GFX projection.
 */
export class ErStudioController extends DiagramStudioBaseController<ErStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected override matchesDiagramType(
    diagramType: string | undefined,
  ): boolean {
    return diagramType === "erDiagram" || diagramType === "er";
  }

  protected override defaultStarterSource(): string {
    return "erDiagram\n";
  }

  protected override defaultOwnerTitle(): string {
    return "Entity Relationship";
  }

  protected override computeSnapshot(): ErStudioSnapshot {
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
    const model = readErProjectionModel(source, visual ?? undefined);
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
    const entities = model.entities.map((e) => ({
      sourceKey: e.sourceKey,
      id: e.id,
      label: e.label || e.id,
    }));
    const subgraphs = model.subgraphs.map((g) => ({
      sourceKey: g.sourceKey,
      id: g.id,
      label: g.label || g.id,
    }));

    const selectedEntityKeys = nodeIds
      .map(
        (id) =>
          model.entities.find((e) => e.sourceKey === id || e.id === id)
            ?.sourceKey,
      )
      .filter((key): key is string => Boolean(key));

    let selectionKind: ErStudioSnapshot["selectionKind"] = "none";
    let selectedEntity: ErSelectedEntity | null = null;
    let selectedRelationship: ErSelectedRelationship | null = null;
    let selectedSubgraph: ErSelectedSubgraph | null = null;

    if (edgeIds.length === 1) {
      const rel = model.relationships.find(
        (r) => r.id === edgeIds[0] || r.sourceKey === edgeIds[0],
      );
      if (rel) {
        selectionKind = "relationship";
        selectedRelationship = {
          id: rel.id,
          from: rel.from,
          to: rel.to,
          cardinalityA: rel.cardinalityA,
          cardinalityB: rel.cardinalityB,
          identification: rel.identification,
          label: rel.label,
        };
      }
    } else if (subgraphIds.length === 1 && selectedEntityKeys.length === 0) {
      const sg = model.subgraphs.find(
        (g) => g.sourceKey === subgraphIds[0] || g.id === subgraphIds[0],
      );
      if (sg) {
        selectionKind = "subgraph";
        selectedSubgraph = {
          sourceKey: sg.sourceKey,
          id: sg.id,
          label: sg.label || sg.id,
        };
      }
    } else if (selectedEntityKeys.length === 1) {
      const entity = model.entities.find(
        (e) => e.sourceKey === selectedEntityKeys[0],
      );
      if (entity) {
        selectionKind = "entity";
        selectedEntity = {
          sourceKey: entity.sourceKey,
          id: entity.id,
          label: entity.label || entity.id,
          subgraphId: entity.subgraphId,
          attributes: entity.attributes.map((a) => ({
            id: a.id,
            name: a.name,
            type: a.type,
            keys: [...a.keys],
            optional: Boolean(a.optional),
            comment: a.comment ?? "",
          })),
        };
      }
    } else if (selectedEntityKeys.length > 1) {
      selectionKind = "multi-entity";
    }

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: model.entities.length,
      edgeCount: model.relationships.length,
      subgraphCount: model.subgraphs.length,
      canUndo,
      canRedo,
      activeTool,
      direction: model.direction,
      entities,
      subgraphs,
      selectionKind,
      selectedEntityKeys,
      selectedEntity,
      selectedRelationship,
      selectedSubgraph,
    };
  }

  private commitErCommand(
    run: (model: MermaidErModel) => {
      readonly status: string;
      readonly source: string;
      readonly model: MermaidErModel;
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
    const model = readErProjectionModel(source, visual ?? undefined);
    if (!model) return false;
    const wasBlank = model.entities.length === 0;
    const res = run(model);
    if (res.status !== "changed") return false;
    const applied = this.applySourceMutation(owner, res.source, {
      invalidSyntaxError: "Invalid Mermaid ER syntax",
      fitWhenPopulated: options?.fitWhenPopulated ?? wasBlank,
      visualModel: erModelToVisual(res.model),
    });
    if (!applied.ok) return false;
    if (res.selection) {
      if (options?.selectKind === "edge") {
        this.selectGfxEdge(owner, res.selection);
      } else if (options?.selectKind === "subgraph") {
        this.selectGfxSubgraph(owner, res.selection);
      } else if (options?.selectKind === "node") {
        this.selectGfxNode(owner, res.selection);
      }
      this.refresh();
    }
    return true;
  }

  addEntity(): boolean {
    const subgraphId = this.snapshot.selectedSubgraph?.id ?? null;
    return this.commitErCommand(
      (model) => {
        const id = nextEntityId(model);
        const added = runErCommand(model, "addErEntity", [{ id, subgraphId }]);
        if (added.status !== "changed") return added;
        const withPk = runErCommand(added.model, "addErAttribute", [
          added.selection ?? id,
          { name: "id", type: "uuid", keys: ["PK"] },
        ]);
        return withPk.status === "changed"
          ? { ...withPk, selection: added.selection }
          : added;
      },
      { selectKind: "node" },
    );
  }

  editSelectedEntity(changes: { id?: string; label?: string }): boolean {
    const selected = this.snapshot.selectedEntity;
    if (!selected) return false;
    return this.commitErCommand((model) =>
      runErCommand(model, "editErEntity", [selected.sourceKey, changes]),
    );
  }

  addAttribute(params: {
    name: string;
    type: string;
    keys?: ErKey[];
    optional?: boolean;
    comment?: string;
  }): boolean {
    const selected = this.snapshot.selectedEntity;
    if (!selected || !params.name.trim() || !params.type.trim()) return false;
    return this.commitErCommand((model) =>
      runErCommand(model, "addErAttribute", [
        selected.sourceKey,
        {
          name: params.name.trim(),
          type: params.type.trim(),
          keys: params.keys ?? [],
          optional: Boolean(params.optional),
          comment: params.comment?.trim() || undefined,
        },
      ]),
    );
  }

  toggleAttributeKey(attributeId: string, key: ErKey): boolean {
    const selected = this.snapshot.selectedEntity;
    const attr = selected?.attributes.find((a) => a.id === attributeId);
    if (!selected || !attr) return false;
    const nextKeys: ErKey[] = attr.keys.includes(key)
      ? attr.keys.filter((k) => k !== key)
      : [...attr.keys, key];
    return this.commitErCommand((model) =>
      runErCommand(model, "editErAttribute", [attributeId, { keys: nextKeys }]),
    );
  }

  deleteAttribute(attributeId: string): boolean {
    return this.commitErCommand((model) =>
      runErCommand(model, "deleteErAttribute", [attributeId]),
    );
  }

  addRelationship(params: {
    from: string;
    to: string;
    cardinalityA: ErCardinality;
    cardinalityB: ErCardinality;
    identification: "--" | "..";
    label?: string;
  }): boolean {
    if (!params.from || !params.to) return false;
    return this.commitErCommand(
      (model) =>
        runErCommand(model, "addErRelationship", [
          {
            from: params.from,
            to: params.to,
            cardinalityA: params.cardinalityA,
            cardinalityB: params.cardinalityB,
            identification: params.identification,
            label: params.label?.trim() || "relates_to",
          },
        ]),
      { selectKind: "edge" },
    );
  }

  editSelectedRelationship(changes: {
    label?: string;
    cardinalityA?: ErCardinality;
    cardinalityB?: ErCardinality;
    identification?: "--" | "..";
  }): boolean {
    const selected = this.snapshot.selectedRelationship;
    if (!selected) return false;
    return this.commitErCommand((model) =>
      runErCommand(model, "editErRelationship", [selected.id, changes]),
    );
  }

  reverseSelectedRelationship(): boolean {
    const selected = this.snapshot.selectedRelationship;
    if (!selected) return false;
    return this.commitErCommand((model) =>
      runErCommand(model, "reverseErRelationship", [selected.id]),
    );
  }

  addSubgraph(): boolean {
    const selectedKeys = this.snapshot.selectedEntityKeys;
    if (selectedKeys.length >= 2) {
      return this.commitErCommand(
        (model) => {
          const id = nextSubgraphId(model);
          return runErCommand(model, "groupErEntities", [
            selectedKeys,
            { id, label: id },
          ]);
        },
        { selectKind: "subgraph" },
      );
    }
    return this.commitErCommand(
      (model) => {
        const id = nextSubgraphId(model);
        return runErCommand(model, "addErSubgraph", [{ id, label: id }]);
      },
      { selectKind: "subgraph" },
    );
  }

  renameSelectedSubgraph(label: string): boolean {
    const selected = this.snapshot.selectedSubgraph;
    if (!selected || !label.trim()) return false;
    return this.commitErCommand((model) =>
      runErCommand(model, "editErSubgraph", [
        selected.sourceKey,
        { label: label.trim() },
      ]),
    );
  }

  assignSelectedEntitySubgraph(subgraphId: string | null): boolean {
    const selected = this.snapshot.selectedEntity;
    if (!selected) return false;
    return this.commitErCommand((model) =>
      runErCommand(model, "reparentErEntity", [selected.sourceKey, subgraphId]),
    );
  }

  setDirection(direction: ErDirection): boolean {
    return this.commitErCommand(
      (model) => runErCommand(model, "editErAppearance", [{ direction }]),
      { fitWhenPopulated: true },
    );
  }

  applyAutoLayout(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readErProjectionModel(source, visual ?? undefined);
    if (!model || model.entities.length === 0) return false;
    const applied = this.applyModel(owner, erModelToVisual(model));
    if (applied) this.fitDiagram();
    return applied;
  }

  override deleteSelection(): boolean {
    const state = this.snapshot;
    if (state.selectedRelationship) {
      return this.commitErCommand((model) =>
        runErCommand(model, "deleteErRelationship", [
          state.selectedRelationship!.id,
        ]),
      );
    }
    if (state.selectedSubgraph) {
      return this.commitErCommand((model) =>
        runErCommand(model, "deleteErSubgraph", [
          state.selectedSubgraph!.sourceKey,
          "ungroup",
        ]),
      );
    }
    if (state.selectedEntityKeys.length > 0) {
      return this.commitErCommand((model) =>
        runErCommand(model, "deleteErSelection", [state.selectedEntityKeys]),
      );
    }
    return super.deleteSelection();
  }
}
