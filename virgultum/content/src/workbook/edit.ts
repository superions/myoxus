// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type {
  Address,
  WorkbookHost,
  WorkbookOperation,
  WorkbookWrite,
} from "./contract";
import type { WorkbookSession } from "./session";

type Field = "cell" | "formula";
type Next = Address | "down" | "across";
type Problem =
  "invalid" | "blocked" | "conflict" | "uncertain" | "confirm-excel" | "finish";
interface Draft {
  original: string;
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
  constructor(
    private readonly session: WorkbookSession,
    private readonly writer: WorkbookHost["writer"],
    private readonly signal: AbortSignal,
    private readonly notify: () => void,
    private readonly reload: () => Promise<void>,
  ) {}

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
    if (c?.number != null) return String(c.number);
    if (c?.boolean != null) return c.boolean ? "TRUE" : "FALSE";
    return c?.text ?? c?.display ?? "";
  }
  get available() {
    const { selectedCell, detail } = this.session;
    return this.enabled && !detail?.hidden && !selectedCell?.spill;
  }
  resetSelection() {
    this.waiting = undefined;
    if (!this.pending) this.problem = undefined;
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
    const original = this.source;
    const text = replace ?? original;
    this.problem = undefined;
    this.draft = {
      field,
      original,
      text,
      start: text.length,
      end: text.length,
      composing: false,
    };
    this.notify();
  }
  change(text: string, start: number, end: number) {
    const draft = this.draft;
    if (!draft || this.locked) return;
    Object.assign(draft, { text, start, end });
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
    this.draft = undefined;
    this.problem = undefined;
    this.request = undefined;
    this.next = undefined;
    this.waiting = undefined;
  }
  cancel() {
    if (this.saving || this.draft?.composing) return;
    const stale = this.problem === "conflict" || this.problem === "uncertain";
    this.reset();
    this.session.revealVersion++;
    if (stale) void this.sync();
    else this.notify();
  }
  private async sync() {
    this.saving = true;
    this.notify();
    await this.reload();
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
    if (
      draft.text === draft.original &&
      (!this.session.selectedCell?.hasFormula || this.session.detail?.formula)
    ) {
      this.reset();
      this.advance(next);
      return;
    }
    const { active, sheet } = this.session.view!;
    const target = { ...active, sheetId: sheet.id, rows: 1, columns: 1 };
    this.start({ set: { target, value: { entry: draft.text } } }, next);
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
    else if (next) this.session.select(next);
    this.session.revealVersion++;
    this.notify();
  }
  private async submit() {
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
        this.reset();
        await this.reload();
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
      this.notify();
    }
  }
}
