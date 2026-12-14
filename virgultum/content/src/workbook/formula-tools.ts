// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type { Address, Assistance, Position, WorkbookHost } from "./contract";
import type { WorkbookEditor } from "./edit";
import type { WorkbookSession } from "./session";
import { addressName } from "./geometry";

/** Draft assistance is advisory. A late reply cannot mutate the text, the
 * committed projection, or the replacement span of a later drag. */
export class FormulaTools {
  help?: Assistance;
  focusVersion = 0;
  selected = -1;
  private dismissed = false;
  private timer?: ReturnType<typeof setTimeout>;
  private controller?: AbortController;
  private pendingPick?: { from: Address; to: Address; sheetId: string };
  private drag?: { from: Address; before: string; after: string };
  constructor(
    private readonly edit: WorkbookEditor,
    private readonly session: WorkbookSession,
    private readonly host: WorkbookHost,
    signal: AbortSignal,
    private readonly notify: () => void,
  ) {
    signal.addEventListener("abort", () => this.reset(), { once: true });
  }
  get active() {
    return !!this.edit.draft?.text.startsWith("=") && !!this.host.assist;
  }
  get interactive() {
    return (
      this.active &&
      !this.edit.locked &&
      !this.edit.draft?.composing &&
      this.edit.problem !== "conflict"
    );
  }
  get suggestions() {
    const prefix = this.help?.prefix?.toUpperCase();
    if (
      !this.interactive ||
      this.dismissed ||
      (!prefix && (!this.help?.canPick || this.hint))
    )
      return [];
    return (
      this.session.info?.language?.functions
        .filter(
          (f) =>
            !prefix ||
            f.name.startsWith(prefix) ||
            f.canonical.startsWith(prefix),
        )
        .slice(0, 4) ?? []
    );
  }
  get hint() {
    return this.session.info?.language?.functions.find(
      (f) => f.canonical === this.help?.function,
    );
  }
  reset() {
    this.controller?.abort();
    clearTimeout(this.timer);
    this.help = undefined;
    this.selected = -1;
    this.dismissed = false;
    this.drag = undefined;
    this.pendingPick = undefined;
  }
  update() {
    this.reset();
    const draft = this.edit.draft;
    if (!draft || !this.interactive || draft.text.length > 8193) return;
    const controller = (this.controller = new AbortController());
    this.timer = setTimeout(() => {
      void this.host.assist!(
        draft.origin,
        draft.text,
        draft.start,
        undefined,
        controller.signal,
      )
        .then((result) => {
          if (controller.signal.aborted) return;
          this.help = result;
          if (result.prefix) this.selected = 0;
          const pending = this.pendingPick;
          this.pendingPick = undefined;
          if (
            pending &&
            result.canPick &&
            pending.sheetId === this.session.view?.sheet.id
          ) {
            this.pick(pending.from);
            this.pick(pending.to, true);
          }
          this.notify();
        })
        .catch((error) => {
          if (
            controller.signal.aborted ||
            this.edit.problem ||
            this.edit.saving
          )
            return;
          if (String(error).includes("MIX_WORKBOOK_HEAD_CHANGED"))
            this.edit.conflict();
          else {
            this.edit.problem = "assist-error";
            this.notify();
          }
        });
    }, 90);
  }
  caret(start: number, end: number) {
    const draft = this.edit.draft;
    if (!draft || (draft.start === start && draft.end === end)) return;
    draft.start = start;
    draft.end = end;
    this.update();
    this.notify();
  }
  key(key: string) {
    const choices = this.suggestions;
    if (!choices.length) return false;
    if (key === "Escape") this.dismissed = true;
    else if (key === "ArrowDown")
      this.selected = (this.selected + 1) % choices.length;
    else if (key === "ArrowUp")
      this.selected =
        this.selected <= 0 ? choices.length - 1 : this.selected - 1;
    else if ((key === "Enter" || key === "Tab") && this.selected >= 0)
      this.choose(this.selected);
    else return false;
    this.notify();
    return true;
  }
  choose(index: number) {
    const item = this.suggestions[index],
      d = this.edit.draft;
    if (!item || !d) return;
    const before = d.text.slice(0, d.start - (this.help?.prefix?.length ?? 0));
    const after = d.text.slice(d.end);
    const pos = before.length + item.name.length + 1;
    this.focusVersion++;
    this.edit.change(
      before + item.name + (after.startsWith("(") ? "" : "()") + after,
      pos,
      pos,
    );
  }
  pick(at: Address, extend = false) {
    const d = this.edit.draft;
    if (!d || !this.interactive) return;
    // A quick drag can finish before the lexer response. Keep only the
    // endpoints for this caret, never insert blindly inside a quoted string.
    if (!this.help && d.start === d.end && d.text !== "=" && !this.drag) {
      if (!extend)
        this.pendingPick = {
          from: at,
          to: at,
          sheetId: this.session.view!.sheet.id,
        };
      else if (this.pendingPick) this.pendingPick.to = at;
      return;
    }
    if (!extend) {
      this.drag = undefined;
      if (!this.help?.canPick && d.start === d.end && d.text !== "=") return;
      this.drag = {
        from: at,
        before: d.text.slice(0, d.start),
        after: d.text.slice(d.end),
      };
    }
    const drag = this.drag;
    if (!drag) return;
    const { from, before, after } = drag;
    const sheet = this.session.view!.sheet;
    const qualifier =
      sheet.id === d.origin.sheetId
        ? ""
        : "'" + sheet.name.replaceAll("'", "''") + "'!";
    const start = addressName({
      row: Math.min(from.row, at.row),
      column: Math.min(from.column, at.column),
    });
    const end = addressName({
      row: Math.max(from.row, at.row),
      column: Math.max(from.column, at.column),
    });
    const left = before + qualifier + start + (start === end ? "" : ":" + end);
    if (d.text === left + after) return;
    d.field = "formula";
    this.focusVersion++;
    this.edit.change(left + after, left.length, left.length);
    this.drag = drag;
  }
  async sum() {
    if (!this.host.assist || !this.edit.enabled || this.edit.pending) return;
    const { row, column, columns, rows } = this.session.selection;
    const origin: Position = {
      sheetId: this.session.view!.sheet.id,
      revisionId: this.session.info!.revisionId,
      row,
      column,
    };
    this.reset();
    const controller = (this.controller = new AbortController());
    try {
      const bounds = this.session.view?.bounds;
      const maxRow = bounds ? bounds.row + bounds.rows : 1048576;
      const help =
        columns === 1 && row + rows < maxRow && rows <= 16384
          ? await this.host.assist(origin, "", 0, rows, controller.signal)
          : undefined;
      if (
        controller.signal.aborted ||
        this.edit.pending ||
        origin.revisionId !== this.session.info?.revisionId
      )
        return;
      if (!help?.proposal) {
        this.edit.problem = "sum-unavailable";
        this.notify();
        return;
      }
      this.session.reveal({ row: row + rows, column });
      this.edit.begin("formula", help.proposal);
      this.help = help;
      this.notify();
    } catch (error) {
      if (controller.signal.aborted || this.edit.pending) return;
      if (String(error).includes("MIX_WORKBOOK_HEAD_CHANGED"))
        this.edit.conflict();
      else {
        this.edit.problem = "assist-error";
        this.notify();
      }
    }
  }
}
