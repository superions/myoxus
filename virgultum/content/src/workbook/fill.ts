// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type { Address, Rectangle, Target } from "./contract";
import type { WorkbookEditor } from "./edit";
import type { WorkbookSession } from "./session";

/** The preview never mutates cells. The source rectangle excludes the new
 * area so the server can validate and translate the whole fill just once. */
export class FillGesture {
  private source?: Target;
  target?: Target;
  constructor(
    private readonly session: WorkbookSession,
    private readonly edit: WorkbookEditor,
    private readonly notify: () => void,
  ) {}
  get active() {
    return !!this.source;
  }
  shortcut(down: boolean) {
    const s = {
      ...this.session.selection,
      sheetId: this.session.view!.sheet.id,
    };
    const source = down ? { ...s, rows: 1 } : { ...s, columns: 1 };
    const target = down
      ? { ...s, row: s.row + 1, rows: s.rows - 1 }
      : { ...s, column: s.column + 1, columns: s.columns - 1 };
    if (target.rows && target.columns)
      this.edit.applyRange({ fill: { source, target } }, s);
  }
  begin() {
    if (!this.edit.enabled || this.edit.pending) return;
    this.edit.resetSelection();
    this.source = {
      ...this.session.selection,
      sheetId: this.session.view!.sheet.id,
    };
    this.notify();
  }
  point(at: Address) {
    const s = this.source;
    if (!s) return;
    const bottom = s.row + s.rows,
      right = s.column + s.columns;
    const dy =
      at.row < s.row ? at.row - s.row : Math.max(0, at.row - bottom + 1);
    const dx =
      at.column < s.column
        ? at.column - s.column
        : Math.max(0, at.column - right + 1);
    const next =
      dy === 0 && dx === 0
        ? undefined
        : Math.abs(dy) >= Math.abs(dx)
          ? { ...s, row: dy < 0 ? at.row : bottom, rows: Math.abs(dy) }
          : { ...s, column: dx < 0 ? at.column : right, columns: Math.abs(dx) };
    if (
      next?.row === this.target?.row &&
      next?.column === this.target?.column &&
      next?.rows === this.target?.rows &&
      next?.columns === this.target?.columns
    )
      return;
    this.target = next;
    this.notify();
  }
  reset() {
    this.source = undefined;
    this.target = undefined;
  }
  end(commit: boolean) {
    const { source, target } = this;
    if (!source) return;
    this.reset();
    if (commit && target) {
      const combined: Rectangle = {
        row: Math.min(source.row, target.row),
        column: Math.min(source.column, target.column),
        rows:
          source.row === target.row ? source.rows : source.rows + target.rows,
        columns:
          source.column === target.column
            ? source.columns
            : source.columns + target.columns,
      };
      this.edit.applyRange({ fill: { source, target } }, combined);
    }
    this.notify();
  }
}
