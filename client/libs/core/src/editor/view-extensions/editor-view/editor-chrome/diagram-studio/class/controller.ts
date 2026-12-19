// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  CLASS_RELATION_PRESETS,
  classModelToVisual,
  getMermaidBlockSource,
  readClassProjectionModel,
  runClassCommand,
  type MermaidClassModel,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type ClassDirection = MermaidClassModel["direction"];
export type ClassRelationPresetKey = keyof typeof CLASS_RELATION_PRESETS;
export type ClassMemberVisibility = "" | "+" | "-" | "#" | "~";
export type ClassMemberClassifier = "" | "static" | "abstract";

export type ClassMemberSnapshot = {
  readonly id: string;
  readonly kind: "attribute" | "operation";
  readonly visibility: ClassMemberVisibility;
  readonly name: string;
  readonly type: string;
  readonly parameters: string;
  readonly returnType: string;
  readonly classifier: ClassMemberClassifier;
  readonly raw: string;
};

export type ClassSelectedNode = {
  readonly sourceKey: string;
  readonly id: string;
  readonly sourceId: string;
  readonly label: string;
  readonly genericType: string;
  readonly annotation: string;
  readonly namespaceId: string | null;
  readonly members: readonly ClassMemberSnapshot[];
};

export type ClassSelectedRelation = {
  readonly id: string;
  readonly fromSourceId: string;
  readonly toSourceId: string;
  readonly kind: string;
  readonly label: string;
  readonly fromCardinality: string;
  readonly toCardinality: string;
};

export type ClassSelectedNamespace = {
  readonly sourceKey: string;
  readonly id: string;
  readonly label: string;
};

export type ClassSelectedNote = {
  readonly id: string;
  readonly text: string;
  readonly classId: string | null;
};

export type ClassStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly direction: ClassDirection;
  readonly classes: ReadonlyArray<{
    readonly sourceKey: string;
    readonly sourceId: string;
    readonly label: string;
    readonly annotation: string;
    readonly namespaceId: string | null;
  }>;
  readonly namespaces: ReadonlyArray<{
    readonly sourceKey: string;
    readonly id: string;
    readonly label: string;
  }>;
  readonly selectionKind:
    "none" | "class" | "multi-class" | "relation" | "namespace" | "note";
  readonly selectedClassSourceIds: readonly string[];
  readonly selectedClass: ClassSelectedNode | null;
  readonly selectedRelation: ClassSelectedRelation | null;
  readonly selectedNamespace: ClassSelectedNamespace | null;
  readonly selectedNote: ClassSelectedNote | null;
};

const EMPTY_SNAPSHOT: ClassStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "classDiagram\n",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  direction: "TB",
  classes: [],
  namespaces: [],
  selectionKind: "none",
  selectedClassSourceIds: [],
  selectedClass: null,
  selectedRelation: null,
  selectedNamespace: null,
  selectedNote: null,
};

function nextClassId(model: MermaidClassModel, prefix: string): string {
  const existing = new Set([
    ...model.nodes.map((n) => n.sourceId),
    ...model.namespaces.map((ns) => ns.id),
  ]);
  let index = 1;
  while (existing.has(`${prefix}${index}`)) index += 1;
  return `${prefix}${index}`;
}

/**
 * External-store controller bridging the docked UML Class Studio Ribbon to
 * `@virgultum/block-mermaid` Class commands and native Edgeless GFX projection.
 */
export class ClassStudioController extends DiagramStudioBaseController<ClassStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected override matchesDiagramType(
    diagramType: string | undefined,
  ): boolean {
    return diagramType === "classDiagram" || diagramType === "classDiagram-v2";
  }

  protected override defaultStarterSource(): string {
    return "classDiagram\n";
  }

  protected override defaultOwnerTitle(): string {
    return "Class Diagram";
  }

  protected override computeSnapshot(): ClassStudioSnapshot {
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
    const model = readClassProjectionModel(source, visual ?? undefined);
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
    const classNodes = model.nodes.filter((n) => n.kind === "class");
    const classes = classNodes.map((n) => ({
      sourceKey: n.sourceKey,
      sourceId: n.sourceId,
      label: n.label || n.sourceId,
      annotation: n.annotations[0] ?? "",
      namespaceId: n.namespaceId,
    }));
    const namespaces = model.namespaces.map((ns) => ({
      sourceKey: ns.sourceKey,
      id: ns.id,
      label: ns.label || ns.id,
    }));

    const selectedClassKeys: string[] = [];
    let selectedNoteId: string | null = null;
    for (const nodeId of nodeIds) {
      const matchedClass = classNodes.find(
        (n) => n.sourceKey === nodeId || n.id === nodeId,
      );
      if (matchedClass) {
        if (!selectedClassKeys.includes(matchedClass.sourceKey)) {
          selectedClassKeys.push(matchedClass.sourceKey);
        }
        continue;
      }
      const matchedNote = model.notes.find(
        (n) => n.sourceKey === nodeId || n.id === nodeId,
      );
      if (matchedNote) {
        selectedNoteId = matchedNote.id;
      }
    }

    let selectionKind: ClassStudioSnapshot["selectionKind"] = "none";
    let selectedClass: ClassSelectedNode | null = null;
    let selectedRelation: ClassSelectedRelation | null = null;
    let selectedNamespace: ClassSelectedNamespace | null = null;
    let selectedNote: ClassSelectedNote | null = null;

    if (edgeIds.length === 1) {
      const rel = model.relations.find(
        (r) => r.id === edgeIds[0] || r.sourceKey === edgeIds[0],
      );
      if (rel) {
        selectionKind = "relation";
        selectedRelation = {
          id: rel.id,
          fromSourceId: rel.fromSourceId,
          toSourceId: rel.toSourceId,
          kind: rel.kind,
          label: rel.label,
          fromCardinality: rel.fromCardinality,
          toCardinality: rel.toCardinality,
        };
      }
    } else if (selectedNoteId) {
      const note = model.notes.find(
        (n) => n.id === selectedNoteId || n.sourceKey === selectedNoteId,
      );
      if (note) {
        selectionKind = "note";
        selectedNote = {
          id: note.id,
          text: note.text,
          classId: note.classId,
        };
      }
    } else if (subgraphIds.length === 1 && selectedClassKeys.length === 0) {
      const ns = model.namespaces.find(
        (item) =>
          item.sourceKey === subgraphIds[0] || item.id === subgraphIds[0],
      );
      if (ns) {
        selectionKind = "namespace";
        selectedNamespace = {
          sourceKey: ns.sourceKey,
          id: ns.id,
          label: ns.label || ns.id,
        };
      }
    } else if (selectedClassKeys.length === 1) {
      const cls = classNodes.find((n) => n.sourceKey === selectedClassKeys[0]);
      if (cls) {
        selectionKind = "class";
        selectedClass = {
          sourceKey: cls.sourceKey,
          id: cls.id,
          sourceId: cls.sourceId,
          label: cls.label || cls.sourceId,
          genericType: cls.genericType,
          annotation: cls.annotations[0] ?? "",
          namespaceId: cls.namespaceId,
          members: cls.members.map((m) => ({
            id: m.id,
            kind: m.kind,
            visibility: m.visibility,
            name: m.name,
            type: m.type,
            parameters: m.parameters,
            returnType: m.returnType,
            classifier: m.classifier,
            raw: m.raw,
          })),
        };
      }
    } else if (selectedClassKeys.length > 1) {
      selectionKind = "multi-class";
    }

    const selectedClassSourceIds = selectedClassKeys
      .map((key) => classNodes.find((n) => n.sourceKey === key)?.sourceId)
      .filter((id): id is string => Boolean(id));

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: classNodes.length,
      edgeCount: model.relations.length,
      subgraphCount: model.namespaces.length,
      canUndo,
      canRedo,
      activeTool,
      direction: model.direction,
      classes,
      namespaces,
      selectionKind,
      selectedClassSourceIds,
      selectedClass,
      selectedRelation,
      selectedNamespace,
      selectedNote,
    };
  }

  private commitClassCommand(
    run: (model: MermaidClassModel) => {
      readonly status: string;
      readonly source: string;
      readonly model: MermaidClassModel;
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
    const model = readClassProjectionModel(source, visual ?? undefined);
    if (!model) return false;
    const wasBlank = model.nodes.length === 0 && model.namespaces.length === 0;
    const res = run(model);
    if (res.status !== "changed") return false;
    const nextVisual = classModelToVisual(res.model);
    const applied = this.applySourceMutation(owner, res.source, {
      invalidSyntaxError: "Invalid Mermaid Class syntax",
      fitWhenPopulated: options?.fitWhenPopulated ?? wasBlank,
      visualModel: nextVisual,
    });
    if (!applied.ok) return false;
    if (res.selection) {
      if (options?.selectKind === "edge") {
        this.selectGfxEdge(owner, res.selection);
      } else if (options?.selectKind === "subgraph") {
        const ns = res.model.namespaces.find(
          (item) =>
            item.sourceKey === res.selection || item.id === res.selection,
        );
        this.selectGfxSubgraph(owner, ns?.sourceKey ?? res.selection);
      } else if (options?.selectKind === "node") {
        const cls = res.model.nodes.find(
          (n) => n.sourceKey === res.selection || n.id === res.selection,
        );
        const note = res.model.notes.find(
          (n) => n.sourceKey === res.selection || n.id === res.selection,
        );
        this.selectGfxNode(
          owner,
          cls?.sourceKey ?? note?.sourceKey ?? res.selection,
        );
      }
      this.refresh();
    }
    return true;
  }

  addClassType(annotation = ""): boolean {
    const namespaceId = this.snapshot.selectedNamespace?.id ?? null;
    const prefix =
      annotation === "interface"
        ? "Interface"
        : annotation === "abstract"
          ? "AbstractClass"
          : annotation === "enumeration"
            ? "Enum"
            : annotation === "service"
              ? "Service"
              : "Class";
    return this.commitClassCommand(
      (model) => {
        const id = nextClassId(model, prefix);
        return runClassCommand(model, "addClass", [
          {
            id,
            ...(annotation ? { annotation } : {}),
            namespaceId,
          },
        ]);
      },
      { selectKind: "node" },
    );
  }

  addNamespace(): boolean {
    const selectedNodeIds = this.getSelectionIdentities().nodeIds;
    return this.commitClassCommand(
      (model) => {
        const id = nextClassId(model, "Namespace");
        const selectedClassKeys = selectedNodeIds
          .map(
            (nodeId) =>
              model.nodes.find(
                (n) =>
                  n.kind === "class" &&
                  (n.sourceKey === nodeId || n.id === nodeId),
              )?.sourceKey,
          )
          .filter((key): key is string => Boolean(key));

        if (selectedClassKeys.length >= 2) {
          const grouped = runClassCommand(model, "groupClasses", [
            selectedClassKeys,
            { id },
          ]);
          if (grouped.status === "changed") return grouped;
        }

        const addedNs = runClassCommand(model, "addClassNamespace", [{ id }]);
        if (addedNs.status !== "changed") return addedNs;

        if (selectedClassKeys.length === 1) {
          const moved = runClassCommand(addedNs.model, "setClassNamespace", [
            selectedClassKeys[0]!,
            id,
          ]);
          if (moved.status === "changed") {
            return { ...moved, selection: addedNs.selection };
          }
        }

        // Mermaid's classDiagram parser rejects empty `namespace Name { }` blocks;
        // seed a starter class inside the new namespace when no classes were wrapped.
        const starterId = nextClassId(addedNs.model, "Class");
        const withStarter = runClassCommand(addedNs.model, "addClass", [
          { id: starterId, namespaceId: id },
        ]);
        return withStarter.status === "changed"
          ? { ...withStarter, selection: addedNs.selection }
          : addedNs;
      },
      { selectKind: "subgraph" },
    );
  }

  addNote(): boolean {
    const classId = this.snapshot.selectedClass?.sourceId ?? null;
    const namespaceId = this.snapshot.selectedNamespace?.id ?? null;
    return this.commitClassCommand(
      (model) =>
        runClassCommand(model, "addClassNote", [
          { text: "Note", classId, namespaceId },
        ]),
      { selectKind: "node" },
    );
  }

  addMember(params: {
    kind: "attribute" | "operation";
    visibility: ClassMemberVisibility;
    name: string;
    type?: string;
    parameters?: string;
    returnType?: string;
    classifier?: ClassMemberClassifier;
  }): boolean {
    const selected = this.snapshot.selectedClass;
    if (!selected || !params.name.trim()) return false;
    return this.commitClassCommand((model) =>
      runClassCommand(model, "addClassMember", [
        selected.sourceKey,
        {
          kind: params.kind,
          visibility: params.visibility,
          name: params.name.trim(),
          type: params.type?.trim() ?? "",
          parameters: params.parameters?.trim() ?? "",
          returnType: params.returnType?.trim() ?? "",
          classifier: params.classifier ?? "",
        },
      ]),
    );
  }

  deleteMember(memberId: string): boolean {
    return this.commitClassCommand((model) =>
      runClassCommand(model, "deleteClassMember", [memberId]),
    );
  }

  connectClasses(params: {
    fromSourceId: string;
    toSourceId: string;
    preset?: ClassRelationPresetKey;
    label?: string;
    fromCardinality?: string;
    toCardinality?: string;
  }): boolean {
    if (!params.fromSourceId || !params.toSourceId) return false;
    const kind = CLASS_RELATION_PRESETS[params.preset ?? "directed"];
    return this.commitClassCommand(
      (model) =>
        runClassCommand(model, "connectClasses", [
          {
            fromSourceId: params.fromSourceId,
            toSourceId: params.toSourceId,
            kind,
            label: params.label?.trim() || undefined,
            fromCardinality: params.fromCardinality?.trim() || undefined,
            toCardinality: params.toCardinality?.trim() || undefined,
          },
        ]),
      { selectKind: "edge" },
    );
  }

  setDirection(direction: ClassDirection): boolean {
    return this.commitClassCommand((model) =>
      runClassCommand(model, "editClassAppearance", [{ direction }]),
    );
  }

  applyAutoLayout(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readClassProjectionModel(source, visual ?? undefined);
    if (!model || model.nodes.length === 0) return false;
    const applied = this.applyModel(owner, classModelToVisual(model));
    if (applied) this.fitDiagram();
    return applied;
  }

  editSelectedClass(changes: {
    label?: string;
    genericType?: string;
    annotation?: string;
  }): boolean {
    const selected = this.snapshot.selectedClass;
    if (!selected) return false;
    const patch: {
      label?: string;
      genericType?: string;
      annotation?: string;
    } = {
      ...(changes.label !== undefined ? { label: changes.label.trim() } : {}),
      ...(changes.genericType !== undefined
        ? { genericType: changes.genericType.trim() }
        : {}),
      ...(changes.annotation !== undefined
        ? { annotation: changes.annotation.trim() }
        : {}),
    };
    if (!Object.keys(patch).length) return false;
    return this.commitClassCommand((model) =>
      runClassCommand(model, "editClass", [selected.sourceKey, patch]),
    );
  }

  assignSelectedClassNamespace(namespaceId: string | null): boolean {
    const selected = this.snapshot.selectedClass;
    if (!selected) return false;
    return this.commitClassCommand((model) =>
      runClassCommand(model, "setClassNamespace", [
        selected.sourceKey,
        namespaceId,
      ]),
    );
  }

  editSelectedRelation(changes: {
    label?: string;
    fromCardinality?: string;
    toCardinality?: string;
    preset?: ClassRelationPresetKey;
    reverse?: boolean;
  }): boolean {
    const selected = this.snapshot.selectedRelation;
    if (!selected) return false;
    return this.commitClassCommand((model) =>
      runClassCommand(model, "editClassRelation", [selected.id, changes]),
    );
  }

  editSelectedNamespace(label: string): boolean {
    const selected = this.snapshot.selectedNamespace;
    if (!selected || !label.trim()) return false;
    return this.commitClassCommand((model) =>
      runClassCommand(model, "editClassNamespace", [
        selected.sourceKey,
        { label: label.trim() },
      ]),
    );
  }

  editSelectedNote(text: string): boolean {
    const selected = this.snapshot.selectedNote;
    if (!selected || !text.trim()) return false;
    return this.commitClassCommand((model) =>
      runClassCommand(model, "editClassNote", [
        selected.id,
        { text: text.trim() },
      ]),
    );
  }

  override deleteSelection(): boolean {
    const state = this.snapshot;
    if (state.selectedRelation) {
      return this.commitClassCommand((model) =>
        runClassCommand(model, "deleteClassRelation", [
          state.selectedRelation!.id,
        ]),
      );
    }
    if (state.selectedNote) {
      return this.commitClassCommand((model) =>
        runClassCommand(model, "deleteClassNote", [state.selectedNote!.id]),
      );
    }
    if (state.selectedNamespace) {
      return this.commitClassCommand((model) =>
        runClassCommand(model, "deleteClassNamespace", [
          state.selectedNamespace!.sourceKey,
          "ungroup",
          "keep-free",
        ]),
      );
    }
    if (state.selectedClass) {
      return this.commitClassCommand((model) =>
        runClassCommand(model, "deleteClassSelection", [
          [state.selectedClass!.sourceKey],
          "keep-free",
        ]),
      );
    }
    const { nodeIds, edgeIds, subgraphIds } = this.getSelectionIdentities();
    const keys = [...nodeIds, ...edgeIds, ...subgraphIds];
    if (keys.length > 0) {
      return this.commitClassCommand((model) =>
        runClassCommand(model, "deleteClassSelection", [keys, "keep-free"]),
      );
    }
    return super.deleteSelection();
  }
}
