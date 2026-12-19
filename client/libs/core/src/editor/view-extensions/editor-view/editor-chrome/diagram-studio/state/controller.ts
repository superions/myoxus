// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  getMermaidBlockSource,
  readStateProjectionModel,
  runStateCommand,
  stateModelToVisual,
  stateProjectionBinding,
  type MermaidStateDirection,
  type MermaidStateModel,
  type MermaidStateNodeKind,
  type NamedStateNotation,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type StateEndpointOption = {
  readonly id: string;
  readonly sourceKey: string;
  readonly label: string;
  readonly kind: MermaidStateNodeKind | "composite";
};

export type StateSelectedState = {
  readonly sourceKey: string;
  readonly id: string;
  readonly label: string;
  readonly kind: MermaidStateNodeKind;
  readonly descriptions: ReadonlyArray<{
    readonly id: string;
    readonly text: string;
  }>;
};

export type StateSelectedComposite = {
  readonly sourceKey: string;
  readonly id: string;
  readonly label: string;
};

export type StateSelectedTransition = {
  readonly id: string;
  readonly from: string;
  readonly to: string;
  readonly label: string;
};

export type StateSelectedNote = {
  readonly id: string;
  readonly label: string;
  readonly form: "inline" | "multiline" | "floating";
  readonly side: "left of" | "right of";
  readonly stateId?: string;
  readonly floatingId?: string;
};

export type StateStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly direction: MermaidStateDirection;
  readonly states: readonly StateEndpointOption[];
  readonly composites: ReadonlyArray<{
    readonly sourceKey: string;
    readonly id: string;
    readonly label: string;
  }>;
  readonly selectionKind:
    "none" | "state" | "multi-state" | "composite" | "transition" | "note";
  readonly selectedStateIds: readonly string[];
  readonly quickConnectPair: readonly [string, string] | null;
  readonly selectedState: StateSelectedState | null;
  readonly selectedComposite: StateSelectedComposite | null;
  readonly selectedTransition: StateSelectedTransition | null;
  readonly selectedNote: StateSelectedNote | null;
};

const EMPTY_SNAPSHOT: StateStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "stateDiagram-v2\n",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  direction: "TB",
  states: [],
  composites: [],
  selectionKind: "none",
  selectedStateIds: [],
  quickConnectPair: null,
  selectedState: null,
  selectedComposite: null,
  selectedTransition: null,
  selectedNote: null,
};

function nextStateId(model: MermaidStateModel, prefix: string): string {
  const existing = new Set([
    ...model.states.map((s) => s.id),
    ...model.composites.map((c) => c.id),
    ...model.notes.map((n) => n.floatingId ?? n.id),
  ]);
  let index = 1;
  while (existing.has(`${prefix}${index}`)) index += 1;
  return `${prefix}${index}`;
}

/**
 * Validates and normalizes a 2-state quick-connect pair so `end` is never the
 * transition source and `start` is never the target, rejecting terminal-to-terminal
 * pairs (`[*] --> [*]`).
 */
export function resolveStateQuickConnectPair(
  model: MermaidStateModel,
  fromId: string,
  toId: string,
): readonly [string, string] | null {
  if (!fromId || !toId) return null;
  const fromState = model.states.find((s) => s.id === fromId);
  const toState = model.states.find((s) => s.id === toId);
  const fromIsTerminal =
    fromState?.kind === "start" || fromState?.kind === "end";
  const toIsTerminal = toState?.kind === "start" || toState?.kind === "end";
  if (fromIsTerminal && toIsTerminal) return null;
  if (fromState?.kind === "end" || toState?.kind === "start") {
    return [toId, fromId];
  }
  return [fromId, toId];
}

/**
 * External-store controller bridging the docked State Studio Ribbon to
 * `@virgultum/block-mermaid` State commands and native Edgeless GFX projection.
 */
export class StateStudioController extends DiagramStudioBaseController<StateStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected override matchesDiagramType(
    diagramType: string | undefined,
  ): boolean {
    return diagramType === "stateDiagram-v2" || diagramType === "stateDiagram";
  }

  protected override defaultStarterSource(): string {
    return "stateDiagram-v2\n";
  }

  protected override defaultOwnerTitle(): string {
    return "State Diagram";
  }

  protected override computeSnapshot(): StateStudioSnapshot {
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
    const model = readStateProjectionModel(source, visual ?? undefined);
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
    const states: StateEndpointOption[] = [
      ...model.states
        .filter((s) => s.kind !== "start" && s.kind !== "end")
        .map((s) => ({
          id: s.id,
          sourceKey: s.sourceKey ?? s.id,
          label: s.label || s.id,
          kind: s.kind,
        })),
      ...model.composites.map((c) => ({
        id: c.id,
        sourceKey: c.sourceKey ?? c.id,
        label: c.label || c.id,
        kind: "composite" as const,
      })),
    ];
    const composites = model.composites.map((c) => ({
      sourceKey: c.sourceKey ?? c.id,
      id: c.id,
      label: c.label || c.id,
    }));

    const selectedStateIds: string[] = [];
    let selectedNoteId: string | null = null;
    for (const nodeId of nodeIds) {
      const vNode = visual?.nodes.find((n) => n.id === nodeId);
      const binding = vNode ? stateProjectionBinding(vNode) : undefined;
      if (binding?.role === "note") {
        selectedNoteId = binding.sourceKey;
        continue;
      }
      const matchedState = model.states.find(
        (s) => s.sourceKey === nodeId || s.id === nodeId,
      );
      if (matchedState) {
        if (!selectedStateIds.includes(matchedState.id)) {
          selectedStateIds.push(matchedState.id);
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

    let selectionKind: StateStudioSnapshot["selectionKind"] = "none";
    let selectedState: StateSelectedState | null = null;
    let selectedComposite: StateSelectedComposite | null = null;
    let selectedTransition: StateSelectedTransition | null = null;
    let selectedNote: StateSelectedNote | null = null;

    if (edgeIds.length === 1) {
      const transition = model.transitions.find(
        (tr) => tr.id === edgeIds[0] || tr.sourceKey === edgeIds[0],
      );
      if (transition) {
        selectionKind = "transition";
        selectedTransition = {
          id: transition.id,
          from: transition.from,
          to: transition.to,
          label: transition.label,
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
          label: note.label,
          form: note.form ?? "inline",
          side: note.placement,
          stateId: note.stateId,
          floatingId: note.floatingId,
        };
      }
    } else if (subgraphIds.length === 1 && selectedStateIds.length === 0) {
      const comp = model.composites.find(
        (c) => c.sourceKey === subgraphIds[0] || c.id === subgraphIds[0],
      );
      if (comp) {
        selectionKind = "composite";
        selectedComposite = {
          sourceKey: comp.sourceKey ?? comp.id,
          id: comp.id,
          label: comp.label || comp.id,
        };
      }
    } else if (selectedStateIds.length === 1) {
      const st = model.states.find((s) => s.id === selectedStateIds[0]);
      if (st) {
        selectionKind = "state";
        selectedState = {
          sourceKey: st.sourceKey ?? st.id,
          id: st.id,
          label: st.label || st.id,
          kind: st.kind,
          descriptions: (st.descriptions ?? []).map((d) => ({
            id: d.id,
            text: d.text,
          })),
        };
      }
    } else if (selectedStateIds.length > 1) {
      selectionKind = "multi-state";
    }

    const quickConnectPair =
      selectedStateIds.length === 2
        ? resolveStateQuickConnectPair(
            model,
            selectedStateIds[0]!,
            selectedStateIds[1]!,
          )
        : null;

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: model.states.length + model.composites.length,
      edgeCount: model.transitions.length,
      subgraphCount: model.composites.length,
      canUndo,
      canRedo,
      activeTool,
      direction: model.direction ?? "TB",
      states,
      composites,
      selectionKind,
      selectedStateIds,
      quickConnectPair,
      selectedState,
      selectedComposite,
      selectedTransition,
      selectedNote,
    };
  }

  private commitStateCommand(
    run: (model: MermaidStateModel) => {
      readonly status: string;
      readonly source: string;
      readonly model: MermaidStateModel;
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
    const model = readStateProjectionModel(source, visual ?? undefined);
    if (!model) return false;
    const wasBlank = model.states.length === 0 && model.composites.length === 0;
    const res = run(model);
    if (res.status !== "changed") return false;
    const nextVisual = stateModelToVisual(res.model);
    const applied = this.applySourceMutation(owner, res.source, {
      invalidSyntaxError: "Invalid Mermaid State syntax",
      fitWhenPopulated: options?.fitWhenPopulated ?? wasBlank,
      visualModel: nextVisual,
    });
    if (!applied.ok) return false;
    if (res.selection) {
      if (options?.selectKind === "edge") {
        this.selectGfxEdge(owner, res.selection);
      } else if (options?.selectKind === "subgraph") {
        const comp = res.model.composites.find(
          (c) => c.id === res.selection || c.sourceKey === res.selection,
        );
        this.selectGfxSubgraph(owner, comp?.sourceKey ?? res.selection);
      } else if (options?.selectKind === "node") {
        const st = res.model.states.find(
          (s) => s.id === res.selection || s.sourceKey === res.selection,
        );
        const note = res.model.notes.find(
          (n) => n.id === res.selection || n.sourceKey === res.selection,
        );
        this.selectGfxNode(
          owner,
          st?.sourceKey ?? note?.sourceKey ?? res.selection,
        );
      }
      this.refresh();
    }
    return true;
  }

  addState(): boolean {
    const parentId = this.snapshot.selectedComposite?.id;
    return this.commitStateCommand(
      (model) => {
        const id = nextStateId(model, "State");
        const count = model.states.filter((s) => s.kind === "state").length + 1;
        return runStateCommand(model, "addState", [
          {
            id,
            label: `State ${count}`,
            ...(parentId ? { anchor: { parentId } } : {}),
          },
        ]);
      },
      { selectKind: "node" },
    );
  }

  addPseudostate(kind: NamedStateNotation): boolean {
    const parentId = this.snapshot.selectedComposite?.id;
    const prefix =
      kind === "choice" ? "Choice" : kind === "fork" ? "Fork" : "Join";
    return this.commitStateCommand(
      (model) => {
        const id = nextStateId(model, prefix);
        return runStateCommand(model, "addStatePseudostate", [
          {
            id,
            kind,
            ...(parentId ? { anchor: { parentId } } : {}),
          },
        ]);
      },
      { selectKind: "node" },
    );
  }

  addTerminal(kind: "start" | "end", target?: string): boolean {
    const resolvedTarget =
      target ??
      (this.snapshot.selectedState &&
      this.snapshot.selectedState.kind !== "start" &&
      this.snapshot.selectedState.kind !== "end"
        ? this.snapshot.selectedState.id
        : undefined) ??
      this.snapshot.selectedComposite?.id ??
      this.snapshot.states[0]?.id;
    if (!resolvedTarget) return false;
    return this.commitStateCommand(
      (model) =>
        runStateCommand(model, "addStateTerminal", [
          { kind, target: resolvedTarget },
        ]),
      { selectKind: "edge" },
    );
  }

  addComposite(): boolean {
    const selection =
      this.snapshot.selectedStateIds.length >= 2
        ? [...this.snapshot.selectedStateIds]
        : undefined;
    return this.commitStateCommand(
      (model) => {
        const id = nextStateId(model, "Composite");
        const count = model.composites.length + 1;
        return runStateCommand(model, "addStateComposite", [
          {
            id,
            label: `Composite ${count}`,
            ...(selection ? { selection } : {}),
          },
        ]);
      },
      { selectKind: "subgraph" },
    );
  }

  addNote(): boolean {
    const selectedState =
      this.snapshot.selectedState &&
      this.snapshot.selectedState.kind !== "start" &&
      this.snapshot.selectedState.kind !== "end"
        ? this.snapshot.selectedState.id
        : this.snapshot.selectedComposite?.id;
    return this.commitStateCommand(
      (model) => {
        if (selectedState) {
          return runStateCommand(model, "addStateNote", [
            {
              form: "inline",
              text: "Note",
              target: selectedState,
              side: "right of",
            },
          ]);
        }
        const floatingId = nextStateId(model, "Note");
        return runStateCommand(model, "addStateNote", [
          {
            form: "floating",
            text: "Note",
            floatingId,
            side: "right of",
          },
        ]);
      },
      { selectKind: "node" },
    );
  }

  addTransition(params: { from: string; to: string; label?: string }): boolean {
    if (!params.from || !params.to) return false;
    return this.commitStateCommand(
      (model) => {
        const pair = resolveStateQuickConnectPair(
          model,
          params.from,
          params.to,
        );
        if (!pair) {
          return {
            status: "rejected",
            source: model.sourceDocument.source,
            model,
          };
        }
        return runStateCommand(model, "addStateTransition", [
          {
            from: pair[0],
            to: pair[1],
            label: params.label?.trim() || undefined,
          },
        ]);
      },
      { selectKind: "edge" },
    );
  }

  setDirection(direction: MermaidStateDirection): boolean {
    return this.commitStateCommand((model) =>
      runStateCommand(model, "editStateAppearance", [{ direction }]),
    );
  }

  applyAutoLayout(): boolean {
    const owner = this.findOwner();
    if (!owner) return false;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readStateProjectionModel(source, visual ?? undefined);
    if (
      !model ||
      (model.states.length === 0 && model.composites.length === 0)
    ) {
      return false;
    }
    const applied = this.applyModel(owner, stateModelToVisual(model));
    if (applied) this.fitDiagram();
    return applied;
  }

  editSelectedStateLabel(label: string): boolean {
    const selected = this.snapshot.selectedState;
    if (!selected || selected.kind !== "state" || !label.trim()) return false;
    return this.commitStateCommand((model) =>
      runStateCommand(model, "editState", [
        selected.sourceKey,
        { label: label.trim() },
      ]),
    );
  }

  addDescriptionToSelectedState(text: string): boolean {
    const selected = this.snapshot.selectedState;
    if (!selected || selected.kind !== "state" || !text.trim()) return false;
    return this.commitStateCommand((model) =>
      runStateCommand(model, "addStateDescription", [
        selected.sourceKey,
        text.trim(),
      ]),
    );
  }

  deleteDescription(descriptionId: string): boolean {
    return this.commitStateCommand((model) =>
      runStateCommand(model, "deleteStateDescription", [descriptionId]),
    );
  }

  convertSelectedStateKind(kind: NamedStateNotation | "state"): boolean {
    const selected = this.snapshot.selectedState;
    if (!selected || selected.kind === "start" || selected.kind === "end") {
      return false;
    }
    return this.commitStateCommand((model) =>
      runStateCommand(model, "convertStatePseudostate", [
        selected.sourceKey,
        kind,
      ]),
    );
  }

  editSelectedCompositeLabel(label: string): boolean {
    const selected = this.snapshot.selectedComposite;
    if (!selected || !label.trim()) return false;
    return this.commitStateCommand((model) =>
      runStateCommand(model, "editStateComposite", [
        selected.sourceKey,
        { label: label.trim() },
      ]),
    );
  }

  addRegionToSelectedComposite(): boolean {
    const selected = this.snapshot.selectedComposite;
    if (!selected) return false;
    return this.commitStateCommand((model) =>
      runStateCommand(model, "addStateRegion", [selected.sourceKey]),
    );
  }

  editSelectedTransitionLabel(label: string): boolean {
    const selected = this.snapshot.selectedTransition;
    if (!selected) return false;
    return this.commitStateCommand((model) =>
      runStateCommand(model, "editStateTransition", [
        selected.id,
        { label: label.trim() },
      ]),
    );
  }

  editSelectedNoteText(text: string): boolean {
    const selected = this.snapshot.selectedNote;
    if (!selected || !text.trim()) return false;
    return this.commitStateCommand((model) =>
      runStateCommand(model, "editStateNote", [
        selected.id,
        {
          form: selected.form,
          text: text.trim(),
          target: selected.stateId,
          floatingId: selected.floatingId,
          side: selected.side,
        },
      ]),
    );
  }

  override deleteSelection(): boolean {
    const state = this.snapshot;
    if (state.selectedTransition) {
      return this.commitStateCommand((model) =>
        runStateCommand(model, "deleteStateTransition", [
          state.selectedTransition!.id,
        ]),
      );
    }
    if (state.selectedNote) {
      return this.commitStateCommand((model) =>
        runStateCommand(model, "deleteStateNote", [state.selectedNote!.id]),
      );
    }
    if (state.selectedComposite) {
      return this.commitStateCommand((model) =>
        runStateCommand(model, "deleteStateComposite", [
          state.selectedComposite!.sourceKey,
          { children: "reassign" },
        ]),
      );
    }
    if (state.selectedState) {
      if (
        state.selectedState.kind === "start" ||
        state.selectedState.kind === "end"
      ) {
        return this.commitStateCommand((model) =>
          runStateCommand(model, "deleteStatePseudostate", [
            state.selectedState!.id,
            "all",
          ]),
        );
      }
      return this.commitStateCommand((model) =>
        runStateCommand(model, "deleteStateSelection", [
          [state.selectedState!.sourceKey],
        ]),
      );
    }
    if (state.selectedStateIds.length > 0) {
      return this.commitStateCommand((model) => {
        const selectedStates = state.selectedStateIds
          .map((id) => model.states.find((s) => s.id === id))
          .filter((s): s is NonNullable<typeof s> => Boolean(s));
        const regularKeys = selectedStates
          .filter((s) => s.kind !== "start" && s.kind !== "end")
          .map((s) => s.sourceKey ?? s.id);
        const terminalIds = selectedStates
          .filter((s) => s.kind === "start" || s.kind === "end")
          .map((s) => s.id);
        let currentModel = model;
        let lastRes: {
          readonly status: string;
          readonly source: string;
          readonly model: MermaidStateModel;
          readonly selection?: string;
        } = {
          status: "unchanged",
          source: model.sourceDocument.source,
          model,
        };
        if (regularKeys.length > 0) {
          const res = runStateCommand(currentModel, "deleteStateSelection", [
            regularKeys,
          ]);
          if (res.status === "changed") {
            currentModel = res.model;
            lastRes = res;
          }
        }
        for (const terminalId of terminalIds) {
          const res = runStateCommand(currentModel, "deleteStatePseudostate", [
            terminalId,
            "all",
          ]);
          if (res.status === "changed") {
            currentModel = res.model;
            lastRes = res;
          }
        }
        return lastRes;
      });
    }
    return super.deleteSelection();
  }
}
