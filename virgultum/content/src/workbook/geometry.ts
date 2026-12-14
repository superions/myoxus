// SPDX-License-Identifier: AGPL-3.0-or-later
import type { Address, Line, Rectangle } from "./contract";

export function columnName(index: number) {
  let result = "";
  for (let n = index + 1; n > 0; n = Math.floor((n - 1) / 26))
    result = String.fromCharCode(65 + ((n - 1) % 26)) + result;
  return result;
}
export const addressName = ({ row, column }: Address) =>
  columnName(column) + (row + 1);
export function parseAddress(text: string): Address | undefined {
  const match = /^\$?([A-Z]{1,3})\$?([1-9]\d{0,6})$/.exec(
    text.trim().toUpperCase(),
  );
  if (!match) return;
  let column = 0;
  for (const letter of match[1])
    column = column * 26 + letter.charCodeAt(0) - 64;
  const row = Number(match[2]);
  if (row <= 1048576 && column <= 16384)
    return { row: row - 1, column: column - 1 };
  return undefined;
}
export const contains = (r: Rectangle, a: Address) =>
  a.row >= r.row &&
  a.row < r.row + r.rows &&
  a.column >= r.column &&
  a.column < r.column + r.columns;

/** Sparse metric index. Interpolate unknown spans between server offsets.
 * Never allocate an array proportional to a sheet's used extent. */
export class Axis {
  private scale = 1;
  // Share spare Page width proportionally. Wide ranges retain their sheet
  // widths and scroll horizontally. No workbook dimension is changed.
  fit(width: number) {
    const natural = this.absolute(this.count) - this.absolute(this.first);
    this.scale = natural > 0 ? Math.max(1, width / natural) : 1;
  }
  private readonly measured = new Map<number, Line>();
  private sorted: Line[] = [];
  constructor(
    public count: number,
    private readonly size: number,
    readonly first = 0,
  ) {}
  measure(lines: readonly Line[]) {
    let changed = false;
    for (const line of lines) {
      if (this.measured.has(line.index)) continue;
      // Preserve the leading pane and a bounded set of recent metric samples.
      if (this.measured.size >= 4096) {
        for (const index of this.measured.keys()) {
          if (index >= 256) {
            this.measured.delete(index);
            break;
          }
        }
      }
      this.measured.set(line.index, line);
      changed = true;
    }
    if (changed)
      this.sorted = Array.from(this.measured.values()).sort(
        (a, b) => a.index - b.index,
      );
  }
  // Keep addresses absolute, but expose a local pixel coordinate system
  // for embedded ranges. Frozen panes before the origin occupy no space.
  offset(index: number): number {
    if (index <= this.first) return 0;
    const px =
      this.absolute(index) - (this.first ? this.absolute(this.first) : 0);
    return this.scale === 1 ? px : Math.round(px * this.scale);
  }
  private absolute(index: number): number {
    const exact = this.measured.get(index);
    if (exact) return exact.offset;
    let lo = 0,
      hi = this.sorted.length;
    while (lo < hi) {
      const middle = (lo + hi) >>> 1;
      if (this.sorted[middle].index < index) lo = middle + 1;
      else hi = middle;
    }
    const prev = this.sorted[lo - 1],
      next = this.sorted[lo];
    const base = prev ? prev.offset + prev.size : 0,
      start = prev ? prev.index + 1 : 0;
    return (
      base +
      (index - start) *
        (next ? (next.offset - base) / (next.index - start) : this.size)
    );
  }
  get length() {
    return this.offset(this.count);
  }
  at(pixel: number) {
    let lo = this.first,
      hi = this.count - 1;
    while (lo < hi) {
      const middle = (lo + hi + 1) >>> 1;
      if (this.offset(middle) <= pixel) lo = middle;
      else hi = middle - 1;
    }
    return lo;
  }
  sizeAt(index: number) {
    if (this.scale === 1) {
      const size = this.measured.get(index)?.size;
      if (size !== undefined) return size;
    }
    return this.offset(index + 1) - this.offset(index);
  }
  window(scroll: number, space: number, limit: number, frozen: number) {
    const fixed = this.offset(frozen);
    const start = this.visible(0, Math.min(space, fixed), limit);
    const rest = this.visible(
      scroll + fixed,
      space - fixed,
      limit - start.length,
    );
    return [...start, ...rest];
  }
  reveal(
    index: number,
    scroll: number,
    space: number,
    frozen: number,
    span = 1,
  ) {
    if (index < frozen) return scroll;
    const edge = this.offset(frozen),
      start = this.offset(index);
    return Math.max(
      0,
      Math.min(
        start - edge,
        Math.max(scroll, this.offset(index + span) - space + 1),
      ),
    );
  }
  private visible(start: number, space: number, limit: number) {
    if (space <= 0) return [];
    const result: Line[] = [];
    for (let i = this.at(start); i < this.count && result.length < limit;) {
      const offset = this.offset(i);
      if (offset >= start + space) break;
      const size = this.sizeAt(i);
      if (size > 0) result.push({ index: i, offset, size });
      i = size > 0 ? i + 1 : Math.max(i + 1, this.at(offset));
    }
    return result;
  }
}
