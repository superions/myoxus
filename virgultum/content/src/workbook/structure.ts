// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type {
  Address,
  LayoutOperation,
  LineTarget,
  SheetAxis,
  StructureChange,
  StructureImpact,
} from "./contract";
import type { WorkbookSession } from "./session";
import { columnName } from "./geometry";

type Context = { revision: string; sheetId: string };
type Band = LineTarget & { count: number };
type Prompt = Context & { kind: "add" | "rename"; name: string };
type Drag = Context &
  LineTarget & {
    start: number;
    initial: number;
    pixels: number;
  };
const between = (n: number, start: number, count: number) =>
  n >= start && n < start + count;

/** Selection and resize intents live in one view. Coordinates are never
 * reused against a new head after an open menu or a pointer capture. */
export class WorkbookStructure {
  band?: Band;
  prompt?: Prompt;
  drag?: Drag;
  impact?: StructureImpact;
  constructor(
    private readonly session: WorkbookSession,
    private readonly send: (op: LayoutOperation) => void,
    private readonly notify: () => void,
  ) {}
  get enabled() {
    const { info, edit, stale, error } = this.session;
    return (
      !!info &&
      !info.preview &&
      !info.calcTable &&
      !stale &&
      !error &&
      edit.enabled &&
      !edit.pending
    );
  }
  get revision() {
    return this.session.info!.revisionId;
  }
  get canChangeSheets() {
    return this.enabled && !this.session.info?.structureProtected;
  }
  get canChangeLines() {
    return this.enabled && !this.session.view!.sheet.protected;
  }
  canSize(axis: SheetAxis) {
    const sheet = this.session.view!.sheet;
    return (
      this.enabled && (axis === "ROWS" ? sheet.resizeRows : sheet.resizeColumns)
    );
  }
  reset() {
    this.band = undefined;
    this.drag = undefined;
    this.prompt = undefined;
  }
  private current(revision: string) {
    if (revision !== this.revision) {
      this.session.edit.conflict();
      return false;
    }
    return this.enabled;
  }
  // Right-clicking an existing rectangle leaves both corners untouched.
  context(at: Address) {
    const r = this.session.selection;
    if (
      !between(at.row, r.row, r.rows) ||
      !between(at.column, r.column, r.columns)
    )
      this.session.select(at);
  }
  header(axis: SheetAxis, at: number, preserve: boolean, extend = false) {
    if (this.session.edit.pending) return;
    const { view, selection, viewport } = this.session;
    if (!view || !viewport) return;
    const rows = axis === "ROWS";
    if (
      preserve &&
      (!this.band || this.band.axis === axis) &&
      between(
        at,
        rows ? selection.row : selection.column,
        rows ? selection.rows : selection.columns,
      )
    )
      return;
    const start = rows ? view.active.row : view.active.column;
    const fixed = rows ? view.active.column : view.active.row;
    const visible = rows ? viewport.columns : viewport.rows;
    const other = visible.some((l) => l.index === fixed)
      ? fixed
      : (visible[0]?.index ?? 0);
    const position = (i: number) =>
      rows ? { row: i, column: other } : { row: other, column: i };
    this.session.select(position(extend ? start : at), false);
    this.band = {
      axis,
      at: extend ? Math.min(start, at) : at,
      count: extend ? Math.abs(start - at) + 1 : 1,
      sheetId: view.sheet.id,
    };
    this.notify();
  }
  lines(axis: SheetAxis): Band {
    if (this.band?.axis === axis) return this.band;
    const { selection, view } = this.session;
    return {
      axis,
      sheetId: view!.sheet.id,
      at: axis === "ROWS" ? selection.row : selection.column,
      count: axis === "ROWS" ? selection.rows : selection.columns,
    };
  }
  label(axis: SheetAxis) {
    const { at, count } = this.lines(axis);
    const format = axis === "ROWS" ? (i: number) => String(i + 1) : columnName;
    return format(at) + (count > 1 ? ":" + format(at + count - 1) : "");
  }
  apply(revision: string, change: StructureChange) {
    if (!this.current(revision)) return;
    if (
      "insert" in change || "delete" in change
        ? !this.canChangeLines
        : !this.canChangeSheets
    )
      return;
    this.send({ structure: { change } });
  }
  ask(revision: string, sheetId: string, kind: Prompt["kind"]) {
    if (!this.current(revision) || !this.canChangeSheets) return;
    const sheets = this.session.info!.sheets;
    const target = sheets.find((s) => s.id === sheetId);
    if (!target) return;
    this.prompt = {
      revision,
      sheetId,
      kind,
      name: kind === "rename" ? target.name : "",
    };
    this.notify();
  }
  close() {
    this.prompt = undefined;
    this.session.revealVersion++;
    this.notify();
  }
  validName(value: string) {
    const name = value.trim();
    const prompt = this.prompt;
    return (
      !!prompt &&
      !!name &&
      name.length <= 31 &&
      !/[:\\/?*[\]]|^'|'$|^history$/i.test(name) &&
      !this.session.info!.sheets.some(
        (s) =>
          (prompt.kind === "add" || s.id !== prompt.sheetId) &&
          s.name.toLowerCase() === name.toLowerCase(),
      )
    );
  }
  name(value: string) {
    if (!this.prompt || !this.validName(value)) return;
    const { kind, sheetId, revision } = this.prompt;
    this.prompt = undefined;
    const sheet = { sheetId, name: value.trim() };
    this.apply(
      revision,
      kind === "add" ? { addSheet: sheet } : { renameSheet: sheet },
    );
  }
  reorder(revision: string, order: string[]) {
    if (!this.current(revision)) return;
    const old = this.session.info!.sheets.map((s) => s.id);
    const start = old.findIndex((v, i) => order[i] !== v);
    if (start === -1 || old.length !== order.length) return;
    // A single tab was dragged. Resolve both ends in the original order.
    const from =
      order[start] === old[start + 1] ? start : old.indexOf(order[start]);
    const to = old[order.indexOf(old[from])];
    if (to) this.apply(revision, { moveSheet: { sheetId: old[from], to } });
  }
  begin(axis: SheetAxis, at: number, start: number, initial: number) {
    if (!this.canSize(axis)) return;
    this.drag = {
      axis,
      at,
      revision: this.revision,
      sheetId: this.session.view!.sheet.id,
      start,
      initial,
      pixels: initial,
    };
    this.notify();
  }
  move(pointer: number) {
    const d = this.drag;
    if (!d) return;
    d.pixels =
      pointer === d.start
        ? d.initial
        : Math.max(
            8,
            Math.min(
              d.axis === "ROWS" ? 546 : 1785,
              Math.round(d.initial + pointer - d.start),
            ),
          );
    this.notify();
  }
  end(commit: boolean) {
    const d = this.drag;
    if (!d) return;
    this.drag = undefined;
    if (
      commit &&
      d.initial !== d.pixels &&
      this.current(d.revision) &&
      this.canSize(d.axis)
    ) {
      const { axis, at, sheetId, pixels } = d;
      this.send({ resize: { axis, at, sheetId, pixels } });
    } else this.notify();
  }
}
