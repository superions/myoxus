// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type {
  Address,
  Position,
  Rectangle,
  WorkbookHost,
  WorkbookOperation,
  WorkbookWrite,
} from "./contract";
import type { WorkbookSession } from "./session";

import { WorkbookClipboard } from "./clipboard";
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
  private request?: WorkbookWrite;
  private waiting?: Field;
  private next?: Next;
  readonly clipboard: WorkbookClipboard;
  readonly fill: FillGesture;
  readonly formula: FormulaTools;
  private readonly writer: WorkbookHost["writer"];
  constructor(
    private readonly session: WorkbookSession,
    host: WorkbookHost,
    private readonly signal: AbortSignal,
    private readonly notify: () => void,
    private readonly reload: (returnTo?: string) => Promise<void>,
  ) {
    this.writer = host.writer;
    this.clipboard = new WorkbookClipboard(session, this, host, notify);
    this.fill = new FillGesture(session, this, notify);
    signal.addEventListener("abort", () => this.resetSelection(), {
      once: true,
    });
    this.formula = new FormulaTools(this, session, host, signal, notify);
  }

  get enabled() {
    return !!this.writer && !!this.session.info?.actions.includes("EDIT");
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
    if (!this.problem && !this.saving) {
      this.problem = "finish";
      this.notify();
    }
  }
  conflict() {
    if (this.problem !== "uncertain") this.problem = "conflict";
    this.notify();
  }
  private reset() {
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
    const target = {
      ...this.session.selection,
      sheetId: this.session.view!.sheet.id,
    };
    this.start({ clear: target });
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
    void this.submit();
  }
  retry() {
    if (!this.request || this.saving) return;
    if (this.problem === "confirm-excel")
      this.request = {
        ...this.request,
        operationId: this.writer!.newId(),
        acceptExcelCalculation: true,
      };
    else if (this.problem !== "uncertain") return;
    void this.submit();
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
    try {
      const reply = await this.writer!.execute(
        this.request!,
        AbortSignal.any([this.signal, AbortSignal.timeout(30000)]),
      );
      if (this.signal.aborted) return;
      if (reply.blocked) {
        this.request = undefined;
        this.problem = reply.blocked === "FORMULA" ? "invalid" : "blocked";
      } else if (reply.confirmExcel) {
        this.problem = "confirm-excel";
      } else if (reply.revisionId) {
        const next = this.next;
        // Reading the origin before metadata refresh would query a head
        // we already know was superseded by this very command.
        const origin = this.reset();
        await this.reload(origin);
        if (!this.signal.aborted && !this.session.error) this.advance(next);
      } else this.problem = "uncertain";
    } catch (error) {
      if (this.signal.aborted) return;
      const message = error instanceof Error ? error.message : String(error);
      if (
        message.includes("MIX_WORKBOOK_HEAD_CHANGED") ||
        message.includes("MIX_WORKBOOK_HISTORY_UNAVAILABLE")
      )
        this.problem = "conflict";
      else if (message.includes("MIX_WORKBOOK_INVALID")) {
        this.problem = "invalid";
        this.request = undefined;
      } else this.problem = "uncertain";
    } finally {
      this.saving = false;
      if (this.draft && this.problem !== "confirm-excel") this.formula.update();
      this.notify();
    }
  }
}
