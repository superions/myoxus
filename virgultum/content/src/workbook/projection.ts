// SPDX-License-Identifier: AGPL-3.0-or-later
import type {
  Address,
  Cell,
  CellStyle,
  Drawing,
  Line,
  Rectangle,
  Sheet,
  Tile,
} from "./contract";
import { Axis, contains } from "./geometry";

export const ROWS = 64,
  COLUMNS = 32;
const block = (index: number, size: number) => index - (index % size);
const key = (row: number, column: number) => row * 16384 + column;
export const tileKey = (a: Address) =>
  key(block(a.row, ROWS), block(a.column, COLUMNS));

export class SheetView {
  readonly rows: Axis;
  readonly columns: Axis;
  active: Address = { row: 0, column: 0 };
  left = 0;
  top = 0;
  constructor(
    readonly sheet: Sheet,
    preview = false,
    readonly bounds?: Rectangle,
  ) {
    const bounded = preview || !!bounds;
    if (bounds) this.active = { row: bounds.row, column: bounds.column };
    this.rows = new Axis(
      bounded
        ? sheet.rowCount
        : Math.min(
            1048576,
            Math.max(128, sheet.rowCount + 32, sheet.frozenRows),
          ),
      sheet.defaultRowHeight,
      bounds?.row,
    );
    this.columns = new Axis(
      bounded
        ? sheet.columnCount
        : Math.min(
            16384,
            Math.max(32, sheet.columnCount + 8, sheet.frozenColumns),
          ),
      sheet.defaultColumnWidth,
      bounds?.column,
    );
  }
}

export interface PaintedCell extends Address {
  width: number;
  height: number;
  left: number;
  top: number;
  cell?: Cell;
  style?: CellStyle;
  merge?: Rectangle;
  textWidth?: number;
  textOverflow?: "left" | "right";
}
export interface Viewport {
  rows: Line[];
  columns: Line[];
  cells: PaintedCell[];
  objects: Drawing[];
  pending: boolean;
}

// Project the scrolling area and both frozen axes from the same measurements.
// Merges intersecting a tile may have an origin outside that tile or the DOM.
export function project(
  view: SheetView,
  width: number,
  height: number,
  tiles: ReadonlyMap<number, Tile>,
) {
  const { sheet } = view;
  if (view.bounds) view.columns.fit(width);
  const rows = view.rows.window(view.top, height, 256, sheet.frozenRows);
  const columns = view.columns.window(
    view.left,
    width,
    128,
    sheet.frozenColumns,
  );
  const needed = new Map<number, Address>();
  const styles = new Map<number, CellStyle>();
  const values = new Map<number, Cell>();
  const merges = new Map<number, Rectangle>();
  const objects: Drawing[] = [];
  const request = (at: Address) => {
    const row = block(at.row, ROWS),
      column = block(at.column, COLUMNS);
    if (
      view.bounds &&
      (row >= view.rows.count ||
        row + ROWS <= view.rows.first ||
        column >= view.columns.count ||
        column + COLUMNS <= view.columns.first)
    ) {
      return;
    }
    needed.set(key(row, column), { row, column });
  };
  for (const row of rows)
    for (const col of columns) request({ row: row.index, column: col.index });
  const visibleTileIds = new Set(needed.keys());
  for (const id of needed.keys()) {
    const tile = tiles.get(id);
    if (!tile) continue;
    for (const style of tile.styles) styles.set(style.id, style);
    for (const cell of tile.cells) values.set(key(cell.row, cell.column), cell);
    for (const m of tile.merges) {
      if (
        !rows.some((r) => r.index >= m.row && r.index < m.row + m.rows) ||
        !columns.some(
          (c) => c.index >= m.column && c.index < m.column + m.columns,
        )
      )
        continue;
      merges.set(key(m.row, m.column), m);
      // Request all four perimeter corner tiles so merged ranges retain right
      // and bottom borders authored on edge cells outside the origin tile.
      const lastRow = m.row + m.rows - 1;
      const lastCol = m.column + m.columns - 1;
      request({ row: m.row, column: m.column });
      request({ row: m.row, column: lastCol });
      request({ row: lastRow, column: m.column });
      request({ row: lastRow, column: lastCol });
    }
    if (visibleTileIds.has(id)) objects.push(...tile.objects);
  }

  const cells: PaintedCell[] = [];
  const emitted = new Set<number>();
  // Index only visible merge intersections, never an entire merged rectangle.
  for (const row of rows) {
    const across = Array.from(merges.values()).filter(
      (m) => row.index >= m.row && row.index < m.row + m.rows,
    );
    for (const col of columns) {
      const slot = { row: row.index, column: col.index };
      const merge = across.find((m) => contains(m, slot));
      const { row: r, column: c } = merge ?? slot;
      const id = key(r, c);
      if (emitted.has(id)) continue;
      emitted.add(id);
      const cell = values.get(id);
      const baseStyle = styles.get(cell?.styleId ?? 0);
      let style = baseStyle;
      if (merge && baseStyle) {
        const styleAt = (rowIndex: number, colIndex: number) =>
          styles.get(values.get(key(rowIndex, colIndex))?.styleId ?? 0);
        const edgeOf = (st: CellStyle | undefined, edge: string) =>
          st?.borders.find((b) => b.edge === edge);
        const lastRow = merge.row + merge.rows - 1;
        const lastCol = merge.column + merge.columns - 1;
        const topRight = styleAt(merge.row, lastCol);
        const bottomLeft = styleAt(lastRow, merge.column);
        const bottomRight = styleAt(lastRow, lastCol);
        const top = edgeOf(baseStyle, "top");
        const left = edgeOf(baseStyle, "left");
        const right =
          edgeOf(topRight, "right") ??
          edgeOf(bottomRight, "right") ??
          edgeOf(baseStyle, "right");
        const bottom =
          edgeOf(bottomLeft, "bottom") ??
          edgeOf(bottomRight, "bottom") ??
          edgeOf(baseStyle, "bottom");
        const borders = [top, right, bottom, left].filter(
          (b): b is CellStyle["borders"][number] => b !== undefined,
        );
        // Clone rather than mutating shared Tile.styles objects in place.
        style = { ...baseStyle, borders };
      }
      const left = view.columns.offset(c),
        top = view.rows.offset(r);
      cells.push({
        row: r,
        column: c,
        cell,
        style,
        merge,
        top,
        left,
        width: merge ? view.columns.offset(c + merge.columns) - left : col.size,
        height: merge ? view.rows.offset(r + merge.rows) - top : row.size,
      });
    }
  }
  allowTextOverflow(cells, sheet.frozenColumns);
  const missing = Array.from(needed).find(([id]) => !tiles.has(id));
  return {
    viewport: { rows, columns, cells, objects, pending: !!missing },
    needed,
    missing,
  };
}

function allowTextOverflow(cells: PaintedCell[], frozenColumns: number) {
  // Non-wrapped cells may paint through adjacent empty unmerged cells.
  // Keep their hit targets and each cell's authored fill independent.
  let room = 0;
  for (let i = cells.length - 1; i >= 0; i--) {
    const current = cells[i],
      next = cells[i + 1];
    if (
      !next ||
      current.row !== next.row ||
      current.column + 1 !== next.column ||
      next.column === frozenColumns ||
      current.merge ||
      current.style?.borders.some((b) => b.edge === "right")
    )
      room = 0;
    const { cell, style } = current;
    if (
      cell?.kind === "TEXT" &&
      !style?.wrap &&
      room > 0 &&
      (!style || style.horizontal === "LEFT" || style.horizontal === "GENERAL")
    ) {
      current.textWidth = current.width + room;
      current.textOverflow = "right";
    }
    room =
      current.merge ||
      cell?.hasFormula ||
      cell?.display ||
      style?.borders.some((b) => b.edge === "left")
        ? 0
        : room + current.width;
  }

  // Right-aligned values (including default-aligned numbers) may likewise paint
  // leftwards through adjacent empty unmerged cells without crossing borders.
  room = 0;
  for (let i = 0; i < cells.length; i++) {
    const current = cells[i],
      prev = cells[i - 1];
    if (
      !prev ||
      current.row !== prev.row ||
      prev.column + 1 !== current.column ||
      current.column === frozenColumns ||
      current.merge ||
      current.style?.borders.some((b) => b.edge === "left")
    )
      room = 0;
    const { cell, style } = current;
    const rightAligned =
      style?.horizontal === "RIGHT" ||
      ((!style || style.horizontal === "GENERAL") && cell?.kind === "NUMBER");
    if (cell?.display && !style?.wrap && room > 0 && rightAligned) {
      current.textWidth = current.width + room;
      current.textOverflow = "left";
    }
    room =
      current.merge ||
      cell?.hasFormula ||
      cell?.display ||
      style?.borders.some((b) => b.edge === "right")
        ? 0
        : room + current.width;
  }
}
