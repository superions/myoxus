// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type {
  ClipboardCell,
  PasteCell,
  Target,
  WorkbookHost,
} from "./contract";
import type { WorkbookEditor } from "./edit";
import type { WorkbookSession } from "./session";

export interface ClipboardData {
  text: string;
  html: string;
}
type Snapshot = {
  token: string;
  text: string;
  range: Target;
  cells: readonly ClipboardCell[];
};

const MAX_CELLS = 16384;
const normalized = (value: string) => value.replace(/\r\n?/g, "\n");
function quote(value: string) {
  return /["\r\n\t]/.test(value)
    ? '"' + value.replaceAll('"', '""') + '"'
    : value;
}
function valueOf({ cell, date }: ClipboardCell): PasteCell | undefined {
  if (date && cell.entry && /^\d{4}-\d{2}-\d{2}$/.test(cell.entry))
    return { entry: cell.entry };
  if (cell.number != null) return { number: cell.number };
  if (cell.text != null) return { text: cell.text };
  if (cell.boolean != null) return { boolean: cell.boolean };
  if (cell.kind === "EMPTY" && !cell.hasFormula && !cell.spill)
    return { clear: true };
  return undefined;
}

/** Delimiters inside quoted TSV cells are data. A trailing row terminator
 * does not introduce an extra row. Reject ragged data before submitting. */
function parse(text: string, values: boolean) {
  if (text.length > 1048576 || text.includes("\0")) return;
  const cells: PasteCell[] = [];
  let columns = 0,
    rows = 0,
    width = 0;
  let field = "",
    quoted = false,
    closed = false;
  const data = normalized(text).replace(/\n$/, "");
  for (let i = 0; i <= data.length; i++) {
    const c = data[i];
    if (quoted) {
      if (c === '"') {
        if (data[i + 1] === '"') {
          field += '"';
          i++;
        } else {
          closed = true;
          quoted = false;
        }
      } else if (c === undefined) return;
      else field += c;
    } else if (c === "\t" || c === "\n" || c === undefined) {
      if (cells.length >= MAX_CELLS) return;
      cells.push(
        values && field.startsWith("=") ? { text: field } : { entry: field },
      );
      width++;
      if (c !== "\t") {
        if (rows && columns !== width) return;
        columns = width;
        rows++;
        width = 0;
      }
      field = "";
      closed = false;
    } else if (closed) return;
    else if (c === '"' && !field) quoted = true;
    else field += c;
  }
  return { rows, columns, cells, origin: undefined };
}

function project(
  range: Target,
  cells: readonly ClipboardCell[],
  token: string,
) {
  if (range.rows * range.columns !== cells.length)
    throw new Error("Incomplete clipboard range");
  const lines: string[] = [];
  let html = '<table data-myoxus-workbook="' + token + '">';
  for (let i = 0; i < cells.length; i += range.columns) {
    const row = cells.slice(i, i + range.columns).map(({ cell, date }) => {
      if (cell.text != null)
        return (
          cell.entry ??
          (/^[=+\-@']/.test(cell.text) ? "'" + cell.text : cell.text)
        );
      return date
        ? cell.entry?.includes("-")
          ? cell.entry
          : cell.display
        : (cell.entry ??
            (cell.number != null ? String(cell.number) : cell.display));
    });
    lines.push(row.map(quote).join("\t"));
    html +=
      "<tr>" +
      row
        .map(
          (t) =>
            "<td>" +
            t
              .replaceAll("&", "&amp;")
              .replaceAll("<", "&lt;")
              .replaceAll(">", "&gt;") +
            "</td>",
        )
        .join("") +
      "</tr>";
  }
  return { html: html + "</table>", text: lines.join("\n") };
}

/** The OS receives a portable table, never an executable formula payload.
 * Only the originating editor can resolve the opaque marker to its immutable
 * typed snapshot. A copied formula never quietly becomes a cached scalar. */
export class WorkbookClipboard {
  private snapshot?: Snapshot;
  private task?: AbortController;
  copied = false;
  constructor(
    private readonly session: WorkbookSession,
    private readonly edit: WorkbookEditor,
    private readonly host: WorkbookHost,
    private readonly notify: () => void,
  ) {}
  get enabled() {
    return !!this.host.clipboard && !!this.host.writer;
  }
  get busy() {
    return !!this.task;
  }
  cancel() {
    this.task?.abort();
    this.task = undefined;
    this.copied = false;
  }
  private start() {
    this.cancel();
    const controller = (this.task = new AbortController());
    this.edit.problem = undefined;
    this.notify();
    return controller.signal;
  }
  private finish(signal: AbortSignal) {
    if (signal.aborted) return;
    this.task = undefined;
    this.notify();
  }
  async copy(write: (content: Promise<ClipboardData>) => Promise<void>) {
    if (
      !this.enabled ||
      this.edit.pending ||
      this.edit.fill.active ||
      this.busy
    )
      return;
    const { row, column, rows, columns } = this.session.selection;
    const sheetId = this.session.view!.sheet.id;
    const range = { row, column, rows, columns, sheetId };
    const signal = this.start();
    try {
      if (rows * columns > MAX_CELLS) {
        this.edit.problem = "clipboard-shape";
        return;
      }
      const token = this.host.writer!.newId();
      const position = {
        row,
        column,
        sheetId,
        revisionId: this.session.info!.revisionId,
      };
      const snapshot = this.host.clipboard!(
        position,
        rows,
        columns,
        signal,
      ).then((cells) => {
        signal.throwIfAborted();
        const data = project(range, cells, token);
        return { cells, data };
      });
      // Pass promises into the native write while user activation is live.
      const [result] = await Promise.all([
        snapshot,
        write(snapshot.then((r) => r.data)),
      ]);
      if (signal.aborted) return;
      this.snapshot = {
        range,
        token,
        cells: result.cells,
        text: normalized(result.data.text),
      };
      this.copied = true;
    } catch {
      if (!signal.aborted) this.edit.problem = "clipboard-error";
    } finally {
      this.finish(signal);
    }
  }
  async paste(read: () => Promise<ClipboardData>, values = false) {
    if (
      !this.edit.enabled ||
      this.edit.pending ||
      this.edit.fill.active ||
      this.busy
    )
      return;
    const selection = this.session.selection;
    const sheetId = this.session.view!.sheet.id;
    const revision = this.session.info!.revisionId;
    const signal = this.start();
    try {
      const data = await read();
      if (
        signal.aborted ||
        revision !== this.session.info?.revisionId ||
        this.edit.pending
      )
        return;
      const marker = data.html.match(/data-myoxus-workbook=["']([^"']+)["']/i);
      let matrix;
      if (
        marker &&
        this.snapshot?.token === marker[1] &&
        this.snapshot.text === normalized(data.text)
      ) {
        const {
          cells,
          range: { row, column, rows, columns },
        } = this.snapshot;
        const inputs: PasteCell[] = [];
        for (const item of cells) {
          if (!values && (item.cell.hasFormula || item.cell.spill)) {
            if (!item.formula) {
              this.edit.problem = "clipboard-values-only";
              return;
            }
            inputs.push({ formula: "=" + item.formula.replace(/^=/, "") });
          } else {
            const value = valueOf(item);
            if (!value) {
              this.edit.problem = "clipboard-missing";
              return;
            }
            inputs.push(value);
          }
        }
        matrix = {
          cells: inputs,
          rows,
          columns,
          origin: values ? undefined : { row, column },
        };
      } else if (marker && !values) {
        this.edit.problem = "clipboard-values-only";
        return;
      } else {
        if (!data.text) {
          this.edit.problem = "clipboard-error";
          return;
        }
        matrix = parse(data.text, values);
      }
      const bounds = this.session.view?.bounds;
      const maxRow = bounds ? bounds.row + bounds.rows : 1048576;
      const maxCol = bounds ? bounds.column + bounds.columns : 16384;
      if (
        !matrix ||
        ((selection.rows !== 1 || selection.columns !== 1) &&
          (matrix.rows !== selection.rows ||
            matrix.columns !== selection.columns)) ||
        selection.row + matrix.rows > maxRow ||
        selection.column + matrix.columns > maxCol
      ) {
        this.edit.problem = "clipboard-shape";
        return;
      }
      const { rows, columns, cells, origin } = matrix;
      const target = { ...selection, sheetId, rows, columns };
      this.edit.applyRange({ paste: { target, cells, origin } });
    } catch {
      if (!signal.aborted) this.edit.problem = "clipboard-error";
    } finally {
      this.finish(signal);
    }
  }
}
