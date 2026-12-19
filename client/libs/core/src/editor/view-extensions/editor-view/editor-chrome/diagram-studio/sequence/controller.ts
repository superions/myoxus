// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  getMermaidBlockSource,
  readSequenceProjectionModel,
  runSequenceCommand,
  sequenceModelToVisual,
  sequenceNodeBinding,
  type MermaidSequenceControlKind,
  type MermaidSequenceMessageArrow,
  type MermaidSequenceModel,
  type MermaidSequenceNotePlacement,
  type SequenceParticipantType,
} from "@virgultum/block-mermaid";
import type { EditorHost } from "@virgultum/editor/std";
import {
  DiagramStudioBaseController,
  type DiagramStudioBaseSnapshot,
} from "../base-controller";

export type SequenceSelectedParticipant = {
  readonly sourceKey: string;
  readonly id: string;
  readonly label: string;
  readonly type: SequenceParticipantType;
  readonly index: number;
  readonly canMoveLeft: boolean;
  readonly canMoveRight: boolean;
};

export type SequenceSelectedMessage = {
  readonly id: string;
  readonly from: string;
  readonly to: string;
  readonly arrow: MermaidSequenceMessageArrow;
  readonly label: string;
  readonly activation?: "+" | "-";
};

export type SequenceSelectedNote = {
  readonly id: string;
  readonly label: string;
  readonly placement: MermaidSequenceNotePlacement;
  readonly participantIds: readonly string[];
};

export type SequenceSelectedFragment = {
  readonly id: string;
  readonly kind: MermaidSequenceControlKind;
  readonly label: string;
  readonly canAddBranch: boolean;
};

export type SequenceSelectedBackground = {
  readonly id: string;
  readonly kind: "box" | "rect";
  readonly label: string;
  readonly color: string;
};

export type SequenceStudioSnapshot = DiagramStudioBaseSnapshot & {
  readonly autonumber: boolean;
  readonly participants: ReadonlyArray<{
    readonly sourceKey: string;
    readonly id: string;
    readonly label: string;
    readonly type: SequenceParticipantType;
  }>;
  readonly selectionKind:
    | "none"
    | "participant"
    | "multi-participant"
    | "message"
    | "note"
    | "fragment"
    | "background";
  readonly selectedParticipantIds: readonly string[];
  readonly selectedParticipant: SequenceSelectedParticipant | null;
  readonly selectedMessage: SequenceSelectedMessage | null;
  readonly selectedNote: SequenceSelectedNote | null;
  readonly selectedFragment: SequenceSelectedFragment | null;
  readonly selectedBackground: SequenceSelectedBackground | null;
};

const EMPTY_SNAPSHOT: SequenceStudioSnapshot = {
  hasOwner: false,
  ownerId: null,
  source: "sequenceDiagram\n",
  nodeCount: 0,
  edgeCount: 0,
  subgraphCount: 0,
  canUndo: false,
  canRedo: false,
  activeTool: "default",
  autonumber: false,
  participants: [],
  selectionKind: "none",
  selectedParticipantIds: [],
  selectedParticipant: null,
  selectedMessage: null,
  selectedNote: null,
  selectedFragment: null,
  selectedBackground: null,
};

const PARTICIPANT_PREFIX_BY_TYPE: Record<SequenceParticipantType, string> = {
  participant: "Service",
  actor: "User",
  boundary: "Boundary",
  control: "Controller",
  entity: "Entity",
  database: "Database",
  collections: "Collection",
  queue: "Queue",
};

/** Theme-neutral translucent tint for `rect` blocks across Light and Dark themes. */
const SEQUENCE_RECT_NEUTRAL_TINT = "rgba(148, 163, 184, 0.14)";

function nextParticipantId(
  model: MermaidSequenceModel,
  type: SequenceParticipantType,
): { id: string; label: string } {
  const stem = PARTICIPANT_PREFIX_BY_TYPE[type] ?? "Participant";
  const used = new Set(model.participants.map((p) => p.id.toLowerCase()));
  if (!used.has(stem.toLowerCase())) {
    return { id: stem, label: stem };
  }
  let index = 2;
  while (used.has(`${stem}${index}`.toLowerCase())) index += 1;
  return { id: `${stem}${index}`, label: `${stem} ${index}` };
}

/**
 * External-store controller bridging the docked Sequence Studio Ribbon to
 * `@virgultum/block-mermaid`'s authoritative Sequence commands and native
 * Edgeless GFX projection.
 */
export class SequenceStudioController extends DiagramStudioBaseController<SequenceStudioSnapshot> {
  constructor(host: EditorHost | null) {
    super(host, EMPTY_SNAPSHOT);
  }

  protected override matchesDiagramType(
    diagramType: string | undefined,
  ): boolean {
    return diagramType === "sequenceDiagram" || diagramType === "sequence";
  }

  protected override defaultStarterSource(): string {
    return "sequenceDiagram\n";
  }

  protected override defaultOwnerTitle(): string {
    return "Sequence";
  }

  private readSequenceModel() {
    const owner = this.findOwner();
    if (!owner) return null;
    const source = getMermaidBlockSource(owner.props);
    const visual = this.readVisualModel(owner);
    const model = readSequenceProjectionModel(source, visual ?? undefined);
    if (!model) return null;
    return { owner, source, visual, model };
  }

  protected override computeSnapshot(): SequenceStudioSnapshot {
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
    const model = readSequenceProjectionModel(source, visual ?? undefined);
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
    const participants = model.participants.map((p) => ({
      sourceKey: p.sourceKey,
      id: p.id,
      label: p.label || p.id,
      type: p.type,
    }));

    const selectedParticipantKeys: string[] = [];
    let selectedNoteId: string | null = null;
    let selectedFragmentId: string | null = null;
    for (const nodeId of nodeIds) {
      const vNode = visual?.nodes.find((n) => n.id === nodeId);
      const binding = vNode ? sequenceNodeBinding(vNode) : undefined;
      if (binding) {
        if (
          binding.role === "participant" ||
          binding.role === "lifeline" ||
          binding.role === "lifecycle"
        ) {
          if (!selectedParticipantKeys.includes(binding.sourceKey)) {
            selectedParticipantKeys.push(binding.sourceKey);
          }
        } else if (binding.role === "note") {
          selectedNoteId = binding.sourceKey;
        } else if (binding.role === "branch") {
          const ownerFrag = model.controls.find(
            (c) =>
              c.id === binding.sourceKey ||
              c.branches.some((b) => b.id === binding.sourceKey),
          );
          if (ownerFrag) {
            selectedFragmentId = ownerFrag.id;
          }
        }
      } else {
        const directParticipant = model.participants.find(
          (p) => p.sourceKey === nodeId || p.id === nodeId,
        );
        if (
          directParticipant &&
          !selectedParticipantKeys.includes(directParticipant.sourceKey)
        ) {
          selectedParticipantKeys.push(directParticipant.sourceKey);
        } else {
          const directFrag = model.controls.find(
            (c) => c.id === nodeId || c.branches.some((b) => b.id === nodeId),
          );
          if (directFrag) {
            selectedFragmentId = directFrag.id;
          }
        }
      }
    }

    let selectionKind: SequenceStudioSnapshot["selectionKind"] = "none";
    let selectedParticipant: SequenceSelectedParticipant | null = null;
    let selectedMessage: SequenceSelectedMessage | null = null;
    let selectedNote: SequenceSelectedNote | null = null;
    let selectedFragment: SequenceSelectedFragment | null = null;
    let selectedBackground: SequenceSelectedBackground | null = null;

    if (edgeIds.length === 1) {
      const msg = model.messages.find((m) => m.id === edgeIds[0]);
      if (msg) {
        selectionKind = "message";
        selectedMessage = {
          id: msg.id,
          from: msg.from,
          to: msg.to,
          arrow: msg.arrow,
          label: msg.label,
          activation: msg.activation,
        };
      }
    } else if (selectedNoteId) {
      const note = model.notes.find((n) => n.id === selectedNoteId);
      if (note) {
        selectionKind = "note";
        selectedNote = {
          id: note.id,
          label: note.label,
          placement: note.placement,
          participantIds: note.participantIds,
        };
      }
    } else if (selectedFragmentId || subgraphIds.length === 1) {
      const fragmentCandidateId = selectedFragmentId ?? subgraphIds[0];
      const frag = model.controls.find((c) => c.id === fragmentCandidateId);
      if (frag) {
        selectionKind = "fragment";
        selectedFragment = {
          id: frag.id,
          kind: frag.kind,
          label: frag.label,
          canAddBranch:
            frag.kind === "alt" ||
            frag.kind === "par" ||
            frag.kind === "par_over" ||
            frag.kind === "critical",
        };
      } else if (subgraphIds.length === 1) {
        const bg = model.backgrounds.find((b) => b.id === subgraphIds[0]);
        if (bg) {
          selectionKind = "background";
          selectedBackground = {
            id: bg.id,
            kind: bg.kind,
            label: bg.label,
            color: bg.color,
          };
        }
      }
    } else if (selectedParticipantKeys.length === 1) {
      const idx = model.participants.findIndex(
        (p) => p.sourceKey === selectedParticipantKeys[0],
      );
      const p = idx >= 0 ? model.participants[idx] : undefined;
      if (p) {
        selectionKind = "participant";
        selectedParticipant = {
          sourceKey: p.sourceKey,
          id: p.id,
          label: p.label || p.id,
          type: p.type,
          index: idx,
          canMoveLeft: idx > 0 && !p.createdBy,
          canMoveRight: idx < model.participants.length - 1 && !p.createdBy,
        };
      }
    } else if (selectedParticipantKeys.length > 1) {
      selectionKind = "multi-participant";
    }

    const selectedParticipantIds = selectedParticipantKeys
      .map((key) => model.participants.find((p) => p.sourceKey === key)?.id)
      .filter((id): id is string => Boolean(id));

    return {
      hasOwner: true,
      ownerId: owner.id,
      source,
      nodeCount: model.participants.length,
      edgeCount: model.messages.length,
      subgraphCount: model.controls.length + model.backgrounds.length,
      canUndo,
      canRedo,
      activeTool,
      autonumber: Boolean(model.autonumber?.enabled),
      participants,
      selectionKind,
      selectedParticipantIds,
      selectedParticipant,
      selectedMessage,
      selectedNote,
      selectedFragment,
      selectedBackground,
    };
  }

  private commitSequenceCommand(
    run: (model: MermaidSequenceModel) => {
      readonly status: string;
      readonly source: string;
      readonly model: MermaidSequenceModel;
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
    const model = readSequenceProjectionModel(source, visual ?? undefined);
    if (!model) return false;
    const wasBlank = model.participants.length === 0;
    const res = run(model);
    if (res.status !== "changed") return false;
    const applied = this.applySourceMutation(owner, res.source, {
      invalidSyntaxError: "Invalid Mermaid Sequence syntax",
      fitWhenPopulated: options?.fitWhenPopulated ?? wasBlank,
      visualModel: sequenceModelToVisual(res.model),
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

  addParticipant(type: SequenceParticipantType): boolean {
    return this.commitSequenceCommand(
      (model) => {
        const { id, label } = nextParticipantId(model, type);
        return runSequenceCommand(model, "addSequenceParticipant", [
          { id, label, type },
        ]);
      },
      { selectKind: "node" },
    );
  }

  editSelectedParticipant(changes: {
    label?: string;
    type?: SequenceParticipantType;
  }): boolean {
    const selected = this.snapshot.selectedParticipant;
    if (!selected) return false;
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "editSequenceParticipant", [
        selected.sourceKey,
        changes,
      ]),
    );
  }

  moveSelectedParticipant(direction: "left" | "right"): boolean {
    const selected = this.snapshot.selectedParticipant;
    if (!selected) return false;
    const list = this.snapshot.participants;
    const targetIndex =
      direction === "left" ? selected.index - 1 : selected.index + 2;
    if (direction === "left" && selected.index <= 0) return false;
    if (direction === "right" && selected.index >= list.length - 1) {
      return false;
    }
    const beforeId = list[targetIndex]?.sourceKey;
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "moveSequenceParticipant", [
        selected.sourceKey,
        { beforeId },
      ]),
    );
  }

  addMessage(params: {
    from: string;
    to: string;
    arrow?: MermaidSequenceMessageArrow;
    label?: string;
    activation?: "+" | "-";
  }): boolean {
    if (!params.from || !params.to) return false;
    return this.commitSequenceCommand(
      (model) =>
        runSequenceCommand(model, "addSequenceMessage", [
          {
            from: params.from,
            to: params.to,
            arrow: params.arrow ?? "->>",
            label: params.label?.trim() || "Request",
            centralFrom: false,
            centralTo: false,
            activation: params.activation,
          },
          {},
        ]),
      { selectKind: "edge" },
    );
  }

  editSelectedMessage(changes: {
    label?: string;
    arrow?: MermaidSequenceMessageArrow;
    activation?: "+" | "-" | undefined;
  }): boolean {
    const selected = this.snapshot.selectedMessage;
    if (!selected) return false;
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "editSequenceMessage", [selected.id, changes]),
    );
  }

  flipSelectedMessage(): boolean {
    const selected = this.snapshot.selectedMessage;
    if (!selected) return false;
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "flipSequenceMessage", [selected.id]),
    );
  }

  addNote(
    placement: MermaidSequenceNotePlacement = "over",
    label = "Note",
  ): boolean {
    const state = this.snapshot;
    const targetIds = state.selectedParticipantIds.length
      ? state.selectedParticipantIds.slice(0, placement === "over" ? 2 : 1)
      : state.participants[0]
        ? [state.participants[0].id]
        : [];
    if (!targetIds.length) return false;
    return this.commitSequenceCommand(
      (model) =>
        runSequenceCommand(model, "addSequenceNote", [
          {
            participantIds: [...targetIds],
            placement,
            label,
          },
          {},
        ]),
      { selectKind: "node" },
    );
  }

  editSelectedNote(changes: {
    label?: string;
    placement?: MermaidSequenceNotePlacement;
  }): boolean {
    const selected = this.snapshot.selectedNote;
    if (!selected) return false;
    const nextPlacement = changes.placement ?? selected.placement;
    const participantIds =
      nextPlacement === "over"
        ? [...selected.participantIds]
        : [selected.participantIds[0]!];
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "editSequenceNote", [
        selected.id,
        {
          ...(changes.label !== undefined ? { label: changes.label } : {}),
          ...(changes.placement !== undefined
            ? { placement: nextPlacement, participantIds }
            : {}),
        },
      ]),
    );
  }

  addFragment(kind: MermaidSequenceControlKind, label?: string): boolean {
    const defaultLabel =
      kind === "loop"
        ? "Every interval"
        : kind === "alt"
          ? "Success"
          : kind === "opt"
            ? "Optional"
            : kind === "par" || kind === "par_over"
              ? "Parallel task"
              : kind === "critical"
                ? "Critical section"
                : "On error";
    return this.commitSequenceCommand(
      (model) =>
        runSequenceCommand(model, "addSequenceFragment", [
          {
            kind,
            label: label ?? defaultLabel,
            start: {},
          },
        ]),
      { selectKind: "subgraph" },
    );
  }

  editSelectedFragment(changes: {
    kind?: MermaidSequenceControlKind;
    label?: string;
  }): boolean {
    const selected = this.snapshot.selectedFragment;
    if (!selected) return false;
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "editSequenceFragment", [selected.id, changes]),
    );
  }

  addBranchToSelectedFragment(label = "Otherwise"): boolean {
    const selected = this.snapshot.selectedFragment;
    if (!selected || !selected.canAddBranch) return false;
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "addSequenceBranch", [selected.id, { label }]),
    );
  }

  addBox(label = "Group", fill = ""): boolean {
    const selectedIds = [...this.snapshot.selectedParticipantIds];
    return this.commitSequenceCommand(
      (model) => {
        const added = runSequenceCommand(model, "addSequenceBox", [
          { label, color: fill },
        ]);
        if (
          added.status !== "changed" ||
          !added.selection ||
          !selectedIds.length
        ) {
          return added;
        }
        const boxId = added.selection;
        let current = added;
        for (const participantId of selectedIds) {
          const participant = current.model.participants.find(
            (p) => p.id === participantId,
          );
          if (!participant || participant.createdBy) continue;
          const moved = runSequenceCommand(
            current.model,
            "moveSequenceParticipant",
            [participant.sourceKey, { boxId }],
          );
          if (moved.status === "changed") {
            current = moved;
          }
        }
        return { ...current, selection: boxId };
      },
      { selectKind: "subgraph" },
    );
  }

  addRect(fill = SEQUENCE_RECT_NEUTRAL_TINT): boolean {
    return this.commitSequenceCommand(
      (model) =>
        runSequenceCommand(model, "addSequenceRect", [
          { color: fill, start: {} },
        ]),
      { selectKind: "subgraph" },
    );
  }

  editSelectedBackground(changes: { label?: string; color?: string }): boolean {
    const selected = this.snapshot.selectedBackground;
    if (!selected) return false;
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "editSequenceBackground", [
        selected.id,
        changes,
      ]),
    );
  }

  toggleAutonumber(): boolean {
    return this.commitSequenceCommand((model) =>
      runSequenceCommand(model, "editSequenceAutonumber", [
        {
          enabled: !model.autonumber?.enabled,
          start: model.autonumber?.start || 1,
          step: model.autonumber?.step || 1,
        },
      ]),
    );
  }

  override deleteSelection(): boolean {
    const state = this.snapshot;
    if (state.selectedMessage) {
      return this.commitSequenceCommand((model) =>
        runSequenceCommand(model, "deleteSequenceMessage", [
          state.selectedMessage!.id,
        ]),
      );
    }
    if (state.selectedNote) {
      return this.commitSequenceCommand((model) =>
        runSequenceCommand(model, "deleteSequenceNote", [
          state.selectedNote!.id,
        ]),
      );
    }
    if (state.selectedFragment) {
      return this.commitSequenceCommand((model) =>
        runSequenceCommand(model, "deleteSequenceFragment", [
          state.selectedFragment!.id,
          true,
        ]),
      );
    }
    if (state.selectedBackground) {
      return this.commitSequenceCommand((model) =>
        runSequenceCommand(model, "deleteSequenceBackground", [
          state.selectedBackground!.id,
        ]),
      );
    }
    if (state.selectedParticipant) {
      return this.commitSequenceCommand((model) =>
        runSequenceCommand(model, "deleteSequenceParticipant", [
          state.selectedParticipant!.sourceKey,
        ]),
      );
    }
    if (state.selectedParticipantIds.length > 0) {
      const read = this.readSequenceModel();
      if (!read) return false;
      const keys = state.selectedParticipantIds
        .map(
          (id) => read.model.participants.find((p) => p.id === id)?.sourceKey,
        )
        .filter((k): k is string => Boolean(k));
      if (!keys.length) return false;
      return this.commitSequenceCommand((model) =>
        runSequenceCommand(model, "deleteSequenceSelection", [keys]),
      );
    }
    return super.deleteSelection();
  }
}
