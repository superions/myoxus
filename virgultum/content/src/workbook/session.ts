// SPDX-License-Identifier: AGPL-3.0-or-later
import type {
  Address,
  Cell,
  Detail,
  Rectangle,
  Tile,
  WorkbookHost,
  WorkbookInfo,
} from "./contract";
import { contains, parseAddress } from "./geometry";
import {
  type Viewport,
  SheetView,
  project,
  ROWS,
  COLUMNS,
  tileKey,
} from "./projection";
export type { PaintedCell, Viewport } from "./projection";

/** View-local sheet cursors, committed tiles and request lifetimes. Switching
 * sheets or losing the mount must invalidate even an uncooperative transport. */
export class WorkbookSession {
  private readonly views = new Map<string, SheetView>();
  private readonly tiles = new Map<number, Tile>();
  private readonly lifetime = new AbortController();
  private readonly listeners = new Set<() => void>();
  private version = 0;
  private reading?: { id: number; controller: AbortController };
  private inspecting?: AbortController;
  private jumping?: AbortController;
  revealVersion = 0;
  addressError = false;
  clearAddressError() {
    if (this.addressError) {
      this.addressError = false;
      this.notify();
    }
  }
  private width = 0;
  private height = 0;
  info?: WorkbookInfo;
  view?: SheetView;
  viewport?: Viewport;
  selectedCell?: Cell;
  detail?: Detail;
  error?: unknown;

  constructor(private readonly host: WorkbookHost) {}
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  snapshot = () => this.version;
  private notify() {
    this.version++;
    this.listeners.forEach((listener) => listener());
  }
  dispose() {
    this.lifetime.abort();
    this.reading?.controller.abort();
    this.inspecting?.abort();
    this.jumping?.abort();
    this.listeners.clear();
    this.views.clear();
    this.tiles.clear();
  }
  private fail(error: unknown) {
    this.error = error;
    this.viewport = undefined;
    this.selectedCell = undefined;
    this.detail = undefined;
    this.reading?.controller.abort();
    this.inspecting?.abort();
    this.jumping?.abort();
    this.notify();
  }
  async open() {
    const { signal } = this.lifetime;
    try {
      const info = await this.host.info(signal);
      if (signal.aborted) return;
      const sheets = info.sheets.filter((s) => s.visibility === "VISIBLE");
      const sheet = sheets.find((s) => s.active) ?? sheets[0];
      if (!sheet || !info.actions.includes("INSPECT"))
        throw new Error("MIX_WORKBOOK_UNAVAILABLE");
      this.info = { ...info, sheets };
      this.switchSheet(sheet.id);
    } catch (error) {
      if (!signal.aborted) this.fail(error);
    }
  }
  switchSheet(id: string) {
    const sheet = this.info?.sheets.find((s) => s.id === id);
    if (!sheet || this.view?.sheet.id === id || this.lifetime.signal.aborted)
      return;
    this.reading?.controller.abort();
    this.reading = undefined;
    this.inspecting?.abort();
    this.jumping?.abort();
    this.inspecting = undefined;
    this.jumping = undefined;
    this.addressError = false;
    this.tiles.clear();
    this.selectedCell = undefined;
    this.detail = undefined;
    this.error = undefined;
    this.view = this.views.get(id) ?? new SheetView(sheet);
    this.views.set(id, this.view);
    this.paint();
  }
  layout(left: number, top: number, width: number, height: number) {
    const v = this.view;
    if (!v || this.error || this.lifetime.signal.aborted) return;
    this.width = width;
    this.height = height;
    if (v.left !== left || v.top !== top) this.jumping?.abort();
    v.left = left;
    v.top = top;
    this.paint();
  }
  private paint() {
    const v = this.view!;
    const { viewport, needed, missing } = project(
      v,
      this.width,
      this.height,
      this.tiles,
    );
    if (needed.size > 48) {
      this.fail(new Error("MIX_WORKBOOK_VIEW_LIMIT"));
      return;
    }
    const { cells } = viewport;
    this.viewport = viewport;
    if (
      this.reading &&
      !needed.has(this.reading.id) &&
      this.reading.id !== tileKey(v.active)
    ) {
      this.reading.controller.abort();
      this.reading = undefined;
    }
    if (missing && !this.reading) void this.load(...missing, needed);
    if (!missing && cells.length && !this.inspecting && !this.detail) {
      const active = cells.find(
        (c) => c.row === v.active.row && c.column === v.active.column,
      );
      if (active) this.inspect(active.cell);
      else if (cells.some((c) => c.merge && contains(c.merge, v.active))) {
        this.select(cells.find((c) => c.merge && contains(c.merge, v.active))!);
      } else if (
        v.top === 0 &&
        v.left === 0 &&
        v.active.row === 0 &&
        v.active.column === 0
      )
        this.select(cells[0]);
      else if (!this.selectedCell && !this.reading) {
        const id = tileKey(v.active);
        const tile = this.tiles.get(id);
        if (tile)
          this.inspect(
            tile.cells.find(
              (c) => c.row === v.active.row && c.column === v.active.column,
            ),
          );
        else void this.load(id, v.active, needed);
      }
    }
    this.notify();
  }
  private position(a: Address) {
    return {
      row: a.row,
      column: a.column,
      sheetId: this.view!.sheet.id,
      revisionId: this.info!.revisionId,
    };
  }
  private async load(id: number, at: Address, needed: Map<number, Address>) {
    const controller = new AbortController();
    const { signal } = controller;
    this.reading = { id, controller };
    try {
      await this.fetchTile(at, signal, needed);
      if (signal.aborted) return;
      this.reading = undefined;
      this.paint();
    } catch (error) {
      if (!signal.aborted) this.fail(error);
    }
  }
  private async fetchTile(
    at: Address,
    signal: AbortSignal,
    needed?: ReadonlyMap<number, Address>,
  ) {
    const id = tileKey(at);
    const cached = this.tiles.get(id);
    if (cached) return cached;
    const view = this.view!;
    const row = at.row - (at.row % ROWS),
      column = at.column - (at.column % COLUMNS);
    const tile = await this.host.range(
      this.position({ row, column }),
      ROWS,
      COLUMNS,
      signal,
    );
    signal.throwIfAborted();
    if (
      tile.sheetId !== view.sheet.id ||
      tile.revisionId !== this.info!.revisionId
    )
      throw new Error("MIX_WORKBOOK_HEAD_CHANGED");
    view.rows.measure(tile.rows);
    view.columns.measure(tile.columns);
    this.tiles.set(id, tile);
    for (const cached of this.tiles.keys()) {
      if (this.tiles.size <= 16) break;
      if (cached !== id && !needed?.has(cached)) this.tiles.delete(cached);
    }
    return tile;
  }

  // Fetch exact metrics before scrolling to a distant A1 reference. Never walk
  // the intervening tiles, and never resolve a hidden cell to a visible neighbor.
  async jump(text: string) {
    const v = this.view;
    if (!v || this.error || this.lifetime.signal.aborted) return;
    this.jumping?.abort();
    const at = parseAddress(text);
    this.addressError = !at;
    if (!at) {
      this.notify();
      return;
    }
    const controller = new AbortController();
    this.jumping = controller;
    const { signal } = controller;
    try {
      const tile = await this.fetchTile(at, signal);
      if (signal.aborted) return;
      const merge = tile.merges.find((m) => contains(m, at));
      const origin = merge ?? at;
      if (tileKey(origin) !== tileKey(at)) await this.fetchTile(origin, signal);
      if (signal.aborted) return;
      if (
        v.rows.sizeAt(at.row) <= 0 ||
        v.columns.sizeAt(at.column) <= 0 ||
        v.rows.sizeAt(origin.row) <= 0 ||
        v.columns.sizeAt(origin.column) <= 0
      ) {
        this.addressError = true;
        this.notify();
        return;
      }
      v.rows.count = Math.max(v.rows.count, at.row + 1);
      v.columns.count = Math.max(v.columns.count, at.column + 1);
      if (origin.row < v.sheet.frozenRows) v.top = 0;
      if (origin.column < v.sheet.frozenColumns) v.left = 0;
      this.reveal(origin, merge);
    } catch (error) {
      if (!signal.aborted) this.fail(error);
    } finally {
      if (this.jumping === controller) this.jumping = undefined;
    }
  }

  private reveal(at: Address, merge?: Rectangle) {
    const v = this.view!;
    v.top = v.rows.reveal(
      at.row,
      v.top,
      this.height,
      v.sheet.frozenRows,
      merge?.rows,
    );
    v.left = v.columns.reveal(
      at.column,
      v.left,
      this.width,
      v.sheet.frozenColumns,
      merge?.columns,
    );
    this.revealVersion++;
    this.select(at, false);
    this.paint();
  }

  select(at: Address, notify = true) {
    const v = this.view;
    const cell = this.viewport?.cells.find(
      (c) => c.row === at.row && c.column === at.column,
    );
    if (!v || this.lifetime.signal.aborted) return;
    this.addressError = false;
    v.active = { row: at.row, column: at.column };
    this.inspecting?.abort();
    this.jumping?.abort();
    this.inspecting = undefined;
    this.selectedCell = undefined;
    this.detail = undefined;
    if (cell) this.inspect(cell.cell);
    if (notify) this.notify();
  }
  private inspect(cell?: Cell) {
    this.selectedCell = cell;
    if (
      !(cell?.hasFormula || cell?.spill) ||
      !this.info?.actions.includes("INSPECT_FORMULA")
    )
      return;
    const controller = new AbortController();
    this.inspecting = controller;
    const { signal } = controller;
    void this.host
      .formula(this.position(cell), signal)
      .then((detail) => {
        if (signal.aborted) return;
        this.detail = detail;
        this.notify();
      })
      .catch((error) => {
        if (!signal.aborted) this.fail(error);
      });
  }
  move(row: number, column: number) {
    const v = this.view!;
    const current = this.viewport?.cells.find(
      (c) => c.row === v.active.row && c.column === v.active.column,
    );
    let nextRow = v.active.row + (row > 0 ? (current?.merge?.rows ?? 1) : row);
    let nextColumn =
      v.active.column + (column > 0 ? (current?.merge?.columns ?? 1) : column);
    // Include a neighbor just outside the rendered window. Zero-sized
    // lines share a pixel boundary and must not trap keyboard navigation.
    if (row > 0) nextRow = v.rows.at(v.rows.offset(nextRow));
    if (column > 0) nextColumn = v.columns.at(v.columns.offset(nextColumn));
    if (row < 0 && nextRow >= 0)
      nextRow = v.rows.at(v.rows.offset(nextRow + 1) - 0.01);
    if (column < 0 && nextColumn >= 0)
      nextColumn = v.columns.at(v.columns.offset(nextColumn + 1) - 0.01);
    if (
      nextRow < 0 ||
      nextColumn < 0 ||
      nextRow >= v.rows.count ||
      nextColumn >= v.columns.count
    )
      return;
    const target = { row: nextRow, column: nextColumn };
    const next = this.viewport?.cells.find((c) =>
      c.merge
        ? contains(c.merge, target)
        : c.row === nextRow && c.column === nextColumn,
    );
    if (v.rows.sizeAt(nextRow) <= 0 || v.columns.sizeAt(nextColumn) <= 0)
      return;
    this.reveal(next ?? target, next?.merge);
  }
}
