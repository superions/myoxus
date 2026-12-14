// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type { CellStyle } from "./contract";
import { contains } from "./geometry";
import type { WorkbookSession } from "./session";

/** Never infer uniform formatting from just the first cell or a clipped
 * viewport. Unknown and genuinely mixed states have different meanings. */
export function selectionFormat(session: WorkbookSession) {
  const { viewport, view, selection, edit } = session;
  const count = selection.rows * selection.columns;
  const cells =
    viewport?.cells.filter((cell) => contains(selection, cell)) ?? [];
  const partial = viewport?.pending || cells.length !== count;
  const uniform = <T>(read: (s: CellStyle | undefined) => T) => {
    const value = read(cells[0]?.style);
    if (cells.some((c) => read(c.style) !== value)) return "mixed" as const;
    return partial ? undefined : value;
  };
  // An authored custom Excel format can itself be the word "mixed".
  const uniformCode = uniform((s) => s?.format === cells[0]?.style?.format);
  const merged =
    viewport?.cells.some(
      (cell) =>
        cell.merge &&
        cell.merge.row < selection.row + selection.rows &&
        cell.merge.row + cell.merge.rows > selection.row &&
        cell.merge.column < selection.column + selection.columns &&
        cell.merge.column + cell.merge.columns > selection.column,
    ) ?? false;
  return {
    disabled:
      view?.sheet.formatCells === false
        ? "protected"
        : edit.structure.band || count > 16384
          ? "format-range"
          : undefined,
    number:
      uniformCode === "mixed" || uniformCode === undefined
        ? uniformCode
        : cells[0]?.style
          ? (cells[0].style.preset ?? "custom")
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
    canMerge: count > 1,
  } as const;
}
