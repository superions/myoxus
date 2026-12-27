// SPDX-License-Identifier: AGPL-3.0-or-later
import type {
  Address,
  Cell,
  Detail,
  FilterChoices,
  FindQuery,
  FindResult,
  Rectangle,
  Tile,
  WorkbookHost,
  WorkbookInfo,
} from "./contract";
import { WorkbookEditor } from "./edit";
import type { SelectionFormat } from "./format";
import { addressName, contains, parseAddress } from "./geometry";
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
  private refreshing?: AbortController;
  private inspecting?: AbortController;
  private jumping?: AbortController;
  revealVersion = 0;
  addressError: false | "invalid" | "stale" = false;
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

  readonly edit: WorkbookEditor;
  private extent?: Address;
  private formatSnapshot?: { key: string; value: SelectionFormat };
  private invalidated = false;
  stale = false;
  constructor(private readonly host: WorkbookHost) {
    this.edit = new WorkbookEditor(
      this,
      host,
      this.lifetime.signal,
      () => this.notify(),
      async (returnTo) => {
        do {
          this.invalidated = false;
          await this.refresh(undefined, returnTo);
        } while (this.invalidated && !this.lifetime.signal.aborted);
      },
    );
  }
  get viewportWidth() {
    return this.width;
  }
  /** Read a cached tile by key so offscreen selection state never drops on scroll. */
  cachedTile(id: number): Tile | undefined {
    return this.tiles.get(id);
  }
  /** Read/write the last non-partial selectionFormat snapshot for the exact revision, sheet, and selection. */
  readFormatSnapshot(key: string): SelectionFormat | undefined {
    return this.formatSnapshot?.key === key
      ? this.formatSnapshot.value
      : undefined;
  }
  writeFormatSnapshot(key: string, value: SelectionFormat) {
    this.formatSnapshot = { key, value };
  }
  /** A format change retains both corners and the existing scroll anchor. */
  restoreSelection(area: Rectangle) {
    const active = this.view!.active;
    if (!contains(area, active)) return;
    this.extent = {
      row: active.row === area.row ? area.row + area.rows - 1 : area.row,
      column:
        active.column === area.column
          ? area.column + area.columns - 1
          : area.column,
    };
    this.revealVersion++;
    this.paint();
  }
  get selection(): Rectangle {
    const band = this.edit.structure.band;
    if (band)
      return band.axis === "ROWS"
        ? { row: band.at, column: 0, rows: band.count, columns: 16384 }
        : { column: band.at, row: 0, columns: band.count, rows: 1048576 };
    const a = this.view!.active,
      b = this.extent ?? a;
    return {
      row: Math.min(a.row, b.row),
      column: Math.min(a.column, b.column),
      rows: Math.abs(a.row - b.row) + 1,
      columns: Math.abs(a.column - b.column) + 1,
    };
  }
  /** Grow the virtual surface in tile increments, never the workbook. */
  extendViewport(right: boolean, down: boolean) {
    const view = this.view;
    if (!view || view.bounds || this.info?.preview) return;
    const rows = Math.min(1048576, view.rows.count + (down ? ROWS : 0));
    const columns = Math.min(16384, view.columns.count + (right ? COLUMNS : 0));
    if (view.rows.count === rows && view.columns.count === columns) return;
    view.rows.count = rows;
    view.columns.count = columns;
    this.paint();
  }
  selectRange(area: Rectangle) {
    const v = this.view!;
    const last = {
      row: area.row + area.rows - 1,
      column: area.column + area.columns - 1,
    };
    if (v.bounds && (!contains(v.bounds, area) || !contains(v.bounds, last)))
      return;
    v.rows.count = Math.max(v.rows.count, last.row + 1);
    v.columns.count = Math.max(v.columns.count, last.column + 1);
    // Keep the active corner in view after an autoscrolled fill.
    const bottom = v.rows.offset(area.row) < v.top;
    const right = v.columns.offset(area.column) < v.left;
    this.select(
      {
        row: bottom ? last.row : area.row,
        column: right ? last.column : area.column,
      },
      false,
    );
    this.extent = {
      row: bottom ? area.row : last.row,
      column: right ? area.column : last.column,
    };
    this.paint();
  }
  extend(at: Address) {
    if (
      !this.view ||
      this.edit.pending ||
      (this.view.bounds && !contains(this.view.bounds, at))
    )
      return;
    if (this.extent?.row === at.row && this.extent.column === at.column) return;
    this.edit.resetSelection();
    this.extent = { row: at.row, column: at.column };
    this.notify();
  }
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
    this.refreshing?.abort();
    this.reading?.controller.abort();
    this.inspecting?.abort();
    this.jumping?.abort();
    this.listeners.clear();
    this.views.clear();
    this.tiles.clear();
    this.formatSnapshot = undefined;
  }
  private fail(error: unknown) {
    if (this.host.linked) {
      // A detached or denied Page reference may not retain even an unsaved
      // draft, source title or clipboard. A retry creates a new binding.
      this.lifetime.abort();
      this.refreshing?.abort();
      this.info = undefined;
      this.view = undefined;
      this.views.clear();
      this.tiles.clear();
    }
    this.formatSnapshot = undefined;
    if (this.info && (this.edit.draft || this.edit.problem === "uncertain")) {
      this.edit.conflict();
      return;
    }
    this.error = error;
    this.viewport = undefined;
    this.selectedCell = undefined;
    this.detail = undefined;
    this.reading?.controller.abort();
    this.inspecting?.abort();
    this.jumping?.abort();
    this.notify();
  }
  async open(target?: {
    revisionId: string;
    sheetId: string;
    address?: string;
    range?: Rectangle;
  }) {
    this.host.watch?.(
      () => {
        if (this.edit.saving) this.invalidated = true;
        else void this.refresh(target);
      },
      this.lifetime.signal,
      () => {
        if (this.host.linked)
          return this.fail(new Error("MIX_CALC_TABLE_UNAVAILABLE"));
        this.stale = true;
        this.refreshing?.abort();
        this.notify();
      },
    );
    await this.refresh(target);
  }

  private async refresh(
    target?: Parameters<WorkbookSession["open"]>[0],
    returnTo?: string,
  ) {
    if (this.lifetime.signal.aborted) return;
    this.refreshing?.abort();
    const { signal } = (this.refreshing = new AbortController());
    try {
      const info = await this.host.info(signal);
      if (signal.aborted) return;
      const wasStale = this.stale;
      this.stale = false;
      if (!info.actions.includes("INSPECT"))
        throw new Error("MIX_WORKBOOK_UNAVAILABLE");
      const sheets = info.sheets.filter((s) => s.visibility === "VISIBLE");
      if (
        !this.error &&
        info.revisionId === this.info?.revisionId &&
        info.headId === this.info.headId &&
        info.calcTable?.title === this.info.calcTable?.title &&
        info.actions.join() === this.info.actions.join()
      ) {
        if (returnTo) this.showSheet(returnTo);
        if (wasStale) this.notify();
        return;
      }
      if (
        this.edit.problem === "uncertain" ||
        this.edit.problem === "confirm-excel" ||
        this.edit.problem === "confirm-structure"
      ) {
        this.edit.conflict();
        return;
      }
      const hadDraft = !!this.edit.draft;
      const savedExtent = this.extent;
      const previous = this.view;
      const selected = previous
        ? sheets.find((s) => s.id === (returnTo ?? previous.sheet.id))
        : target?.revisionId === info.revisionId
          ? sheets.find((s) => s.id === target.sheetId)
          : undefined;
      const sheet = selected ?? sheets.find((s) => s.active) ?? sheets[0];
      if (!sheet) throw new Error("MIX_WORKBOOK_UNAVAILABLE");
      // Drop all old cells and geometry, retaining only local cursors and scroll.
      for (const [id, old] of this.views) {
        const updated = sheets.find((s) => s.id === id);
        if (!updated) {
          this.views.delete(id);
          continue;
        }
        const next = new SheetView(
          updated,
          info.preview,
          info.calcTable?.selection,
        );
        if (next.bounds && !contains(next.bounds, old.active)) {
          this.views.set(id, next);
          continue;
        }
        next.active = old.active;
        next.rows.count = Math.max(next.rows.count, old.active.row + 1);
        next.columns.count = Math.max(
          next.columns.count,
          old.active.column + 1,
        );
        next.top = old.top;
        next.left = old.left;
        this.views.set(id, next);
      }
      this.view = undefined;
      this.formatSnapshot = undefined;
      this.info = { ...info, sheets };
      this.showSheet(sheet.id);
      const currentView = this.view as SheetView | undefined;
      if (
        previous &&
        savedExtent &&
        currentView &&
        currentView.sheet.id === previous.sheet.id &&
        (!currentView.bounds || contains(currentView.bounds, savedExtent))
      ) {
        this.extent = savedExtent;
        this.notify();
      }
      if (hadDraft) this.edit.conflict();
      if (previous) return;
      if (target && !selected) {
        this.addressError = "stale";
        this.notify();
      } else if (target?.range) {
        await this.jump(target.address ?? addressName(target.range));
        const landed = this.view as SheetView | undefined;
        if (landed?.sheet.id === target.sheetId && !this.addressError)
          this.selectRange(target.range);
      } else if (target?.address) {
        await this.jump(target.address);
      }
    } catch (error) {
      if (!signal.aborted) {
        // A failed authorization refresh invalidates all prior cell data.
        // Keep only the local text available while access is retried.
        if (!this.host.linked && this.edit.draft && !this.edit.saving)
          this.edit.retain();
        this.info = undefined;
        this.view = undefined;
        this.views.clear();
        this.tiles.clear();
        this.formatSnapshot = undefined;
        this.edit.formula.reset();
        this.fail(error);
      }
    }
  }
  switchSheet(id: string) {
    if (this.edit.pending) {
      if (!this.edit.formula.interactive) return this.edit.refuse();
      this.edit.draft!.field = "formula";
      this.edit.formula.focusVersion++;
    }
    this.showSheet(id);
  }
  private showSheet(id: string) {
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
    this.formatSnapshot = undefined;
    this.edit.resetSelection();
    this.extent = undefined;
    this.selectedCell = undefined;
    this.detail = undefined;
    this.error = undefined;
    this.view =
      this.views.get(id) ??
      new SheetView(sheet, this.info?.preview, this.info?.calcTable?.selection);
    this.views.set(id, this.view);
    this.paint();
  }
  /** Keep completion overlays on the opposite side of the visible grid. */
  get activeOnRight() {
    const v = this.view;
    if (!v) return false;
    const column = v.active.column;
    const x =
      v.columns.offset(column) - (column < v.sheet.frozenColumns ? 0 : v.left);
    return x + v.columns.sizeAt(column) / 2 > this.width / 2;
  }
  layout(left: number, top: number, width: number, height: number) {
    const v = this.view;
    if (!v || this.error || this.lifetime.signal.aborted) return;
    // A hint row or expanded formula bar can cover the bottom of the
    // old viewport. Preserve a visible origin without chasing the caret
    // when the user has deliberately scrolled to other cells.
    const origin = this.edit.draft?.origin;
    if (
      origin?.sheetId === v.sheet.id &&
      height > 0 &&
      height < this.height &&
      top === v.top
    ) {
      const bottom = v.rows.offset(origin.row + 1) - top;
      if (
        bottom <= this.height &&
        bottom > height &&
        origin.row >= v.sheet.frozenRows
      ) {
        top = v.rows.reveal(origin.row, top, height, v.sheet.frozenRows);
        this.revealVersion++;
      }
    }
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
    // Tile keys stay aligned to the source sheet. Never request a cell
    // beyond the authorized intersection, including the first partial tile.
    const startRow = Math.max(view.rows.first, row);
    const startColumn = Math.max(view.columns.first, column);
    const tile = await this.host.range(
      this.position({ row: startRow, column: startColumn }),
      view.bounds ? Math.min(row + ROWS, view.rows.count) - startRow : ROWS,
      view.bounds
        ? Math.min(column + COLUMNS, view.columns.count) - startColumn
        : COLUMNS,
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
    // Keep the active selection's tile(s) pinned in cache so scrolling far away
    // never drops toolbar formatting state back to unknown.
    const activeTile = tileKey(view.active);
    const extentTile = this.extent ? tileKey(this.extent) : undefined;
    for (const cached of this.tiles.keys()) {
      if (this.tiles.size <= 16) break;
      if (
        cached !== id &&
        cached !== activeTile &&
        cached !== extentTile &&
        !needed?.has(cached)
      )
        this.tiles.delete(cached);
    }
    return tile;
  }

  // Fetch exact metrics before scrolling to a distant A1 reference. Never walk
  // the intervening tiles, and never resolve a hidden cell to a visible neighbor.
  async jump(text: string) {
    if (this.edit.pending) return this.edit.refuse();
    await this.locate(text);
  }
  async find(
    query: FindQuery,
    signal: AbortSignal,
  ): Promise<FindResult | undefined> {
    if (
      !this.host.find ||
      !this.info ||
      this.error ||
      this.lifetime.signal.aborted
    )
      return undefined;
    return this.host.find(this.info.revisionId, query, signal);
  }
  async filterChoices(
    column: number,
    signal: AbortSignal,
  ): Promise<FilterChoices | undefined> {
    if (
      !this.host.filterChoices ||
      !this.info ||
      !this.view ||
      this.error ||
      this.lifetime.signal.aborted
    )
      return undefined;
    return this.host.filterChoices(
      this.info.revisionId,
      this.view.sheet.id,
      column,
      signal,
    );
  }
  /** An acknowledged structural edit can move either viewport boundary.
   * Resolve the cursor with current metrics before handing input back. */
  async revealCommitted(beforeAdd?: readonly string[]) {
    if (beforeAdd) {
      const added = this.info?.sheets.find((s) => !beforeAdd.includes(s.id));
      if (added) this.showSheet(added.id);
    }
    if (this.view) await this.locate(addressName(this.view.active));
  }
  private async locate(text: string) {
    const v = this.view;
    if (!v || this.error || this.lifetime.signal.aborted) return;
    this.jumping?.abort();
    const at = parseAddress(text);
    if (
      !at ||
      (v.bounds && !contains(v.bounds, at)) ||
      (this.info?.preview &&
        (at.row >= v.rows.count || at.column >= v.columns.count))
    ) {
      this.addressError = "invalid";
      this.notify();
      return;
    }
    this.addressError = false;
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
        this.addressError = "invalid";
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

  reveal(at: Address, merge?: Rectangle) {
    const v = this.view!;
    if (v.bounds && !contains(v.bounds, at)) return;
    if (!this.info?.preview && !v.bounds) {
      v.rows.count = Math.max(v.rows.count, at.row + 1);
      v.columns.count = Math.max(v.columns.count, at.column + 1);
    }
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
    this.edit.chooseTarget();
    this.paint();
  }

  select(at: Address, notify = true) {
    const v = this.view;
    const cell = this.viewport?.cells.find(
      (c) => c.row === at.row && c.column === at.column,
    );
    if (
      !v ||
      this.lifetime.signal.aborted ||
      (v.bounds && !contains(v.bounds, at))
    )
      return;
    this.addressError = false;
    this.extent = undefined;
    this.edit.resetSelection();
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
    this.edit.inspected();
    if (
      !(cell?.hasFormula || cell?.spill) ||
      !this.host.formula ||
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
        this.edit.inspected();
        this.notify();
      })
      .catch((error) => {
        if (!signal.aborted) this.fail(error);
      });
  }
  move(row: number, column: number, extend = false) {
    const v = this.view!;
    const origin = extend && this.extent ? this.extent : v.active;
    const current = this.viewport?.cells.find(
      (c) => c.row === origin.row && c.column === origin.column,
    );
    let nextRow = origin.row + (row > 0 ? (current?.merge?.rows ?? 1) : row);
    let nextColumn =
      origin.column + (column > 0 ? (current?.merge?.columns ?? 1) : column);
    // Include a neighbor just outside the rendered window. Zero-sized
    // lines share a pixel boundary and must not trap keyboard navigation.
    if (row > 0) nextRow = v.rows.at(v.rows.offset(nextRow));
    if (column > 0) nextColumn = v.columns.at(v.columns.offset(nextColumn));
    if (row < 0 && nextRow >= 0)
      nextRow = v.rows.at(v.rows.offset(nextRow + 1) - 0.01);
    if (column < 0 && nextColumn >= 0)
      nextColumn = v.columns.at(v.columns.offset(nextColumn + 1) - 0.01);
    if (
      nextRow < v.rows.first ||
      nextColumn < v.columns.first ||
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
    if (extend) this.extend(next ?? target);
    else this.reveal(next ?? target, next?.merge);
  }
}
