// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type {
  Address,
  AutoFilterCommand,
  ConditionalFormatCommand,
  MergeMode,
  Position,
  Rectangle,
  ReplaceCommand,
  SortKey,
  StyleChange,
  Target,
  WorkbookHost,
  WorkbookOperation,
  WorkbookWrite,
} from "./contract";
import type { WorkbookSession } from "./session";

import { WorkbookClipboard } from "./clipboard";
import { selectionFormat } from "./format";
import { WorkbookStructure } from "./structure";
import { FillGesture } from "./fill";
import { FormulaTools } from "./formula-tools";
type Field = "cell" | "formula";
type Next = { area: Rectangle } | Address | "down" | "across";
type Problem =
  | "invalid"
  | "blocked"
  | "conflict"
  | "uncertain"
  | "confirm-excel"
  | "confirm-structure"
  | "invalid-sheet"
  | "unsafe-structure"
  | "finish"
  | "sum-unavailable"
  | "assist-error"
  | "clipboard-shape"
  | "clipboard-error"
  | "clipboard-values-only"
  | "clipboard-missing";
interface Draft {
  origin: Position;
  original?: string;
  text: string;
  field: Field;
  start: number;
  end: number;
  composing: boolean;
}

/** One draft and one outstanding intent per mount. Neither a validation error
 * nor a changed remote head can silently replace the author's input. */
export class WorkbookEditor {
  draft?: Draft;
  problem?: Problem;
  saving = false;
  savedRevision?: string;
  /** A superseded draft is never bound to the current cell implicitly. */
  retained?: { draft: Draft; sheet: string };
  private destination?: Position;
  private submitting?: Promise<string | undefined>;
  private request?: WorkbookWrite;
  private waiting?: Field;
  private next?: Next;
  readonly structure: WorkbookStructure;
  readonly clipboard: WorkbookClipboard;
  readonly fill: FillGesture;
  readonly formula: FormulaTools;
  formatPainter?: { source: Target; sticky: boolean; revisionId: string };
  private readonly writer: WorkbookHost["writer"];
  constructor(
    private readonly session: WorkbookSession,
    host: WorkbookHost,
    private readonly signal: AbortSignal,
    private readonly notify: () => void,
    private readonly reload: (returnTo?: string) => Promise<void>,
  ) {
    this.writer = host.writer;
    this.structure = new WorkbookStructure(
      session,
      (command) => this.start(command),
      notify,
    );
    this.clipboard = new WorkbookClipboard(session, this, host, notify);
    this.fill = new FillGesture(session, this, notify);
    signal.addEventListener(
      "abort",
      () => {
        this.resetSelection();
        this.reset();
        this.retained = undefined;
        this.destination = undefined;
        this.formatPainter = undefined;
      },
      {
        once: true,
      },
    );
    this.formula = new FormulaTools(this, session, host, signal, notify);
  }

  private get writable() {
    return !!this.writer && !!this.session.info?.actions.includes("EDIT");
  }
  get enabled() {
    return this.writable && !this.retained;
  }
  get guarded() {
    return this.pending || !!this.retained;
  }
  get pending() {
    return !!this.draft || !!this.request || this.saving;
  }
  get locked() {
    return this.saving || this.problem === "uncertain";
  }
  get source() {
    const { detail, selectedCell: c } = this.session;
    if (detail?.formula) return "=" + detail.formula.replace(/^=/, "");
    if (c?.hasFormula) return "";
    if (c?.entry != null) return c.entry;
    if (c?.number != null) return String(c.number);
    if (c?.boolean != null) return c.boolean ? "TRUE" : "FALSE";
    return c?.text ?? c?.display ?? "";
  }
  get available() {
    const { selectedCell, detail } = this.session;
    return this.enabled && !detail?.hidden && !selectedCell?.spill;
  }
  resetSelection() {
    this.structure.reset();
    this.destination = undefined;
    this.clipboard.cancel();
    this.fill.reset();
    this.waiting = undefined;
    if (!this.pending) {
      this.problem = undefined;
      this.formula.reset();
    }
  }
  inspected() {
    if (this.waiting && !this.session.viewport?.pending)
      this.begin(this.waiting);
  }
  begin(field: Field, replace?: string) {
    const { view, selectedCell, detail, viewport } = this.session;
    if (!view || !this.enabled || this.pending) return;
    if (!this.available) {
      this.problem = "blocked";
      this.notify();
      return;
    }
    if (viewport?.pending && !selectedCell && replace === undefined) {
      this.waiting = field;
      return;
    }
    if (selectedCell?.hasFormula && !detail && replace === undefined) {
      this.waiting = field;
      return;
    }
    this.waiting = undefined;
    this.clipboard.cancel();
    this.fill.reset();
    const original =
      (selectedCell?.hasFormula && !detail) ||
      (viewport?.pending && !selectedCell)
        ? undefined
        : this.source;
    const text = replace ?? original ?? "";
    this.problem = undefined;
    this.draft = {
      origin: {
        ...view.active,
        sheetId: view.sheet.id,
        revisionId: this.session.info!.revisionId,
      },
      field,
      original,
      text,
      start: text.length,
      end: text.length,
      composing: false,
    };
    this.formula.update();
    this.notify();
  }
  change(text: string, start: number, end: number) {
    const draft = this.draft;
    if (!draft || this.locked) return;
    Object.assign(draft, { text, start, end });
    this.formula.update();
    this.request = undefined;
    if (this.problem !== "conflict") this.problem = undefined;
    this.notify();
  }
  refuse() {
    if (!this.problem && !this.saving && !this.retained) {
      this.problem = "finish";
      this.notify();
    }
  }
  // A refresh is an explicit choice. Keep the text apart from the new
  // snapshot even when the same sheet and address still happen to exist.
  retain() {
    const draft = this.draft;
    if (!draft || this.problem === "uncertain") return;
    const sheet =
      this.session.info?.sheets.find((s) => s.id === draft.origin.sheetId)
        ?.name ?? "";
    this.reset();
    this.destination = undefined;
    this.retained = { draft, sheet };
  }
  reloadConflict() {
    if (this.saving || this.draft?.composing || this.problem === "uncertain")
      return;
    const origin =
      this.draft?.origin.sheetId ?? this.retained?.draft.origin.sheetId;
    this.retain();
    this.reset();
    void this.sync(origin);
  }
  /** Never infer a destination from dimensions. A row insertion and a
   * deletion may leave the same address pointing to different content. */
  chooseTarget() {
    const { info, view } = this.session;
    if (!this.retained || this.saving || !view || !info) return;
    this.destination = {
      ...view.active,
      sheetId: view.sheet.id,
      revisionId: info.revisionId,
    };
    this.notify();
  }
  get canReapply() {
    return this.writable;
  }
  get chosen() {
    const at = this.destination;
    const { view, info, viewport, selectedCell, detail, error } = this.session;
    if (
      !at ||
      !view ||
      this.session.stale ||
      !this.retained ||
      !this.writable ||
      this.saving ||
      error ||
      !viewport ||
      viewport.pending ||
      info?.revisionId !== at.revisionId ||
      view.sheet.id !== at.sheetId ||
      view.active.row !== at.row ||
      view.active.column !== at.column ||
      selectedCell?.spill ||
      detail?.hidden ||
      (selectedCell?.hasFormula && !detail) ||
      this.session.selection.rows !== 1 ||
      this.session.selection.columns !== 1 ||
      !viewport.cells.some(
        (c) => c.row === at.row && c.column === at.column && !c.merge,
      )
    )
      return;
    return at;
  }
  reapply() {
    const origin = this.chosen;
    if (!origin || !this.retained) return;
    this.draft = {
      ...this.retained.draft,
      origin,
      original: this.source,
      field: "formula",
      composing: false,
    };
    this.retained = undefined;
    this.destination = undefined;
    this.problem = undefined;
    this.commit();
  }
  conflict() {
    if (this.problem !== "uncertain") this.problem = "conflict";
    this.notify();
  }
  private reset() {
    this.structure.impact = undefined;
    const origin = this.draft?.origin;
    this.formula.reset();
    this.draft = undefined;
    this.problem = undefined;
    this.request = undefined;
    this.next = undefined;
    this.waiting = undefined;
    return origin?.sheetId;
  }
  cancel() {
    if (this.saving || this.draft?.composing) return;
    this.retained = undefined;
    this.destination = undefined;
    const stale = this.problem === "conflict" || this.problem === "uncertain";
    const origin = this.reset();
    this.session.revealVersion++;
    if (stale) void this.sync(origin);
    else {
      if (origin) this.session.switchSheet(origin);
      this.notify();
    }
  }
  private async sync(origin?: string) {
    this.saving = true;
    this.notify();
    this.submitting = undefined;
    await this.reload(origin);
    this.saving = false;
    this.notify();
  }
  commit(next?: Next) {
    const draft = this.draft;
    if (!draft || draft.composing || this.locked || this.problem === "conflict")
      return;
    if (this.request) {
      this.refuse();
      return;
    }
    if (draft.origin.revisionId !== this.session.info?.revisionId)
      return this.conflict();
    if (draft.text === draft.original) {
      const origin = this.reset();
      if (origin) this.session.switchSheet(origin);
      this.advance(next);
      return;
    }
    const { row, column, sheetId } = draft.origin;
    const target = { row, column, sheetId, rows: 1, columns: 1 };
    this.start({ set: { target, value: { entry: draft.text } } }, next);
  }
  applyRange(
    command: Extract<WorkbookOperation, { paste: unknown } | { fill: unknown }>,
    area?: Rectangle,
  ) {
    if (!this.enabled || this.pending) return;
    const target =
      "paste" in command ? command.paste.target : command.fill.target;
    if (
      target.sheetId !== this.session.view?.sheet.id ||
      target.rows * target.columns > 16384
    ) {
      this.problem = "clipboard-shape";
      this.notify();
      return;
    }
    this.start(command, { area: area ?? target });
  }
  clear() {
    if (!this.enabled || this.pending) return;
    if (
      this.structure.band &&
      this.session.selection.rows * this.session.selection.columns > 16384
    ) {
      this.problem = "clipboard-shape";
      this.notify();
      return;
    }
    const target = {
      ...this.session.selection,
      sheetId: this.session.view!.sheet.id,
    };
    this.start({ clear: target });
  }
  recalculate() {
    if (this.enabled && !this.pending && !this.session.stale)
      this.start({ action: "RECALCULATE" });
  }
  /** Capture the revision from the acknowledgement, never from a later
   * metadata read. Even a successful save may immediately be superseded. */
  async settle(revisionId: string) {
    if (
      this.signal.aborted ||
      this.retained ||
      this.session.stale ||
      this.session.error
    )
      return;
    if (this.saving) return this.submitting;
    if (
      this.session.info?.revisionId !== revisionId ||
      this.request ||
      this.draft?.composing ||
      this.problem === "conflict"
    ) {
      this.refuse();
      return;
    }
    if (this.draft) this.commit();
    if (this.saving) return this.submitting;
    if (!this.guarded) return revisionId;
    return undefined;
  }
  get formatting() {
    return selectionFormat(this.session);
  }
  format(change: StyleChange) {
    const { view, selection, stale, error } = this.session;
    if (
      !view ||
      stale ||
      error ||
      !this.enabled ||
      this.pending ||
      this.formatting.disabled
    )
      return;
    this.start({
      format: { target: { sheetId: view.sheet.id, ...selection }, change },
    });
  }
  pickFormatPainter(sticky = false) {
    const { view, info, selection, stale, error } = this.session;
    if (
      !view ||
      !info ||
      stale ||
      error ||
      !this.enabled ||
      this.pending ||
      this.formatting.disabled
    )
      return;
    if (this.formatPainter && !sticky) {
      this.formatPainter = undefined;
      this.notify();
      return;
    }
    this.formatPainter = {
      source: { sheetId: view.sheet.id, ...selection },
      sticky,
      revisionId: info.revisionId,
    };
    this.notify();
  }
  cancelFormatPainter() {
    if (!this.formatPainter) return;
    this.formatPainter = undefined;
    this.notify();
  }
  applyFormatPainter(area: Rectangle) {
    const fp = this.formatPainter;
    const { view, info, stale, error } = this.session;
    if (
      !fp ||
      !view ||
      !info ||
      stale ||
      error ||
      !this.enabled ||
      this.pending
    ) {
      this.formatPainter = undefined;
      this.notify();
      return;
    }
    const target: Target = { sheetId: view.sheet.id, ...area };
    if (!fp.sticky) this.formatPainter = undefined;
    this.start({ paintFormat: { source: fp.source, target } });
  }
  freeze(rows: number, columns: number) {
    const { view, stale, error } = this.session;
    if (!view || stale || error || !this.enabled || this.pending) return;
    this.start({ freeze: { sheetId: view.sheet.id, rows, columns } });
  }
  merge(mode: MergeMode) {
    const { view, selection, stale, error } = this.session;
    if (
      !view ||
      stale ||
      error ||
      !this.enabled ||
      this.pending ||
      this.formatting.disabled
    )
      return;
    this.start({
      merge: { target: { sheetId: view.sheet.id, ...selection }, mode },
    });
  }
  sort(
    keys: SortKey[],
    options?: {
      target?: Rectangle;
      hasHeader?: boolean | null;
      matchCase?: boolean;
      autoExpand?: boolean;
    },
  ) {
    const { view, selection, stale, error } = this.session;
    if (
      !view ||
      stale ||
      error ||
      !this.enabled ||
      this.pending ||
      !keys.length
    )
      return;
    const area = options?.target ?? selection;
    this.start({
      sort: {
        target: { sheetId: view.sheet.id, ...area },
        keys,
        hasHeader: options?.hasHeader,
        matchCase: options?.matchCase ?? false,
        autoExpand: options?.autoExpand ?? false,
      },
    });
  }
  autoFilter(command: AutoFilterCommand) {
    const { view, stale, error } = this.session;
    if (!view || stale || error || !this.enabled || this.pending) return;
    this.start({ autoFilter: command });
  }
  conditionalFormat(command: ConditionalFormatCommand) {
    const { view, stale, error } = this.session;
    if (!view || stale || error || !this.enabled || this.pending) return;
    this.start({ conditionalFormat: command });
  }
  replace(command: ReplaceCommand) {
    const { view, stale, error } = this.session;
    if (!view || stale || error || !this.enabled || this.pending) return;
    this.start({ replace: command });
  }
  toggle(property: "bold" | "italic" | "underline" | "strike" | "wrap") {
    const state = this.formatting;
    if (property === "bold") this.format({ bold: state.bold !== true });
    if (property === "italic") this.format({ italic: state.italic !== true });
    if (property === "underline")
      this.format({ underline: state.underline !== true });
    if (property === "strike") this.format({ strike: state.strike !== true });
    if (property === "wrap") this.format({ wrap: state.wrap !== true });
  }
  history(action: "UNDO" | "REDO") {
    if (
      !this.enabled ||
      this.pending ||
      !this.session.info?.actions.includes(action)
    )
      return;
    this.start({ action });
  }
  private start(command: WorkbookOperation, next?: Next) {
    this.clipboard.cancel();
    this.fill.reset();
    this.next = next;
    this.request = {
      command,
      baseRevision: this.session.info!.revisionId,
      operationId: this.writer!.newId(),
      acceptExcelCalculation: false,
    };
    this.submitting = this.submit();
  }
  get deletion() {
    const command = this.request?.command;
    if (command && "structure" in command) {
      const { change } = command.structure;
      if ("delete" in change || "deleteSheet" in change) return change;
    }
    return undefined;
  }
  retry() {
    if (!this.request || this.saving) return;
    if (this.problem === "confirm-excel")
      this.request = {
        ...this.request,
        operationId: this.writer!.newId(),
        acceptExcelCalculation: true,
      };
    else if (
      this.problem === "confirm-structure" &&
      this.structure.impact &&
      "structure" in this.request.command
    ) {
      this.request = {
        ...this.request,
        operationId: this.writer!.newId(),
        command: {
          structure: {
            ...this.request.command.structure,
            confirmation: this.structure.impact.confirmation,
          },
        },
      };
      this.structure.impact = undefined;
    } else if (this.problem !== "uncertain") return;
    this.submitting = this.submit();
  }
  private advance(next?: Next) {
    if (next === "down") this.session.move(1, 0);
    else if (next === "across") this.session.move(0, 1);
    else if (next && "area" in next) this.session.selectRange(next.area);
    else if (next) this.session.select(next);
    this.session.revealVersion++;
    this.notify();
  }
  private async submit() {
    this.formula.reset();
    this.saving = true;
    this.problem = undefined;
    this.notify();
    const command = this.request!.command;
    const structural = "structure" in command || "resize" in command;
    try {
      const reply = await this.writer!.execute(
        this.request!,
        AbortSignal.any([this.signal, AbortSignal.timeout(30000)]),
      );
      if (this.signal.aborted) return;
      if (reply.blocked) {
        this.request = undefined;
        this.problem = structural
          ? "unsafe-structure"
          : reply.blocked === "FORMULA"
            ? "invalid"
            : "blocked";
      } else if (reply.confirmStructure) {
        this.structure.impact = reply.confirmStructure;
        this.problem = "confirm-structure";
      } else if (reply.confirmExcel) {
        this.problem = "confirm-excel";
      } else if (reply.revisionId) {
        const next = this.next;
        const beforeAdd =
          "structure" in command && "addSheet" in command.structure.change
            ? this.session.info?.sheets.map((s) => s.id)
            : undefined;
        // Reading the origin before metadata refresh would query a head
        // we already know was superseded by this very command.
        const origin = this.reset();
        await this.reload(origin);
        if (
          !this.signal.aborted &&
          !this.session.error &&
          !this.session.stale
        ) {
          this.savedRevision = reply.revisionId;
          if (
            (structural ||
              "freeze" in command ||
              "sort" in command ||
              "autoFilter" in command ||
              ("action" in command && command.action !== "RECALCULATE")) &&
            this.session.info?.revisionId === reply.revisionId
          ) {
            await this.session.revealCommitted(beforeAdd);
          } else if (
            ("format" in command ||
              "paintFormat" in command ||
              "merge" in command ||
              "conditionalFormat" in command) &&
            this.session.info?.revisionId === reply.revisionId
          ) {
            const restoreTarget =
              "format" in command
                ? command.format.target
                : "paintFormat" in command
                  ? command.paintFormat.target
                  : "merge" in command
                    ? command.merge.target
                    : undefined;
            if (
              restoreTarget &&
              this.session.view?.sheet.id === restoreTarget.sheetId
            ) {
              this.session.restoreSelection(restoreTarget);
            } else {
              this.advance(next);
            }
          } else this.advance(next);
          return reply.revisionId;
        }
      } else this.problem = "uncertain";
    } catch (error) {
      if (this.signal.aborted) return;
      const message = error instanceof Error ? error.message : String(error);
      if (
        message.includes("MIX_WORKBOOK_HEAD_CHANGED") ||
        message.includes("MIX_WORKBOOK_HISTORY_UNAVAILABLE")
      )
        this.problem = "conflict";
      else if (
        (structural || "format" in command) &&
        (message.includes("MIX_WORKBOOK_UNSAFE_EDIT") ||
          message.includes("MIX_WORKBOOK_EDIT_LIMIT"))
      ) {
        this.problem = structural ? "unsafe-structure" : "blocked";
        this.request = undefined;
      } else if (message.includes("MIX_WORKBOOK_INVALID")) {
        this.problem = structural ? "invalid-sheet" : "invalid";
        this.request = undefined;
      } else this.problem = "uncertain";
    } finally {
      this.saving = false;
      if (!this.session.info && this.draft && this.problem !== "uncertain")
        this.retain();
      else if (this.draft && this.problem !== "confirm-excel")
        this.formula.update();
      this.notify();
    }
    return undefined;
  }
}
