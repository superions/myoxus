// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  addRequirementObject,
  addRequirementRelation,
  deleteRequirementSelection,
  editRequirementDirection,
  editRequirementFields,
  editRequirementRelation,
  getMermaidBlockSource,
  nextRequirementAlias,
  readRequirementProjectionModel,
  reconcileRequirementProjection,
  renameRequirementAlias,
  REQUIREMENT_RELATIONS,
  requirementModelToGfxVisualModel,
  type MermaidRequirementModel,
  type RequirementObjectKind,
  type RequirementPropertyName,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type RequirementDirection = "TB" | "BT" | "LR" | "RL";
export type RequirementRelationKind = (typeof REQUIREMENT_RELATIONS)[number];

export type RequirementObjectSummary =
  | {
      readonly kind: "requirement";
      readonly id: string;
      readonly sourceKey: string;
      readonly name: string;
      readonly requirementType: string;
      readonly requirementId: string;
      readonly text: string;
      readonly risk: string;
      readonly verifyMethod: string;
    }
  | {
      readonly kind: "element";
      readonly id: string;
      readonly sourceKey: string;
      readonly name: string;
      readonly elementType: string;
      readonly docRef: string;
    };

export type RequirementRelationSummary = {
  readonly id: string;
  readonly sourceKey: string;
  readonly from: string;
  readonly to: string;
  readonly fromKey: string;
  readonly toKey: string;
  readonly kind: string;
};

export type RequirementStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly direction: RequirementDirection;
  readonly objects: readonly RequirementObjectSummary[];
  readonly relations: readonly RequirementRelationSummary[];
  readonly selectedRequirement: Extract<
    RequirementObjectSummary,
    { kind: "requirement" }
  > | null;
  readonly selectedElement: Extract<
    RequirementObjectSummary,
    { kind: "element" }
  > | null;
  readonly selectedRelation: RequirementRelationSummary | null;
  readonly selectedCount: number;
};

const EMPTY_SNAPSHOT: RequirementStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  direction: "TB",
  objects: [],
  relations: [],
  selectedRequirement: null,
  selectedElement: null,
  selectedRelation: null,
  selectedCount: 0,
};

export class RequirementStudioController extends DiagramStudioBaseController<RequirementStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected matchesDiagramType(diagramType: string | undefined): boolean {
    return diagramType === "requirementDiagram";
  }

  protected defaultStarterSource(): string {
    return "requirementDiagram\n";
  }

  protected defaultOwnerTitle(): string {
    return "Requirement";
  }

  private readDomainModel(
    owner = this.findOwner(),
  ): MermaidRequirementModel | null {
    if (!owner) return null;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner) ?? undefined;
    return readRequirementProjectionModel(source, visual);
  }

  protected computeSnapshot(): RequirementStudioSnapshot {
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
    const domain = readRequirementProjectionModel(source, visual ?? undefined);
    const { nodeIds, edgeIds } = this.getSelectionIdentities();

    const objects: RequirementObjectSummary[] = domain
      ? [
          ...domain.requirements.map((req) => ({
            kind: "requirement" as const,
            id: req.id,
            sourceKey: req.sourceKey ?? req.id,
            name: req.name,
            requirementType: req.requirementType || "requirement",
            requirementId: req.requirementId,
            text: req.text,
            risk: req.risk,
            verifyMethod: req.verifyMethod,
          })),
          ...domain.elements.map((el) => ({
            kind: "element" as const,
            id: el.id,
            sourceKey: el.sourceKey ?? el.id,
            name: el.name,
            elementType: el.elementType,
            docRef: el.docRef,
          })),
        ]
      : [];

    const keyByName = new Map(objects.map((o) => [o.name, o.sourceKey]));
    const relations: RequirementRelationSummary[] = (
      domain?.relations ?? []
    ).map((rel) => ({
      id: rel.id,
      sourceKey: rel.sourceKey ?? rel.id,
      from: rel.from,
      to: rel.to,
      fromKey: keyByName.get(rel.from) ?? "",
      toKey: keyByName.get(rel.to) ?? "",
      kind: rel.kind,
    }));

    const selectedObj =
      nodeIds.length === 1 && edgeIds.length === 0
        ? (objects.find((item) => item.id === nodeIds[0]) ?? null)
        : null;
    const selectedRequirement =
      selectedObj?.kind === "requirement" ? selectedObj : null;
    const selectedElement =
      selectedObj?.kind === "element" ? selectedObj : null;
    const selectedRelation =
      edgeIds.length === 1 && nodeIds.length === 0
        ? (relations.find((item) => item.id === edgeIds[0]) ?? null)
        : null;

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: objects.length,
      edgeCount: relations.length,
      subgraphCount: 0,
      canUndo: this.host.store.canUndo,
      canRedo: this.host.store.canRedo,
      activeTool,
      direction: domain?.direction ?? "TB",
      objects,
      relations,
      selectedRequirement,
      selectedElement,
      selectedRelation,
      selectedCount: nodeIds.length + edgeIds.length,
    };
  }

  private commitResult(
    owner: NonNullable<ReturnType<RequirementStudioController["findOwner"]>>,
    result: {
      readonly status: string;
      readonly changed: boolean;
      readonly source: string;
      readonly model: MermaidRequirementModel;
      readonly selection?: string;
    },
    selectKind?: "node" | "edge",
    preferredTargetKey?: string,
    relayout = false,
  ): boolean {
    if (result.status === "rejected" || !result.changed) return false;
    const currentVisual = this.readVisualModel(owner);
    const wasBlank = !currentVisual || currentVisual.nodes.length === 0;
    const nextVisual = requirementModelToGfxVisualModel(result.model);
    const reconciled =
      !relayout && currentVisual
        ? reconcileRequirementProjection(nextVisual, currentVisual)
        : nextVisual;
    const applied = this.applySourceMutation(owner, result.source, {
      visualModel: reconciled,
      fitWhenPopulated: wasBlank,
    });
    if (!applied.ok) return false;

    if (selectKind === "node") {
      const freshVisual = this.readVisualModel(owner) ?? undefined;
      const freshModel = readRequirementProjectionModel(
        result.source,
        freshVisual,
      );
      const targetId =
        (preferredTargetKey
          ? [
              ...(freshModel?.requirements ?? []),
              ...(freshModel?.elements ?? []),
            ].find((o) => o.name === preferredTargetKey)?.id
          : undefined) ?? result.selection;
      if (targetId) {
        this.selectGfxNode(owner, targetId);
        this.refresh();
      }
    } else if (selectKind === "edge") {
      const freshVisual = this.readVisualModel(owner) ?? undefined;
      const freshModel = readRequirementProjectionModel(
        result.source,
        freshVisual,
      );
      const targetId =
        (preferredTargetKey
          ? freshModel?.relations.find(
              (r) =>
                r.sourceKey === preferredTargetKey ||
                r.id === preferredTargetKey,
            )?.id
          : undefined) ??
        (result.selection
          ? freshModel?.relations.find(
              (r) =>
                r.sourceKey === result.selection || r.id === result.selection,
            )?.id
          : undefined) ??
        freshModel?.relations.at(-1)?.id ??
        result.selection ??
        undefined;
      if (targetId) {
        this.selectGfxEdge(owner, targetId);
        this.refresh();
      }
    }
    return true;
  }

  addObject(kind: RequirementObjectKind): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const alias = nextRequirementAlias(model, kind);
    const result = addRequirementObject(model, kind, alias);
    return this.commitResult(owner, result, "node", alias);
  }

  addRelation(
    sourceKey: string,
    targetKey: string,
    kind: RequirementRelationKind,
  ): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const result = addRequirementRelation(model, {
      sourceKey,
      targetKey,
      kind,
      sourceForm: "right",
    });
    return this.commitResult(owner, result, "edge", undefined, true);
  }

  setDirection(direction: RequirementDirection): boolean {
    const owner = this.ensureOwner();
    if (!owner) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const result = editRequirementDirection(model, direction);
    return this.commitResult(owner, result, undefined, undefined, true);
  }

  applyAutoLayout(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readDomainModel(owner);
    if (
      !model ||
      (model.requirements.length === 0 && model.elements.length === 0)
    ) {
      return false;
    }
    const applied = this.applyModel(
      owner,
      requirementModelToGfxVisualModel(model),
    );
    if (applied) this.fitDiagram();
    return applied;
  }

  renameSelectedObject(nextName: string): boolean {
    const owner = this.findOwner();
    const target =
      this.snapshot.selectedRequirement ?? this.snapshot.selectedElement;
    if (!owner || !target) return false;
    const trimmed = nextName.trim();
    if (!trimmed || trimmed === target.name) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const result = renameRequirementAlias(model, target.sourceKey, trimmed);
    return this.commitResult(owner, result, "node", trimmed);
  }

  updateSelectedRequirement(fields: {
    readonly requirementType?: string;
    readonly requirementId?: string;
    readonly text?: string;
    readonly risk?: string;
    readonly verifyMethod?: string;
  }): boolean {
    const owner = this.findOwner();
    const selected = this.snapshot.selectedRequirement;
    if (!owner || !selected) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;

    const values: Record<string, string> = {};
    const removeProperties: RequirementPropertyName[] = [];

    if (
      fields.requirementType !== undefined &&
      fields.requirementType !== selected.requirementType
    ) {
      values.requirementType = fields.requirementType;
    }
    if (fields.requirementId !== undefined) {
      const trimmed = fields.requirementId.trim();
      if (trimmed) values.requirementId = trimmed;
      else if (selected.requirementId) removeProperties.push("id");
    }
    if (fields.text !== undefined) {
      const trimmed = fields.text.trim();
      if (trimmed) values.text = trimmed;
      else if (selected.text) removeProperties.push("text");
    }
    if (fields.risk !== undefined) {
      const trimmed = fields.risk.trim();
      if (trimmed) values.risk = trimmed;
      else if (selected.risk) removeProperties.push("risk");
    }
    if (fields.verifyMethod !== undefined) {
      const trimmed = fields.verifyMethod.trim();
      if (trimmed) values.verifyMethod = trimmed;
      else if (selected.verifyMethod) removeProperties.push("verifymethod");
    }

    const result = editRequirementFields(model, selected.sourceKey, values, {
      removeProperties: removeProperties.length ? removeProperties : undefined,
    });
    return this.commitResult(owner, result, "node", selected.name);
  }

  updateSelectedElement(fields: {
    readonly elementType?: string;
    readonly docRef?: string;
  }): boolean {
    const owner = this.findOwner();
    const selected = this.snapshot.selectedElement;
    if (!owner || !selected) return false;
    const model = this.readDomainModel(owner);
    if (!model) return false;

    const values: Record<string, string> = {};
    const removeProperties: RequirementPropertyName[] = [];
    if (fields.elementType !== undefined) {
      const trimmed = fields.elementType.trim();
      if (trimmed) values.elementType = trimmed;
      else if (selected.elementType) removeProperties.push("type");
    }
    if (fields.docRef !== undefined) {
      const trimmed = fields.docRef.trim();
      if (trimmed) values.docRef = trimmed;
      else if (selected.docRef) removeProperties.push("docref");
    }

    const result = editRequirementFields(model, selected.sourceKey, values, {
      removeProperties: removeProperties.length ? removeProperties : undefined,
    });
    return this.commitResult(owner, result, "node", selected.name);
  }

  updateSelectedRelationKind(kind: RequirementRelationKind): boolean {
    const owner = this.findOwner();
    const selected = this.snapshot.selectedRelation;
    if (!owner || !selected || !selected.fromKey || !selected.toKey) {
      return false;
    }
    const model = this.readDomainModel(owner);
    if (!model) return false;
    const result = editRequirementRelation(model, selected.sourceKey, {
      sourceKey: selected.fromKey,
      targetKey: selected.toKey,
      kind,
    });
    return this.commitResult(owner, result, "edge", selected.sourceKey);
  }

  override deleteSelection(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const model = this.readDomainModel(owner);
    if (!model) return super.deleteSelection();
    const { nodeIds, edgeIds } = this.getSelectionIdentities();
    const keys: string[] = [];
    for (const id of nodeIds) {
      const item = [...model.requirements, ...model.elements].find(
        (candidate) => candidate.id === id,
      );
      if (item?.sourceKey) keys.push(item.sourceKey);
    }
    for (const id of edgeIds) {
      const rel = model.relations.find((candidate) => candidate.id === id);
      if (rel?.sourceKey) keys.push(rel.sourceKey);
    }
    if (!keys.length) return super.deleteSelection();
    const result = deleteRequirementSelection(model, keys, {
      confirmed: true,
      references: "remove",
    });
    return this.commitResult(owner, result);
  }
}
