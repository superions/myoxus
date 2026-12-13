// SPDX-License-Identifier: AGPL-3.0-or-later
/** Coordinates are zero based. Offsets and sizes are sheet pixels, independent of UI density. */
export interface Address {
  row: number;
  column: number;
}
export interface Position extends Address {
  sheetId: string;
  revisionId: string;
}
export interface Sheet {
  id: string;
  name: string;
  active: boolean;
  visibility: "VISIBLE" | "HIDDEN" | "VERY_HIDDEN";
  rowCount: number;
  columnCount: number;
  defaultRowHeight: number;
  defaultColumnWidth: number;
  frozenRows: number;
  frozenColumns: number;
  gridlines: boolean;
  protected: boolean;
  objectCount: number;
}
export interface WorkbookInfo {
  revisionId: string;
  headId: string;
  signed: boolean;
  sheets: readonly Sheet[];
  actions: readonly ("INSPECT" | "INSPECT_FORMULA" | "DOWNLOAD")[];
  calculation: "IMPORTED";
  unsupportedFeatures: boolean;
}
export interface Line {
  index: number;
  offset: number;
  size: number;
}
export interface Cell extends Address {
  display: string;
  styleId: number;
  hasFormula: boolean;
  spill: boolean;
  preservedOnly: boolean;
  result: "IMPORTED" | "MISSING" | "LITERAL";
  kind: "TEXT" | "NUMBER" | "BOOLEAN" | "ERROR" | "EMPTY";
  number: number | null;
  text: string | null;
  boolean: boolean | null;
  error: string | null;
}
export interface CellStyle {
  id: number;
  font: string | null;
  fontSize: number | null;
  foreground: string | null;
  background: string | null;
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
  wrap: boolean;
  horizontal:
    | "GENERAL"
    | "LEFT"
    | "RIGHT"
    | "CENTER"
    | "CENTER_ACROSS"
    | "DISTRIBUTED"
    | "FILL"
    | "JUSTIFY";
  vertical: "TOP" | "BOTTOM" | "CENTER" | "DISTRIBUTED" | "JUSTIFY";
  format: string;
  borders: readonly {
    edge: string;
    color: string | null;
    width: number;
    pattern: string;
  }[];
}
export interface Rectangle extends Address {
  rows: number;
  columns: number;
}
export interface Drawing extends Address {
  kind: "CHART" | "IMAGE" | "SLICER" | "SHAPE" | "CONTROL";
  dx: number;
  dy: number;
  width: number;
  height: number;
}
export interface Tile {
  revisionId: string;
  sheetId: string;
  rows: readonly Line[];
  columns: readonly Line[];
  cells: readonly Cell[];
  styles: readonly CellStyle[];
  merges: readonly Rectangle[];
  objects: readonly Drawing[];
}
export interface Detail {
  revisionId: string;
  sheetId: string;
  cell: Cell;
  formula: string | null;
  hidden: boolean;
  anchor: string | null;
}
/** Hosts supply live authorization and committed projections. No local evaluation or Page store. */
export interface WorkbookHost {
  info(signal: AbortSignal): Promise<WorkbookInfo>;
  range(
    position: Position,
    rows: number,
    columns: number,
    signal: AbortSignal,
  ): Promise<Tile>;
  formula(position: Position, signal: AbortSignal): Promise<Detail>;
}
