// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type { Cell, CellStyle, Rectangle, Tile } from "./contract";
import { contains } from "./geometry";
import { tileKey } from "./projection";
import type { WorkbookSession } from "./session";

export interface SelectionFormat {
  readonly disabled: "protected" | "format-range" | undefined;
  readonly number: CellStyle["preset"] | "custom" | "mixed" | undefined;
  readonly horizontal: CellStyle["horizontal"] | "mixed" | undefined;
  readonly vertical: CellStyle["vertical"] | "mixed" | undefined;
  readonly wrap: boolean | "mixed" | undefined;
  readonly bold: boolean | "mixed" | undefined;
  readonly italic: boolean | "mixed" | undefined;
  readonly underline: boolean | "mixed" | undefined;
  readonly strike: boolean | "mixed" | undefined;
  readonly font: string | null | "mixed" | undefined;
  readonly fontSize: number | null | "mixed" | undefined;
  readonly foreground: string | null | "mixed" | undefined;
  readonly background: string | null | "mixed" | undefined;
  readonly hasBorder: boolean | "mixed" | undefined;
  readonly merged: boolean;
  readonly canMerge: boolean;
}

const cellKey = (row: number, column: number) => row * 16384 + column;

const intersects = (a: Rectangle, b: Rectangle) =>
  a.row < b.row + b.rows &&
  a.row + a.rows > b.row &&
  a.column < b.column + b.columns &&
  a.column + a.columns > b.column;

interface IndexedTile {
  tile: Tile;
  rows: Map<number, number>;
  columns: Map<number, number>;
  cells: Map<number, Cell>;
  styles: Map<number, CellStyle>;
  normal: CellStyle | undefined;
}

function indexTile(tile: Tile): IndexedTile {
  const rows = new Map<number, number>();
  for (const line of tile.rows) rows.set(line.index, line.size);
  const columns = new Map<number, number>();
  for (const line of tile.columns) columns.set(line.index, line.size);
  const cells = new Map<number, Cell>();
  for (const cell of tile.cells)
    cells.set(cellKey(cell.row, cell.column), cell);
  const styles = new Map<number, CellStyle>();
  for (const style of tile.styles) styles.set(style.id, style);
  return {
    tile,
    rows,
    columns,
    cells,
    styles,
    normal: styles.get(0),
  };
}

/** Never infer uniform formatting from just the first cell or a clipped
 * viewport. Unknown and genuinely mixed states have different meanings, while
 * scrolling an already-loaded selection offscreen must preserve its format. */
export function selectionFormat(session: WorkbookSession): SelectionFormat {
  const { viewport, view, info, edit } = session;
  if (!view || !viewport || session.error) {
    return {
      disabled: undefined,
      number: undefined,
      horizontal: undefined,
      vertical: undefined,
      wrap: undefined,
      bold: undefined,
      italic: undefined,
      underline: undefined,
      strike: undefined,
      font: undefined,
      fontSize: undefined,
      foreground: undefined,
      background: undefined,
      hasBorder: undefined,
      merged: false,
      canMerge: false,
    };
  }
  const selection = session.selection;
  const count = selection.rows * selection.columns;
  const disabled: SelectionFormat["disabled"] =
    view.sheet.formatCells === false
      ? "protected"
      : edit.structure.band || count > 16384
        ? "format-range"
        : undefined;
  const canMerge = count > 1;
  const snapshotKey = info
    ? `${info.revisionId}:${view.sheet.id}:${selection.row}:${selection.column}:${selection.rows}:${selection.columns}`
    : undefined;

  const viewportCells = viewport?.cells ?? [];
  const viewportByKey = new Map<number, CellStyle | undefined>();
  const viewportMerges: { merge: Rectangle; style: CellStyle | undefined }[] =
    [];
  let merged = false;

  for (const painted of viewportCells) {
    // Only trust a painted cell's style when its owning tile is actually loaded;
    // project() otherwise fills unloaded slots with StyleId(0) once any tile loads.
    const paintedLoaded =
      painted.style !== undefined &&
      session.cachedTile(tileKey(painted)) !== undefined;
    if (paintedLoaded && contains(selection, painted)) {
      viewportByKey.set(cellKey(painted.row, painted.column), painted.style);
    }
    if (painted.merge && intersects(painted.merge, selection)) {
      merged = true;
      if (paintedLoaded) {
        viewportMerges.push({ merge: painted.merge, style: painted.style });
      }
    }
  }

  let styles: (CellStyle | undefined)[];
  let partial: boolean;

  if (edit.structure.band || count > 16384) {
    // Full-row/column bands are disabled for formatting; never enumerate >16k cells.
    styles = Array.from(viewportByKey.values());
    partial = true;
  } else {
    const tileCache = new Map<number, IndexedTile | null>();
    const loadTile = (row: number, column: number): IndexedTile | null => {
      const id = tileKey({ row, column });
      if (tileCache.has(id)) return tileCache.get(id)!;
      const raw = session.cachedTile(id);
      const indexed = raw ? indexTile(raw) : null;
      tileCache.set(id, indexed);
      if (indexed && !merged) {
        if (indexed.tile.merges.some((m) => intersects(m, selection))) {
          merged = true;
        }
      }
      return indexed;
    };

    const resolveFromTile = (
      row: number,
      column: number,
    ): { found: boolean; hidden?: boolean; style?: CellStyle } => {
      const indexed = loadTile(row, column);
      if (!indexed) return { found: false };
      const rowSize = indexed.rows.get(row);
      const colSize = indexed.columns.get(column);
      if (rowSize === undefined || colSize === undefined) {
        return { found: false };
      }
      if (rowSize <= 0 || colSize <= 0) {
        return { found: true, hidden: true };
      }
      const merge = indexed.tile.merges.find((m) =>
        contains(m, { row, column }),
      );
      if (merge && (merge.row !== row || merge.column !== column)) {
        const originKey = cellKey(merge.row, merge.column);
        if (viewportByKey.has(originKey)) {
          return { found: true, style: viewportByKey.get(originKey) };
        }
        const originTile = loadTile(merge.row, merge.column);
        if (!originTile) return { found: false };
        const originCell = originTile.cells.get(originKey);
        return {
          found: true,
          style: originCell
            ? (originTile.styles.get(originCell.styleId) ?? originTile.normal)
            : originTile.normal,
        };
      }
      const cell = indexed.cells.get(cellKey(row, column));
      return {
        found: true,
        // Sparse cells omitted from tile.cells inherit the workbook's Normal style (StyleId 0).
        style: cell
          ? (indexed.styles.get(cell.styleId) ?? indexed.normal)
          : indexed.normal,
      };
    };

    styles = [];
    partial = false;
    const endRow = selection.row + selection.rows;
    const endCol = selection.column + selection.columns;
    for (let r = selection.row; r < endRow; r++) {
      for (let c = selection.column; c < endCol; c++) {
        const id = cellKey(r, c);
        if (viewportByKey.has(id)) {
          styles.push(viewportByKey.get(id));
          continue;
        }
        const covering = viewportMerges.find((entry) =>
          contains(entry.merge, { row: r, column: c }),
        );
        if (covering) {
          styles.push(covering.style);
          continue;
        }
        const resolved = resolveFromTile(r, c);
        if (!resolved.found) {
          partial = true;
        } else if (!resolved.hidden) {
          styles.push(resolved.style);
        }
      }
    }
    if (!partial && styles.length === 0) {
      partial = true;
    }
  }

  if (partial && snapshotKey) {
    const cached = session.readFormatSnapshot(snapshotKey);
    if (cached) {
      return {
        ...cached,
        disabled,
        canMerge,
      };
    }
  }

  const uniform = <T>(read: (s: CellStyle | undefined) => T) => {
    const value = read(styles[0]);
    if (styles.some((s) => read(s) !== value)) return "mixed" as const;
    return partial ? undefined : value;
  };
  // An authored custom Excel format can itself be the word "mixed".
  const uniformCode = uniform((s) => s?.format === styles[0]?.format);
  const result: SelectionFormat = {
    disabled,
    number:
      uniformCode === "mixed" || uniformCode === undefined
        ? uniformCode
        : styles[0]
          ? (styles[0].preset ?? "custom")
          : "GENERAL",
    horizontal: uniform((s) => s?.horizontal ?? "GENERAL"),
    vertical: uniform((s) => s?.vertical ?? "BOTTOM"),
    wrap: uniform((s) => s?.wrap ?? false),
    bold: uniform((s) => s?.bold ?? false),
    italic: uniform((s) => s?.italic ?? false),
    underline: uniform((s) => s?.underline ?? false),
    strike: uniform((s) => s?.strike ?? false),
    font: uniform((s) => s?.font ?? null),
    fontSize: uniform((s) => s?.fontSize ?? null),
    foreground: uniform((s) => s?.foreground ?? null),
    background: uniform((s) => s?.background ?? null),
    hasBorder: uniform((s) => Boolean(s?.borders.length)),
    merged,
    canMerge,
  };
  if (!partial && snapshotKey) {
    session.writeFormatSnapshot(snapshotKey, result);
  }
  return result;
}
