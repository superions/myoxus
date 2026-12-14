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
  formatCells?: boolean;
  resizeRows?: boolean;
  resizeColumns?: boolean;
  objectCount: number;
  findings?: readonly {
    kind:
      | "PRESERVED_MISSING"
      | "PRESERVED_CACHED"
      | "CACHED"
      | "MISSING"
      | "DRAWING";
    count: number;
    address: string;
  }[];
}
export interface WorkbookFunction {
  canonical: string;
  name: string;
  arguments: string;
}
export interface Assistance {
  prefix: string | null;
  function: string | null;
  canPick: boolean;
  argument: number;
  references: readonly (Rectangle & { sheetId: string; label: string })[];
  proposal: string | null;
}
export type CalcSelection = Rectangle & {
  sheetId: string;
  name: string | null;
  scope: string | null;
  tableId: number | null;
};
export interface WorkbookInfo {
  calcTable?: { title: string; selection: CalcSelection } | null;
  language?: { separator: string; functions: readonly WorkbookFunction[] };
  /** A display-only attachment projection ends at its published dimensions. */
  preview?: boolean;
  revisionId: string;
  headId: string;
  signed: boolean;
  structureProtected?: boolean;
  sheets: readonly Sheet[];
  actions: readonly (
    "INSPECT" | "INSPECT_FORMULA" | "DOWNLOAD" | "EDIT" | "UNDO" | "REDO"
  )[];
  calculation: "IMPORTED" | "UPDATED" | "PENDING" | "REQUIRES_EXCEL";
  unsupportedFeatures: boolean;
}
export interface Line {
  index: number;
  offset: number;
  size: number;
}
export interface Cell extends Address {
  /** Re-encoded server thumbnail. Never a URL supplied by the file. */
  thumbnailWebp?: string;
  display: string;
  entry?: string | null;
  styleId: number;
  hasFormula: boolean;
  spill: boolean;
  preservedOnly: boolean;
  result:
    | "IMPORTED"
    | "MISSING"
    | "LITERAL"
    | "CURRENT"
    | "PENDING"
    | "REQUIRES_EXCEL";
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
  preset?: NumberPreset | null;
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
export type PasteCell =
  | { entry: string }
  | { text: string }
  | { number: number }
  | { boolean: boolean }
  | { formula: string }
  | { clear: true };
export interface ClipboardCell {
  cell: Cell;
  /** Canonical formula, available only when the server permits translation. */
  formula: string | null;
  date: boolean;
}
export type Target = Rectangle & { sheetId: string };
export type SheetAxis = "ROWS" | "COLUMNS";
export interface LineTarget {
  sheetId: string;
  axis: SheetAxis;
  at: number;
}
type Lines = LineTarget & { count: number };
type NamedSheet = { sheetId: string; name: string };
export type StructureChange =
  | { insert: Lines }
  | { delete: Lines }
  | { addSheet: NamedSheet }
  | { renameSheet: NamedSheet }
  | { moveSheet: { sheetId: string; to: string } }
  | { deleteSheet: string };
export interface StructureImpact {
  confirmation: string;
  sheets: readonly string[];
  references: readonly string[];
  formulas: number;
  affectedResults: number;
  names: number;
  broken: number;
  deletedCells: number;
  deletedAnchors: number;
}
export type LayoutOperation =
  | { structure: { change: StructureChange; confirmation?: string } }
  | { resize: LineTarget & { pixels: number } };
export type NumberPreset =
  "GENERAL" | "NUMBER" | "PERCENTAGE" | "DATE" | "EURO" | "DOLLAR" | "POUND";
export type StyleChange =
  | { number: NumberPreset }
  | { horizontal: CellStyle["horizontal"] }
  | { bold: boolean }
  | { italic: boolean }
  | { underline: boolean };
export type WorkbookOperation =
  | { format: { target: Target; change: StyleChange } }
  | LayoutOperation
  | { set: { target: Target; value: { entry: string } } }
  | { clear: Target }
  | { paste: { target: Target; cells: PasteCell[]; origin?: Address } }
  | { fill: { target: Target; source: Target } }
  | { action: "UNDO" | "REDO" | "RECALCULATE" };
export interface WorkbookWrite {
  baseRevision: string;
  operationId: string;
  acceptExcelCalculation: boolean;
  command: WorkbookOperation;
}
export interface WorkbookReply {
  revisionId: string | null;
  blocked: string | null;
  confirmExcel: number;
  confirmStructure?: StructureImpact | null;
}
/** Hosts supply live authorization and committed projections. No local evaluation or Page store. */
export interface WorkbookHost {
  /** A live Page link loses its whole lease on a failed authorization. */
  linked?: boolean;
  writer?: {
    newId(): string;
    execute(
      request: WorkbookWrite,
      signal: AbortSignal,
    ): Promise<WorkbookReply>;
  };
  watch?(
    invalidate: () => void,
    signal: AbortSignal,
    offline: () => void,
  ): void;
  info(signal: AbortSignal): Promise<WorkbookInfo>;
  range(
    position: Position,
    rows: number,
    columns: number,
    signal: AbortSignal,
  ): Promise<Tile>;
  clipboard?(
    position: Position,
    rows: number,
    columns: number,
    signal: AbortSignal,
  ): Promise<readonly ClipboardCell[]>;
  assist?(
    position: Position,
    text: string,
    caret: number,
    sumRows: number | undefined,
    signal: AbortSignal,
  ): Promise<Assistance>;
  formula?(position: Position, signal: AbortSignal): Promise<Detail>;
}
