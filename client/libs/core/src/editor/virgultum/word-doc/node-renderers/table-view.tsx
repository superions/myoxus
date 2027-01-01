// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocMarkupViewMode } from "@myoxus/core/modules/word-doc/api";
import { useI18n } from "@myoxus/i18n";
import {
  CELL_STORY_PREFIX,
  getWordDocStories,
  listOrderedStoryBlocks,
  rgbToHex,
  type WordDocSelection,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import {
  insertTableRow,
  readTableSnapshot,
  resolveVerticalMergeExtent,
  setColumnWidth,
  setRowProps,
  setTableProps,
  type WordDocBorder,
  type WordDocCellRange,
  type WordDocTableCell,
  type WordDocTableRow,
  type WordDocTableSnapshot,
} from "@virgultum/content/word-doc/table-ops";
import {
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type * as Y from "yjs";

import {
  getSelectedRevisionId,
  subscribeSelectedRevisionId,
} from "../story-decorations/revisions";
import type { WordDocTableViewProps } from "./index";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

const PX_TO_PT = 72 / 96;
const MIN_COL_WIDTH_PT = 24;
const MAX_COL_WIDTH_PT = 1200;
const MIN_ROW_HEIGHT_PT = 16;
const MAX_ROW_HEIGHT_PT = 800;
const KEYBOARD_RESIZE_STEP_PT = 6;
const DEFAULT_CELL_PADDING_PT: readonly [number, number, number, number] = [
  3, 5, 3, 5,
];
const BORDERLESS_GRIDLINE_CSS =
  "thin dotted color-mix(in srgb, var(--mantine-color-gray-4) 55%, transparent)";

export interface ActiveWordTableContext {
  readonly parentStoryId: string;
  readonly tableBlockId: string;
  readonly snapshot: WordDocTableSnapshot;
  readonly anchorCell: WordDocTableCell;
  readonly anchorRow: WordDocTableRow;
  readonly anchorRowIndex: number;
  readonly anchorRowSpan: number;
  readonly selectedRange: WordDocCellRange;
  readonly selectedRowIds: readonly string[];
  readonly selectedCells: readonly WordDocTableCell[];
  readonly isMultiCell: boolean;
}

interface GridRectBounds {
  readonly minR: number;
  readonly maxR: number;
  readonly minC: number;
  readonly maxC: number;
}

export function isTableRowDeleted(row: WordDocTableRow): boolean {
  return typeof row.props?.del === "string" && row.props.del.length > 0;
}

function escapeAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(value);
  }
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}

function readWordZoom(el: Element | null): number {
  if (!el || typeof window === "undefined") return 1;
  const raw = window
    .getComputedStyle(el)
    .getPropertyValue("--word-zoom")
    .trim();
  const parsed = Number.parseFloat(raw);
  return Number.isFinite(parsed) && parsed >= 0.25 && parsed <= 4 ? parsed : 1;
}

function isTableBorderDrawn(
  border: WordDocBorder | null | undefined,
): border is WordDocBorder {
  if (!border) return false;
  if (border.style === "none") return false;
  if (border.width !== undefined) {
    if (!Number.isFinite(border.width) || border.width < 0) return false;
  }
  return true;
}

/**
 * Sync `table.props.width` to the live `sum(gridCols)` (and clear `widthPct` on
 * explicit point-width edits) inside the active transaction so Print Preview
 * and `.docx` export match the Edit Canvas column widths identically.
 */
export function syncTablePropsWidthToGrid(
  session: WordDocSession,
  parentStoryId: string,
  tableBlockId: string,
): void {
  const updated = readTableSnapshot(session.ydoc, parentStoryId, tableBlockId);
  if (!updated || updated.gridCols.length === 0) return;
  const props = updated.props;
  const hasWidth = props?.width !== undefined && props?.width !== null;
  const hasWidthPct = props?.widthPct !== undefined && props?.widthPct !== null;
  if (!hasWidth && !hasWidthPct) return;
  const totalWidthPt =
    Math.round(updated.gridCols.reduce((sum, col) => sum + col.width, 0) * 10) /
    10;
  setTableProps(session, parentStoryId, tableBlockId, {
    width: totalWidthPt,
    ...(hasWidthPct ? { widthPct: null } : {}),
  });
}

/**
 * Focus the owning `[data-word-story-root]` for `(storyId, blockId)` in the
 * live DOM and commit a collapsed text selection inside that block. Routes
 * focus cleanly through `WordDocStoryEditor.onFocus` so enclosing section
 * sheets preserve active header/footer bands and update `activeStoryId`.
 */
export function focusWordStoryBlock(
  session: WordDocSession,
  storyId: string,
  blockId: string,
  toEndOrOffset: boolean | number = false,
): void {
  const blocks = session.getOrderedBlocks(storyId);
  const para = blocks.find((b) => b.kind === "para" && b.blockId === blockId);
  const textLen = para?.kind === "para" ? para.text.length : 0;
  const offset =
    typeof toEndOrOffset === "number"
      ? Math.max(0, Math.min(textLen, Math.floor(toEndOrOffset)))
      : toEndOrOffset
        ? textLen
        : 0;

  const escapedStory = escapeAttr(storyId);
  const escapedBlock = escapeAttr(blockId);
  let targetRoot: HTMLElement | null = null;

  if (typeof document !== "undefined") {
    const selectors = [
      `[data-word-story-root="${escapedStory}"][data-word-story-active="true"]`,
      `[data-word-story-root="${escapedStory}"]`,
    ];
    for (const selector of selectors) {
      const storyRoots = document.querySelectorAll<HTMLElement>(selector);
      for (const root of storyRoots) {
        const candidates = root.querySelectorAll<HTMLElement>(
          `[data-word-block-kind="para"][data-word-block-id="${escapedBlock}"]`,
        );
        for (const el of candidates) {
          if (el.closest("[data-word-story-root]") === root) {
            targetRoot = root;
            break;
          }
        }
        if (targetRoot) break;
      }
      if (targetRoot) break;
    }
    if (!targetRoot) {
      targetRoot =
        document.querySelector<HTMLElement>(
          `[data-word-story-root="${escapedStory}"][data-word-story-active="true"]`,
        ) ??
        document.querySelector<HTMLElement>(
          `[data-word-story-root="${escapedStory}"]`,
        );
    }
  }

  targetRoot?.focus({ preventScroll: false });
  session.commitSelection({
    kind: "text",
    storyId,
    anchor: { blockId, offset },
    focus: { blockId, offset },
  });
}

/**
 * Pick the first mounted (non-`vmerge: "continue"`) cell in a given row, falling
 * back to its vertical merge master cell when every column in the row continues
 * an upper merge.
 */
export function pickVisibleCellInRow(
  snapshot: WordDocTableSnapshot,
  rowId: string,
): WordDocTableCell | null {
  const rowIndex = snapshot.rows.findIndex((r) => r.rowId === rowId);
  if (rowIndex === -1) return null;
  const rowCells = snapshot.cellsByRow.get(rowId) ?? [];
  const direct = rowCells.find((c) => c.vmerge !== "continue");
  if (direct) return direct;
  const first = rowCells[0];
  if (!first) return null;
  const extent = resolveVerticalMergeExtent(
    snapshot,
    rowIndex,
    first.startColIndex,
  );
  if (!extent) return first;
  return snapshot.grid[extent.topRowIndex]?.[first.startColIndex] ?? first;
}

/**
 * Expand a grid rectangle `[minR..maxR, minC..maxC]` to the fixed-point closure
 * of all intersecting horizontal (`colSpan`) and vertical (`vmerge`) merges so
 * multi-cell drag, Shift+Click, Merge, and Delete never split or truncate a
 * merged cell.
 */
function expandSelectionBounds(
  snapshot: WordDocTableSnapshot,
  initial: GridRectBounds,
): GridRectBounds {
  let minR = Math.max(0, Math.min(snapshot.rows.length - 1, initial.minR));
  let maxR = Math.max(minR, Math.min(snapshot.rows.length - 1, initial.maxR));
  let minC = Math.max(0, Math.min(snapshot.gridCols.length - 1, initial.minC));
  let maxC = Math.max(
    minC,
    Math.min(snapshot.gridCols.length - 1, initial.maxC),
  );

  const maxPasses = snapshot.rows.length + snapshot.gridCols.length + 2;
  for (let pass = 0; pass < maxPasses; pass += 1) {
    let nextMinR = minR;
    let nextMaxR = maxR;
    let nextMinC = minC;
    let nextMaxC = maxC;

    for (let r = minR; r <= maxR; r += 1) {
      const row = snapshot.rows[r];
      if (!row) continue;
      const rowCells = snapshot.cellsByRow.get(row.rowId) ?? [];
      for (const cell of rowCells) {
        if (cell.endColIndex < nextMinC || cell.startColIndex > nextMaxC) {
          continue;
        }
        nextMinC = Math.min(nextMinC, cell.startColIndex);
        nextMaxC = Math.max(nextMaxC, cell.endColIndex);
        if (cell.vmerge !== "none") {
          const extent = resolveVerticalMergeExtent(
            snapshot,
            r,
            cell.startColIndex,
          );
          if (extent) {
            nextMinR = Math.min(nextMinR, extent.topRowIndex);
            nextMaxR = Math.max(
              nextMaxR,
              extent.topRowIndex + extent.rowCount - 1,
            );
          }
        }
      }
    }

    if (
      nextMinR === minR &&
      nextMaxR === maxR &&
      nextMinC === minC &&
      nextMaxC === maxC
    ) {
      break;
    }
    minR = nextMinR;
    maxR = nextMaxR;
    minC = nextMinC;
    maxC = nextMaxC;
  }

  return { minR, maxR, minC, maxC };
}

function cellVisualBounds(
  snapshot: WordDocTableSnapshot,
  rowIndex: number,
  cell: WordDocTableCell,
): GridRectBounds {
  const extent =
    cell.vmerge !== "none"
      ? resolveVerticalMergeExtent(snapshot, rowIndex, cell.startColIndex)
      : null;
  const minR = extent ? extent.topRowIndex : rowIndex;
  const maxR = extent ? extent.topRowIndex + extent.rowCount - 1 : rowIndex;
  return {
    minR,
    maxR,
    minC: cell.startColIndex,
    maxC: cell.endColIndex,
  };
}

function resolveSelectedRangeBounds(
  snapshot: WordDocTableSnapshot,
  range: WordDocCellRange,
): GridRectBounds | null {
  if (snapshot.rows.length === 0 || snapshot.gridCols.length === 0) return null;
  const rA = snapshot.rows.findIndex((r) => r.rowId === range.startRowId);
  const rB = snapshot.rows.findIndex((r) => r.rowId === range.endRowId);
  const cA = snapshot.gridCols.findIndex((c) => c.colId === range.startColId);
  const cB = snapshot.gridCols.findIndex((c) => c.colId === range.endColId);
  if (rA === -1 || rB === -1 || cA === -1 || cB === -1) return null;
  return expandSelectionBounds(snapshot, {
    minR: Math.min(rA, rB),
    maxR: Math.max(rA, rB),
    minC: Math.min(cA, cB),
    maxC: Math.max(cA, cB),
  });
}

function clampGridIndex(idx: number, max: number): number {
  if (idx < 0) return 0;
  if (idx >= max) return Math.max(0, max - 1);
  return idx;
}

/**
 * Resolve the innermost active Word table context from either a multi-cell
 * `tableCells` selection or a caret inside any `cell:*` story (including
 * arbitrarily nested tables up to `WORD_DOC_MAX_TABLE_DEPTH`).
 */
export function locateActiveWordTable(
  ydoc: Y.Doc,
  activeStoryId: string,
  selection: WordDocSelection | null,
): ActiveWordTableContext | null {
  if (selection?.kind === "tableCells") {
    const snapshot = readTableSnapshot(
      ydoc,
      selection.storyId,
      selection.tableBlockId,
    );
    if (
      !snapshot ||
      snapshot.rows.length === 0 ||
      snapshot.gridCols.length === 0
    ) {
      return null;
    }
    const bounds = resolveSelectedRangeBounds(snapshot, selection);
    if (!bounds) return null;

    const selectedCells: WordDocTableCell[] = [];
    const seenKeys = new Set<string>();
    const selectedRowIds: string[] = [];

    for (let r = bounds.minR; r <= bounds.maxR; r += 1) {
      const row = snapshot.rows[r];
      if (!row || isTableRowDeleted(row)) continue;
      selectedRowIds.push(row.rowId);
      const rowCells = snapshot.cellsByRow.get(row.rowId) ?? [];
      for (const cell of rowCells) {
        if (
          cell.endColIndex < bounds.minC ||
          cell.startColIndex > bounds.maxC
        ) {
          continue;
        }
        if (cell.vmerge === "continue") {
          const extent = resolveVerticalMergeExtent(
            snapshot,
            r,
            cell.startColIndex,
          );
          const master = extent
            ? snapshot.grid[extent.topRowIndex]?.[cell.startColIndex]
            : null;
          if (master && !seenKeys.has(master.key)) {
            seenKeys.add(master.key);
            selectedCells.push(master);
          }
          continue;
        }
        if (!seenKeys.has(cell.key)) {
          seenKeys.add(cell.key);
          selectedCells.push(cell);
        }
      }
    }

    const anchorCell =
      selectedCells[0] ??
      pickVisibleCellInRow(snapshot, snapshot.rows[bounds.minR]!.rowId);
    if (!anchorCell) return null;

    const anchorRowIndex = clampGridIndex(
      snapshot.rows.findIndex((r) => r.rowId === anchorCell.rowId),
      snapshot.rows.length,
    );
    const anchorRow = snapshot.rows[anchorRowIndex]!;
    const anchorExtent = resolveVerticalMergeExtent(
      snapshot,
      anchorRowIndex,
      anchorCell.startColIndex,
    );

    return {
      parentStoryId: selection.storyId,
      tableBlockId: selection.tableBlockId,
      snapshot,
      anchorCell,
      anchorRow,
      anchorRowIndex,
      anchorRowSpan: anchorExtent?.rowCount ?? 1,
      selectedRange: {
        startRowId: snapshot.rows[bounds.minR]!.rowId,
        endRowId: snapshot.rows[bounds.maxR]!.rowId,
        startColId: snapshot.gridCols[bounds.minC]!.colId,
        endColId: snapshot.gridCols[bounds.maxC]!.colId,
      },
      selectedRowIds:
        selectedRowIds.length > 0 ? selectedRowIds : [anchorRow.rowId],
      selectedCells: selectedCells.length > 0 ? selectedCells : [anchorCell],
      isMultiCell: selectedCells.length > 1,
    };
  }

  // Only fall back to `activeStoryId` when `selection` is null; if an explicit
  // selection points outside table cells (e.g. body caption), do not stay bound
  // to a stale cell story.
  const targetCellStoryId =
    selection !== null
      ? selection.storyId.startsWith(CELL_STORY_PREFIX)
        ? selection.storyId
        : null
      : activeStoryId.startsWith(CELL_STORY_PREFIX)
        ? activeStoryId
        : null;
  if (!targetCellStoryId) return null;

  const stories = getWordDocStories(ydoc);
  if (!stories) return null;

  let found: ActiveWordTableContext | null = null;
  stories.forEach((_storyVal, sid) => {
    if (found) return;
    const blocks = listOrderedStoryBlocks(ydoc, sid);
    for (const blk of blocks) {
      if (blk.kind !== "table") continue;
      const snapshot = readTableSnapshot(ydoc, sid, blk.blockId);
      if (!snapshot) continue;
      for (const cell of snapshot.cellsByKey.values()) {
        if (cell.storyId !== targetCellStoryId) continue;
        const rowIndex = snapshot.rows.findIndex((r) => r.rowId === cell.rowId);
        if (rowIndex === -1) continue;
        const row = snapshot.rows[rowIndex]!;
        const extent = resolveVerticalMergeExtent(
          snapshot,
          rowIndex,
          cell.startColIndex,
        );
        const topR = extent ? extent.topRowIndex : rowIndex;
        const bottomR = extent
          ? Math.min(
              snapshot.rows.length - 1,
              extent.topRowIndex + extent.rowCount - 1,
            )
          : rowIndex;
        const selectedRowIds: string[] = [];
        for (let r = topR; r <= bottomR; r += 1) {
          const candidate = snapshot.rows[r];
          if (candidate && !isTableRowDeleted(candidate)) {
            selectedRowIds.push(candidate.rowId);
          }
        }
        found = {
          parentStoryId: sid,
          tableBlockId: blk.blockId,
          snapshot,
          anchorCell: cell,
          anchorRow: row,
          anchorRowIndex: rowIndex,
          anchorRowSpan: extent?.rowCount ?? 1,
          selectedRange: {
            startRowId: snapshot.rows[topR]!.rowId,
            endRowId: snapshot.rows[bottomR]!.rowId,
            startColId: cell.startColId,
            endColId: cell.endColId,
          },
          selectedRowIds:
            selectedRowIds.length > 0 ? selectedRowIds : [row.rowId],
          selectedCells: [cell],
          isMultiCell: false,
        };
        return;
      }
    }
  });

  return found;
}

function borderToCss(
  border: WordDocBorder | null | undefined,
  fallbackWhenNone: string,
): string {
  if (!isTableBorderDrawn(border)) return fallbackWhenNone;
  // Render floor `0.75pt` (~1 CSS pixel at 96 DPI) prevents subpixel dropout
  // on 1x displays while persisted Yjs/OOXML border widths remain unchanged.
  const widthPt = Math.max(0.75, border.width ?? 0.5);
  const style =
    border.style === "double"
      ? "double"
      : border.style === "dotted"
        ? "dotted"
        : border.style === "dashed" || border.style === "dotDash"
          ? "dashed"
          : "solid";
  const color = border.color ? rgbToHex(border.color) : "currentColor";
  return `${widthPt}pt ${style} ${color}`;
}

function resolveCellEdgeBorder(
  cellBorder: WordDocBorder | null | undefined,
  tableBorder: WordDocBorder | null | undefined,
): string {
  // Imported `.docx` cells serialize absent border sides as `null` — inherit
  // the table border unless an explicit border object (incl. `{ style: "none" }`)
  // is present on the cell.
  if (cellBorder != null) {
    return borderToCss(cellBorder, BORDERLESS_GRIDLINE_CSS);
  }
  return borderToCss(tableBorder, BORDERLESS_GRIDLINE_CSS);
}

interface VisibleCellModel {
  readonly cell: WordDocTableCell;
  readonly rowSpan: number;
  readonly startSnapshotRowIndex: number;
  readonly endSnapshotRowIndex: number;
}

interface VisibleRowModel {
  readonly row: WordDocTableRow;
  readonly snapshotRowIndex: number;
  readonly gridBefore: number;
  readonly gridAfter: number;
  readonly cells: readonly VisibleCellModel[];
}

function buildVisibleRows(
  snapshot: WordDocTableSnapshot,
  markupMode?: WordDocMarkupViewMode,
): VisibleRowModel[] {
  const showDeletedRows =
    markupMode === "all_markup" || markupMode === "original";
  const numCols = snapshot.gridCols.length;
  const visibleRowIndices: number[] = [];
  snapshot.rows.forEach((row, idx) => {
    if (showDeletedRows || !isTableRowDeleted(row)) visibleRowIndices.push(idx);
  });
  const visibleIndexSet = new Set<number>(visibleRowIndices);

  const activeMergeCols = new Set<string>();
  const droppedRestartCols = new Set<string>();
  const visibleModels: VisibleRowModel[] = [];

  for (let rIdx = 0; rIdx < snapshot.rows.length; rIdx += 1) {
    const row = snapshot.rows[rIdx]!;
    const rowCells = snapshot.cellsByRow.get(row.rowId) ?? [];

    if (!visibleIndexSet.has(rIdx)) {
      for (const cell of rowCells) {
        if (cell.vmerge === "restart") {
          droppedRestartCols.add(cell.startColId);
          activeMergeCols.delete(cell.startColId);
        } else if (cell.vmerge === "none") {
          droppedRestartCols.delete(cell.startColId);
          activeMergeCols.delete(cell.startColId);
        }
      }
      continue;
    }

    const renderedCells: VisibleCellModel[] = [];

    for (const cell of rowCells) {
      let skip = false;
      if (cell.vmerge === "restart") {
        activeMergeCols.add(cell.startColId);
        droppedRestartCols.delete(cell.startColId);
      } else if (cell.vmerge === "continue") {
        if (activeMergeCols.has(cell.startColId)) {
          skip = true;
        } else if (droppedRestartCols.has(cell.startColId)) {
          activeMergeCols.add(cell.startColId);
          droppedRestartCols.delete(cell.startColId);
        }
      } else {
        activeMergeCols.delete(cell.startColId);
        droppedRestartCols.delete(cell.startColId);
      }

      if (skip) continue;

      let rowSpan = 1;
      let endSnapshotRowIndex = rIdx;
      if (cell.vmerge !== "none") {
        const extent = resolveVerticalMergeExtent(
          snapshot,
          rIdx,
          cell.startColIndex,
        );
        if (extent) {
          endSnapshotRowIndex = extent.topRowIndex + extent.rowCount - 1;
          let visibleCount = 0;
          for (
            let rr = rIdx;
            rr < extent.topRowIndex + extent.rowCount;
            rr += 1
          ) {
            if (visibleIndexSet.has(rr)) visibleCount += 1;
          }
          rowSpan = Math.max(1, visibleCount);
        }
      }

      renderedCells.push({
        cell,
        rowSpan,
        startSnapshotRowIndex: rIdx,
        endSnapshotRowIndex,
      });
    }

    const gridBefore = Math.max(
      0,
      Math.min(numCols, Math.floor(row.props?.gridBefore ?? 0)),
    );
    const gridAfter = Math.max(
      0,
      Math.min(numCols - gridBefore, Math.floor(row.props?.gridAfter ?? 0)),
    );

    visibleModels.push({
      row,
      snapshotRowIndex: rIdx,
      gridBefore,
      gridAfter,
      cells: renderedCells,
    });
  }

  return visibleModels;
}

/**
 * Full interactive OOXML grid-faithful WordCraft Table editor (`WD-08a-2`).
 *
 * Supports merged cells (`colSpan`/`rowSpan` via `endColId` + `vmerge`), ragged
 * rows (`gridBefore`/`gridAfter`), nested tables up to depth 3, multi-cell
 * drag and `Shift+Click` selection (`kind: "tableCells"`), pointer and keyboard
 * column/row resize handles, border/shading/alignment/padding fidelity, and
 * WCAG-compliant `Tab`/`Shift+Tab` keyboard traversal with automatic row
 * append at the final cell.
 */
export function WordDocTableView({
  session,
  storyId,
  block,
  readonly,
  markupMode,
  showFormattingMarks,
  onActivateStory,
  renderStory,
}: WordDocTableViewProps) {
  const t = useI18n();
  const wrapRef = useRef<HTMLDivElement>(null);
  const dragAnchorRef = useRef<{
    readonly bounds: GridRectBounds;
    readonly cellStoryId: string;
  } | null>(null);
  const selectionAnchorRef = useRef<{
    readonly rowId: string;
    readonly startColId: string;
  } | null>(null);
  const isMultiDraggingRef = useRef(false);
  const suppressNextPointerUpRef = useRef(false);
  const suppressPointerUpCleanupRef = useRef<(() => void) | null>(null);
  const latestDragSelectionRef = useRef<Extract<
    WordDocSelection,
    { kind: "tableCells" }
  > | null>(null);
  const resizeCleanupRef = useRef<(() => void) | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const pendingFocusRafRef = useRef<number | null>(null);

  const [sessionTick, setSessionTick] = useState(0);
  const [selectedRevId, setSelectedRevIdState] = useState<string | null>(() =>
    getSelectedRevisionId(session),
  );
  const [draggingCells, setDraggingCells] = useState(false);
  const [resizingCol, setResizingCol] = useState<{
    readonly colId: string;
    readonly widthPt: number;
  } | null>(null);
  const [resizingRow, setResizingRow] = useState<{
    readonly rowId: string;
    readonly heightPt: number;
  } | null>(null);

  const isReadonly = readonly || session.readonly || markupMode === "original";

  useEffect(() => {
    setSelectedRevIdState(getSelectedRevisionId(session));
    const unsubSession = session.subscribe(() => {
      setSessionTick((v) => v + 1);
    });
    const unsubFocus = subscribeSelectedRevisionId(session, () => {
      setSelectedRevIdState(getSelectedRevisionId(session));
    });
    return () => {
      unsubSession();
      unsubFocus();
    };
  }, [session]);

  useEffect(() => {
    return () => {
      resizeCleanupRef.current?.();
      resizeCleanupRef.current = null;
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
      suppressPointerUpCleanupRef.current?.();
      suppressPointerUpCleanupRef.current = null;
      if (pendingFocusRafRef.current !== null) {
        cancelAnimationFrame(pendingFocusRafRef.current);
        pendingFocusRafRef.current = null;
      }
    };
  }, []);

  const snapshot = useMemo(() => {
    void sessionTick;
    return readTableSnapshot(session.ydoc, storyId, block.blockId);
  }, [block.blockId, session.ydoc, sessionTick, storyId]);

  const visibleRows = useMemo(
    () => (snapshot ? buildVisibleRows(snapshot, markupMode) : []),
    [markupMode, snapshot],
  );

  const flatVisibleCells = useMemo(() => {
    const out: Array<{
      readonly cell: WordDocTableCell;
      readonly rowId: string;
      readonly snapshotRowIndex: number;
    }> = [];
    for (const vr of visibleRows) {
      for (const entry of vr.cells) {
        out.push({
          cell: entry.cell,
          rowId: vr.row.rowId,
          snapshotRowIndex: entry.startSnapshotRowIndex,
        });
      }
    }
    return out;
  }, [visibleRows]);

  const activeSelectionBounds = useMemo(() => {
    void sessionTick;
    if (!snapshot) return null;
    const sel = session.selection;
    if (
      sel?.kind !== "tableCells" ||
      sel.storyId !== storyId ||
      sel.tableBlockId !== block.blockId
    ) {
      return null;
    }
    return resolveSelectedRangeBounds(snapshot, sel);
  }, [block.blockId, session.selection, sessionTick, snapshot, storyId]);

  const focusCellStory = useCallback(
    (cellStoryId: string, toEnd = false) => {
      selectionAnchorRef.current = null;
      const blocks = session.getOrderedBlocks(cellStoryId);
      const paras = blocks.filter((b) => b.kind === "para");
      const targetPara = toEnd ? paras[paras.length - 1] : paras[0];
      if (!targetPara) return;

      const offset = toEnd ? targetPara.text.length : 0;
      const activeEl =
        typeof document !== "undefined" ? document.activeElement : null;
      const activeStoryRootId =
        activeEl
          ?.closest("[data-word-story-root]")
          ?.getAttribute("data-word-story-root") ?? null;

      onActivateStory?.(cellStoryId);
      if (activeStoryRootId !== cellStoryId) {
        const storyRoot = wrapRef.current?.querySelector<HTMLElement>(
          `[data-word-story-root="${escapeAttr(cellStoryId)}"]`,
        );
        storyRoot?.focus({ preventScroll: false });
      }
      session.commitSelection({
        kind: "text",
        storyId: cellStoryId,
        anchor: { blockId: targetPara.blockId, offset },
        focus: { blockId: targetPara.blockId, offset },
      });
    },
    [onActivateStory, session],
  );

  /**
   * Enter or update a `tableCells` selection safely: blur any focused cell
   * `contentEditable` onto the table wrapper first so Blink cannot resurrect
   * a caret and clobber the cell-range selection on the next `selectionchange`.
   */
  const enterTableCellsSelection = useCallback(
    (
      nextSel: Extract<WordDocSelection, { kind: "tableCells" }>,
      commit: boolean,
    ) => {
      if (
        wrapRef.current &&
        typeof document !== "undefined" &&
        document.activeElement !== wrapRef.current
      ) {
        wrapRef.current.focus({ preventScroll: true });
      }
      window.getSelection()?.removeAllRanges();
      if (commit) {
        session.commitSelection(nextSel);
      } else {
        session.setSelection(nextSel);
      }
    },
    [session],
  );

  const focusAdjacentParentParagraph = useCallback(
    (direction: -1 | 1): boolean => {
      let curStoryId = storyId;
      let curBlockId = block.blockId;

      for (let hop = 0; hop <= 4; hop += 1) {
        const parentBlocks = listOrderedStoryBlocks(session.ydoc, curStoryId);
        const idx = parentBlocks.findIndex((b) => b.blockId === curBlockId);
        if (idx !== -1) {
          for (
            let i = idx + direction;
            i >= 0 && i < parentBlocks.length;
            i += direction
          ) {
            const candidate = parentBlocks[i];
            if (candidate?.kind !== "para") continue;
            focusWordStoryBlock(
              session,
              curStoryId,
              candidate.blockId,
              direction < 0,
            );
            return true;
          }
        }

        if (!curStoryId.startsWith(CELL_STORY_PREFIX)) {
          return false;
        }
        // Nested table at boundary with no sibling paragraph in enclosing cell:
        // step directly into the enclosing table's previous/next visible cell.
        const outerCtx = locateActiveWordTable(session.ydoc, curStoryId, null);
        if (!outerCtx) return false;
        const outerCells: WordDocTableCell[] = [];
        for (const vr of buildVisibleRows(outerCtx.snapshot)) {
          for (const entry of vr.cells) {
            outerCells.push(entry.cell);
          }
        }
        const outerIdx = outerCells.findIndex((c) => c.storyId === curStoryId);
        const nextOuter =
          outerIdx !== -1 ? outerCells[outerIdx + direction] : undefined;
        if (nextOuter) {
          const outerParas = session
            .getOrderedBlocks(nextOuter.storyId)
            .filter((b) => b.kind === "para");
          const targetPara =
            direction < 0 ? outerParas[outerParas.length - 1] : outerParas[0];
          if (targetPara) {
            focusWordStoryBlock(
              session,
              nextOuter.storyId,
              targetPara.blockId,
              direction < 0,
            );
            return true;
          }
        }
        curStoryId = outerCtx.parentStoryId;
        curBlockId = outerCtx.tableBlockId;
      }

      return false;
    },
    [block.blockId, session, storyId],
  );

  const isOwnTableEvent = useCallback((target: EventTarget | null): boolean => {
    if (!(target instanceof Element) || !wrapRef.current) return false;
    return target.closest("[data-word-table-block-id]") === wrapRef.current;
  }, []);

  const handleKeyDownCapture = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (!snapshot || !isOwnTableEvent(event.target)) return;
      if (
        (event.target as Element).closest(
          ".word-doc-table-col-resize, .word-doc-table-row-resize",
        )
      ) {
        return;
      }

      const sel = session.selection;
      if (
        event.key === "Escape" &&
        sel?.kind === "tableCells" &&
        sel.storyId === storyId &&
        sel.tableBlockId === block.blockId
      ) {
        event.preventDefault();
        event.stopPropagation();
        const anchorCell =
          flatVisibleCells.find(
            (c) =>
              c.cell.rowId === sel.startRowId &&
              c.cell.startColId === sel.startColId,
          )?.cell ?? flatVisibleCells[0]?.cell;
        if (anchorCell) {
          focusCellStory(anchorCell.storyId, false);
        }
        return;
      }

      if (
        event.key !== "Tab" ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey
      ) {
        return;
      }

      if (flatVisibleCells.length === 0) return;

      const targetEl = event.target instanceof Element ? event.target : null;
      const cellEl = targetEl?.closest<HTMLElement>("[data-word-cell-story]");
      const currentCellStoryId =
        cellEl?.dataset.wordCellStory ?? sel?.storyId ?? null;
      const currentIdx = flatVisibleCells.findIndex(
        (entry) => entry.cell.storyId === currentCellStoryId,
      );

      if (event.shiftKey) {
        event.preventDefault();
        event.stopPropagation();
        if (currentIdx > 0) {
          focusCellStory(flatVisibleCells[currentIdx - 1]!.cell.storyId, true);
        } else {
          focusAdjacentParentParagraph(-1);
        }
        return;
      }

      if (currentIdx >= 0 && currentIdx < flatVisibleCells.length - 1) {
        event.preventDefault();
        event.stopPropagation();
        focusCellStory(flatVisibleCells[currentIdx + 1]!.cell.storyId, false);
        return;
      }

      if (currentIdx === flatVisibleCells.length - 1) {
        event.preventDefault();
        event.stopPropagation();
        if (!isReadonly) {
          const lastVisibleRow = visibleRows[visibleRows.length - 1]?.row;
          if (lastVisibleRow) {
            const inserted = insertTableRow(session, storyId, block.blockId, {
              afterRowId: lastVisibleRow.rowId,
            });
            if (inserted) {
              const updatedSnap = readTableSnapshot(
                session.ydoc,
                storyId,
                block.blockId,
              );
              const nextCell = updatedSnap
                ? pickVisibleCellInRow(updatedSnap, inserted.rowId)
                : null;
              const nextStoryId =
                nextCell?.storyId ?? inserted.cellStoryIds[0] ?? null;
              if (nextStoryId) {
                if (pendingFocusRafRef.current !== null) {
                  cancelAnimationFrame(pendingFocusRafRef.current);
                }
                pendingFocusRafRef.current = requestAnimationFrame(() => {
                  pendingFocusRafRef.current = null;
                  focusCellStory(nextStoryId, false);
                });
              }
              return;
            }
          }
        }
        focusAdjacentParentParagraph(1);
        return;
      }

      event.preventDefault();
      event.stopPropagation();
      focusCellStory(flatVisibleCells[0]!.cell.storyId, false);
    },
    [
      block.blockId,
      flatVisibleCells,
      focusAdjacentParentParagraph,
      focusCellStory,
      isOwnTableEvent,
      isReadonly,
      session,
      snapshot,
      storyId,
      visibleRows,
    ],
  );

  const handlePointerUpCapture = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (
        (!isMultiDraggingRef.current && !suppressNextPointerUpRef.current) ||
        !isOwnTableEvent(event.target)
      ) {
        return;
      }
      // Suppress WordDocStoryEditor's `handlePointerUp` so browser DOM selection
      // inside the target cell never clobbers the `tableCells` selection.
      suppressNextPointerUpRef.current = false;
      suppressPointerUpCleanupRef.current?.();
      suppressPointerUpCleanupRef.current = null;
      event.stopPropagation();
    },
    [isOwnTableEvent],
  );

  const buildNormalizedCellSelection = useCallback(
    (
      anchorBounds: GridRectBounds,
      targetRowIdx: number,
      targetCell: WordDocTableCell,
    ): Extract<WordDocSelection, { kind: "tableCells" }> | null => {
      if (!snapshot) return null;
      const targetBounds = cellVisualBounds(snapshot, targetRowIdx, targetCell);
      const closed = expandSelectionBounds(snapshot, {
        minR: Math.min(anchorBounds.minR, targetBounds.minR),
        maxR: Math.max(anchorBounds.maxR, targetBounds.maxR),
        minC: Math.min(anchorBounds.minC, targetBounds.minC),
        maxC: Math.max(anchorBounds.maxC, targetBounds.maxC),
      });
      const startRow = snapshot.rows[closed.minR];
      const endRow = snapshot.rows[closed.maxR];
      const startCol = snapshot.gridCols[closed.minC];
      const endCol = snapshot.gridCols[closed.maxC];
      if (!startRow || !endRow || !startCol || !endCol) return null;
      return {
        kind: "tableCells",
        storyId,
        tableBlockId: block.blockId,
        startRowId: startRow.rowId,
        endRowId: endRow.rowId,
        startColId: startCol.colId,
        endColId: endCol.colId,
      };
    },
    [block.blockId, snapshot, storyId],
  );

  const handleCellPointerDown = useCallback(
    (
      snapshotRowIdx: number,
      cell: WordDocTableCell,
      event: ReactPointerEvent<HTMLTableCellElement>,
    ) => {
      if (!snapshot || !isOwnTableEvent(event.target)) {
        return;
      }
      if (
        (event.target as Element).closest(
          ".word-doc-table-col-resize, .word-doc-table-row-resize",
        )
      ) {
        return;
      }

      const thisBounds = cellVisualBounds(snapshot, snapshotRowIdx, cell);

      if (event.button === 2) {
        const insideMultiSelection = Boolean(
          activeSelectionBounds &&
          thisBounds.minR <= activeSelectionBounds.maxR &&
          thisBounds.maxR >= activeSelectionBounds.minR &&
          thisBounds.minC <= activeSelectionBounds.maxC &&
          thisBounds.maxC >= activeSelectionBounds.minC,
        );
        if (insideMultiSelection) {
          // Keep the active multi-cell `tableCells` selection intact so a
          // right-click can invoke Merge cells or multi-row/column actions.
          event.preventDefault();
          event.stopPropagation();
          return;
        }
        if (
          !isReadonly &&
          !isTableRowDeleted(snapshot.rows[snapshotRowIdx]!) &&
          (session.selection?.kind !== "text" ||
            session.selection.storyId !== cell.storyId)
        ) {
          // Move caret into the right-clicked cell when it is not already the
          // active cell story so table commands target the cell under pointer.
          focusCellStory(cell.storyId, false);
        }
        return;
      }

      if (event.button !== 0) {
        return;
      }

      if (event.shiftKey) {
        let anchorBounds: GridRectBounds | null = null;
        const sel = session.selection;
        if (
          sel?.kind === "tableCells" &&
          sel.storyId === storyId &&
          sel.tableBlockId === block.blockId
        ) {
          const storedAnchor = selectionAnchorRef.current;
          if (storedAnchor) {
            const storedMatch = flatVisibleCells.find(
              (c) =>
                c.cell.rowId === storedAnchor.rowId &&
                c.cell.startColId === storedAnchor.startColId,
            );
            if (storedMatch) {
              anchorBounds = cellVisualBounds(
                snapshot,
                storedMatch.snapshotRowIndex,
                storedMatch.cell,
              );
            }
          }
          if (!anchorBounds) {
            anchorBounds = resolveSelectedRangeBounds(snapshot, sel);
          }
        } else if (sel?.storyId.startsWith(CELL_STORY_PREFIX)) {
          const match = flatVisibleCells.find(
            (c) => c.cell.storyId === sel.storyId,
          );
          if (match) {
            selectionAnchorRef.current = {
              rowId: match.cell.rowId,
              startColId: match.cell.startColId,
            };
            anchorBounds = cellVisualBounds(
              snapshot,
              match.snapshotRowIndex,
              match.cell,
            );
          }
        }
        if (
          anchorBounds &&
          (anchorBounds.minR !== thisBounds.minR ||
            anchorBounds.maxR !== thisBounds.maxR ||
            anchorBounds.minC !== thisBounds.minC ||
            anchorBounds.maxC !== thisBounds.maxC)
        ) {
          const nextSel = buildNormalizedCellSelection(
            anchorBounds,
            snapshotRowIdx,
            cell,
          );
          if (nextSel) {
            event.preventDefault();
            event.stopPropagation();
            suppressPointerUpCleanupRef.current?.();
            suppressNextPointerUpRef.current = true;
            const clearSuppress = () => {
              window.removeEventListener("pointerup", clearSuppress, true);
              window.removeEventListener("pointercancel", clearSuppress, true);
              suppressPointerUpCleanupRef.current = null;
              queueMicrotask(() => {
                suppressNextPointerUpRef.current = false;
              });
            };
            window.addEventListener("pointerup", clearSuppress, true);
            window.addEventListener("pointercancel", clearSuppress, true);
            suppressPointerUpCleanupRef.current = () => {
              window.removeEventListener("pointerup", clearSuppress, true);
              window.removeEventListener("pointercancel", clearSuppress, true);
              suppressNextPointerUpRef.current = false;
            };
            enterTableCellsSelection(nextSel, true);
            return;
          }
        }
      }

      selectionAnchorRef.current = {
        rowId: cell.rowId,
        startColId: cell.startColId,
      };
      dragCleanupRef.current?.();
      isMultiDraggingRef.current = false;
      latestDragSelectionRef.current = null;
      dragAnchorRef.current = {
        bounds: thisBounds,
        cellStoryId: cell.storyId,
      };

      const finishDrag = () => {
        window.removeEventListener("pointerup", finishDrag, true);
        window.removeEventListener("pointercancel", finishDrag, true);
        dragCleanupRef.current = null;
        const finalSel = latestDragSelectionRef.current;
        const wasMulti = isMultiDraggingRef.current;
        dragAnchorRef.current = null;
        latestDragSelectionRef.current = null;
        setDraggingCells(false);
        // Clear `isMultiDraggingRef` after `handlePointerUpCapture` suppresses
        // `WordDocStoryEditor.handlePointerUp` for this pointerup tick.
        queueMicrotask(() => {
          isMultiDraggingRef.current = false;
        });
        if (wasMulti && finalSel) {
          enterTableCellsSelection(finalSel, true);
        }
      };

      // Listen in capture phase on `window` so `handlePointerUpCapture`'s
      // `event.stopPropagation()` never prevents `finishDrag` from running.
      window.addEventListener("pointerup", finishDrag, true);
      window.addEventListener("pointercancel", finishDrag, true);
      dragCleanupRef.current = () => {
        window.removeEventListener("pointerup", finishDrag, true);
        window.removeEventListener("pointercancel", finishDrag, true);
        dragAnchorRef.current = null;
        latestDragSelectionRef.current = null;
        isMultiDraggingRef.current = false;
        setDraggingCells(false);
      };

      const targetStoryId =
        event.target instanceof Element
          ? event.target
              .closest("[data-word-story-root]")
              ?.getAttribute("data-word-story-root")
          : null;
      if (targetStoryId !== cell.storyId) {
        // Clicking empty padding or vertical space inside a tall `<td>`/`<th>`
        // outside the cell's `<div data-word-story-root>` must place the caret
        // in this cell (not leak focus out to the enclosing `body` story).
        event.preventDefault();
        event.stopPropagation();
        focusCellStory(cell.storyId, true);
        // Restore `selectionAnchorRef` cleared by `focusCellStory` so a
        // subsequent `Shift+Click` still extends from this clicked cell.
        selectionAnchorRef.current = {
          rowId: cell.rowId,
          startColId: cell.startColId,
        };
      }
    },
    [
      activeSelectionBounds,
      block.blockId,
      buildNormalizedCellSelection,
      enterTableCellsSelection,
      flatVisibleCells,
      focusCellStory,
      isOwnTableEvent,
      isReadonly,
      session,
      snapshot,
      storyId,
    ],
  );

  const handleCellPointerEnter = useCallback(
    (
      snapshotRowIdx: number,
      cell: WordDocTableCell,
      event: ReactPointerEvent<HTMLTableCellElement>,
    ) => {
      const anchor = dragAnchorRef.current;
      if (
        !anchor ||
        (event.buttons & 1) === 0 ||
        !snapshot ||
        !isOwnTableEvent(event.target)
      ) {
        return;
      }

      if (anchor.cellStoryId === cell.storyId) {
        if (isMultiDraggingRef.current) {
          isMultiDraggingRef.current = false;
          latestDragSelectionRef.current = null;
          setDraggingCells(false);
          const firstPara = session
            .getOrderedBlocks(cell.storyId)
            .find((b) => b.kind === "para");
          if (firstPara) {
            session.setSelection({
              kind: "text",
              storyId: cell.storyId,
              anchor: { blockId: firstPara.blockId, offset: 0 },
              focus: { blockId: firstPara.blockId, offset: 0 },
            });
          }
        }
        return;
      }

      const nextSel = buildNormalizedCellSelection(
        anchor.bounds,
        snapshotRowIdx,
        cell,
      );
      if (!nextSel) return;

      isMultiDraggingRef.current = true;
      latestDragSelectionRef.current = nextSel;
      setDraggingCells(true);
      // Use `setSelection` while dragging; commit once on `pointerup` so
      // single-shot Format Painter hooks never misfire mid-drag.
      enterTableCellsSelection(nextSel, false);
    },
    [
      buildNormalizedCellSelection,
      enterTableCellsSelection,
      isOwnTableEvent,
      session,
      snapshot,
    ],
  );

  const commitColumnWidth = useCallback(
    (colId: string, nextWidthPt: number) => {
      session.transactLocal(() => {
        setColumnWidth(session, storyId, block.blockId, colId, nextWidthPt);
        syncTablePropsWidthToGrid(session, storyId, block.blockId);
      });
    },
    [block.blockId, session, storyId],
  );

  const startColumnResize = useCallback(
    (
      colId: string,
      initialWidthPt: number,
      event: ReactPointerEvent<HTMLDivElement>,
    ) => {
      if (isReadonly || event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      resizeCleanupRef.current?.();

      const startX = event.clientX;
      const zoom = readWordZoom(wrapRef.current);
      let latestWidthPt = initialWidthPt;
      setResizingCol({ colId, widthPt: initialWidthPt });

      const onMove = (moveEvent: PointerEvent) => {
        const deltaPt = ((moveEvent.clientX - startX) * PX_TO_PT) / zoom;
        latestWidthPt = Math.max(
          MIN_COL_WIDTH_PT,
          Math.min(
            MAX_COL_WIDTH_PT,
            Math.round((initialWidthPt + deltaPt) * 2) / 2,
          ),
        );
        setResizingCol({ colId, widthPt: latestWidthPt });
      };

      const finish = (commit: boolean) => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        resizeCleanupRef.current = null;
        setResizingCol(null);
        if (commit && Math.abs(latestWidthPt - initialWidthPt) >= 0.5) {
          commitColumnWidth(colId, latestWidthPt);
        }
      };

      const onUp = () => finish(true);
      const onCancel = () => finish(false);

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
      resizeCleanupRef.current = () => finish(false);
    },
    [commitColumnWidth, isReadonly],
  );

  const startRowResize = useCallback(
    (row: WordDocTableRow, event: ReactPointerEvent<HTMLDivElement>) => {
      if (isReadonly || event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      resizeCleanupRef.current?.();

      const zoom = readWordZoom(wrapRef.current);
      const trEl = wrapRef.current?.querySelector<HTMLTableRowElement>(
        `tr[data-word-row-id="${escapeAttr(row.rowId)}"]`,
      );
      const measuredPt = trEl
        ? (trEl.getBoundingClientRect().height * PX_TO_PT) / zoom
        : 24;
      const initialHeightPt = Math.max(
        MIN_ROW_HEIGHT_PT,
        Math.round((row.props?.height ?? measuredPt) * 2) / 2,
      );
      const startY = event.clientY;
      let latestHeightPt = initialHeightPt;
      setResizingRow({ rowId: row.rowId, heightPt: initialHeightPt });

      const onMove = (moveEvent: PointerEvent) => {
        const deltaPt = ((moveEvent.clientY - startY) * PX_TO_PT) / zoom;
        latestHeightPt = Math.max(
          MIN_ROW_HEIGHT_PT,
          Math.min(
            MAX_ROW_HEIGHT_PT,
            Math.round((initialHeightPt + deltaPt) * 2) / 2,
          ),
        );
        setResizingRow({ rowId: row.rowId, heightPt: latestHeightPt });
      };

      const finish = (commit: boolean) => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        resizeCleanupRef.current = null;
        setResizingRow(null);
        if (commit && Math.abs(latestHeightPt - initialHeightPt) >= 0.5) {
          setRowProps(session, storyId, block.blockId, row.rowId, {
            height: latestHeightPt,
            heightRule: row.props?.heightRule === "exact" ? "exact" : "atLeast",
          });
        }
      };

      const onUp = () => finish(true);
      const onCancel = () => finish(false);

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
      resizeCleanupRef.current = () => finish(false);
    },
    [block.blockId, isReadonly, session, storyId],
  );

  if (!snapshot || visibleRows.length === 0 || snapshot.gridCols.length === 0) {
    return null;
  }

  const tableProps = snapshot.props;
  const tableBorders = tableProps?.borders ?? undefined;
  const effectiveCols = snapshot.gridCols.map((col) =>
    resizingCol && resizingCol.colId === col.colId
      ? { ...col, width: resizingCol.widthPt }
      : col,
  );
  const totalGridWidthPt = effectiveCols.reduce((sum, c) => sum + c.width, 0);
  const tableWidthCss =
    typeof tableProps?.widthPct === "number" && tableProps.widthPct > 0
      ? `${Math.min(100, Math.max(10, tableProps.widthPct))}%`
      : `calc(${Math.max(48, totalGridWidthPt)}pt * var(--word-zoom, 1))`;

  const tableStyle: CssVarsStyle = {
    "--word-tbl-width": tableWidthCss,
    ...(tableProps?.shading
      ? { "--word-tbl-bg": rgbToHex(tableProps.shading) }
      : {}),
  };

  const tableAlign =
    tableProps?.align === "center" || tableProps?.align === "right"
      ? tableProps.align
      : "left";

  const claimedColTestIds = new Set<number>();
  const claimedRowTestIds = new Set<number>();

  return (
    <div
      ref={wrapRef}
      className="word-doc-table-wrap"
      contentEditable={false}
      tabIndex={-1}
      data-word-block-id={block.blockId}
      data-word-block-kind="table"
      data-word-table-block-id={block.blockId}
      data-table-align={tableAlign}
      data-dragging-cells={draggingCells ? "true" : undefined}
      data-testid={`word-doc-table-${block.blockId}`}
      onKeyDownCapture={handleKeyDownCapture}
      onPointerUpCapture={handlePointerUpCapture}
      onMouseDownCapture={(event) => {
        if (
          event.button !== 2 ||
          !activeSelectionBounds ||
          !snapshot ||
          !isOwnTableEvent(event.target)
        ) {
          return;
        }
        const selectedCellEl = (event.target as Element).closest<HTMLElement>(
          '[data-cell-selected="true"]',
        );
        if (selectedCellEl && isOwnTableEvent(selectedCellEl)) {
          // Prevent Blink from focusing the cell's contentEditable on right-click
          // so the active multi-cell selection stays intact for Merge/Delete.
          event.preventDefault();
        }
      }}
      onMouseDown={(event) => {
        if (!isOwnTableEvent(event.target)) return;
        // Keep clicks on table chrome/empty cell areas inside the table so
        // the enclosing `body` story editor never steals focus.
        event.stopPropagation();
      }}
    >
      <table className="word-doc-table-grid" style={tableStyle}>
        <colgroup>
          {effectiveCols.map((col) => (
            <col
              key={col.colId}
              style={{ width: `calc(${col.width}pt * var(--word-zoom, 1))` }}
            />
          ))}
        </colgroup>
        <tbody>
          {visibleRows.map((vr, visibleRowIdx) => {
            const liveHeightPt =
              resizingRow?.rowId === vr.row.rowId
                ? resizingRow.heightPt
                : vr.row.props?.height;
            const rowStyle: CssVarsStyle =
              typeof liveHeightPt === "number" && liveHeightPt > 0
                ? {
                    "--word-row-h": `calc(${liveHeightPt}pt * var(--word-zoom, 1))`,
                  }
                : {};
            const isHeaderRow = Boolean(vr.row.props?.header);
            const isCantSplit = Boolean(vr.row.props?.cantSplit);
            const rowDelRevId =
              markupMode === "all_markup" && isTableRowDeleted(vr.row)
                ? vr.row.props?.del
                : undefined;
            const isSelectedDelRow =
              Boolean(rowDelRevId) && selectedRevId === rowDelRevId;

            return (
              <tr
                key={vr.row.rowId}
                className={`word-doc-table-row${rowDelRevId ? " word-doc-table-row-del" : ""}${isSelectedDelRow ? " word-doc-rev-selected" : ""}`}
                style={rowStyle}
                data-word-row-id={vr.row.rowId}
                data-word-rev-del={rowDelRevId}
                data-tbl-header={isHeaderRow ? "true" : undefined}
                data-cant-split={isCantSplit ? "true" : undefined}
              >
                {vr.gridBefore > 0 ? (
                  <td
                    className="word-doc-table-spacer"
                    colSpan={vr.gridBefore}
                    aria-hidden="true"
                  />
                ) : null}
                {vr.cells.map((entry, cellIdx) => {
                  const {
                    cell,
                    rowSpan,
                    startSnapshotRowIndex,
                    endSnapshotRowIndex,
                  } = entry;
                  const isTopEdge = visibleRowIdx === 0;
                  const isBottomEdge =
                    visibleRowIdx + rowSpan >= visibleRows.length;
                  const isLeftEdge = cell.startColIndex === 0;
                  const isRightEdge =
                    cell.endColIndex === effectiveCols.length - 1;

                  const cellBorders = cell.props?.borders ?? undefined;
                  const cbTop = resolveCellEdgeBorder(
                    cellBorders?.top,
                    isTopEdge ? tableBorders?.top : tableBorders?.between,
                  );
                  const cbBottom = resolveCellEdgeBorder(
                    cellBorders?.bottom,
                    isBottomEdge ? tableBorders?.bottom : tableBorders?.between,
                  );
                  const cbLeft = resolveCellEdgeBorder(
                    cellBorders?.left,
                    isLeftEdge ? tableBorders?.left : tableBorders?.inside_v,
                  );
                  const cbRight = resolveCellEdgeBorder(
                    cellBorders?.right,
                    isRightEdge ? tableBorders?.right : tableBorders?.inside_v,
                  );

                  // `craft_wordmodel` cell margins tuple order: [top, left, bottom, right] in pt.
                  const padTop =
                    cell.props?.margins?.[0] ??
                    cell.props?.partialMargins?.[0] ??
                    tableProps?.cellMargins?.[0] ??
                    DEFAULT_CELL_PADDING_PT[0];
                  const padLeft =
                    cell.props?.margins?.[1] ??
                    cell.props?.partialMargins?.[1] ??
                    tableProps?.cellMargins?.[1] ??
                    DEFAULT_CELL_PADDING_PT[1];
                  const padBottom =
                    cell.props?.margins?.[2] ??
                    cell.props?.partialMargins?.[2] ??
                    tableProps?.cellMargins?.[2] ??
                    DEFAULT_CELL_PADDING_PT[2];
                  const padRight =
                    cell.props?.margins?.[3] ??
                    cell.props?.partialMargins?.[3] ??
                    tableProps?.cellMargins?.[3] ??
                    DEFAULT_CELL_PADDING_PT[3];

                  const valignCss =
                    cell.props?.valign === "center"
                      ? "middle"
                      : cell.props?.valign === "bottom"
                        ? "bottom"
                        : "top";

                  const cellStyle: CssVarsStyle = {
                    "--word-cell-valign": valignCss,
                    "--word-cell-pt": `${padTop}pt`,
                    "--word-cell-pl": `${padLeft}pt`,
                    "--word-cell-pb": `${padBottom}pt`,
                    "--word-cell-pr": `${padRight}pt`,
                    "--word-cb-top": cbTop,
                    "--word-cb-right": cbRight,
                    "--word-cb-bottom": cbBottom,
                    "--word-cb-left": cbLeft,
                    ...(cell.props?.shading
                      ? { "--word-cell-bg": rgbToHex(cell.props.shading) }
                      : {}),
                  };

                  const isCellSelected = Boolean(
                    activeSelectionBounds &&
                    startSnapshotRowIndex <= activeSelectionBounds.maxR &&
                    endSnapshotRowIndex >= activeSelectionBounds.minR &&
                    cell.startColIndex <= activeSelectionBounds.maxC &&
                    cell.endColIndex >= activeSelectionBounds.minC,
                  );

                  const endCol = effectiveCols[cell.endColIndex]!;
                  const isPrimaryColHandle = !claimedColTestIds.has(
                    cell.endColIndex,
                  );
                  if (isPrimaryColHandle) {
                    claimedColTestIds.add(cell.endColIndex);
                  }

                  const targetVisibleRowIdx = Math.min(
                    visibleRows.length - 1,
                    visibleRowIdx + rowSpan - 1,
                  );
                  const targetRowModel = visibleRows[targetVisibleRowIdx]!;
                  const showRowHandle =
                    !isReadonly &&
                    !rowDelRevId &&
                    !isTableRowDeleted(targetRowModel.row) &&
                    (rowSpan === 1 || isBottomEdge);
                  const isPrimaryRowHandle =
                    showRowHandle &&
                    !claimedRowTestIds.has(targetVisibleRowIdx);
                  if (isPrimaryRowHandle) {
                    claimedRowTestIds.add(targetVisibleRowIdx);
                  }
                  const targetRowHeightPt =
                    resizingRow?.rowId === targetRowModel.row.rowId
                      ? resizingRow.heightPt
                      : targetRowModel.row.props?.height;

                  const CellTag = isHeaderRow ? "th" : "td";

                  return (
                    <CellTag
                      key={cell.key}
                      className="word-doc-table-cell"
                      scope={
                        isHeaderRow
                          ? cell.colSpan > 1
                            ? "colgroup"
                            : "col"
                          : undefined
                      }
                      colSpan={cell.colSpan > 1 ? cell.colSpan : undefined}
                      rowSpan={rowSpan > 1 ? rowSpan : undefined}
                      style={cellStyle}
                      data-word-cell-key={cell.key}
                      data-word-cell-story={cell.storyId}
                      data-tbl-header={isHeaderRow ? "true" : undefined}
                      data-cell-selected={isCellSelected ? "true" : undefined}
                      data-testid={`word-doc-table-cell-${visibleRowIdx}-${cell.startColIndex}`}
                      onPointerDown={(e) =>
                        handleCellPointerDown(startSnapshotRowIndex, cell, e)
                      }
                      onPointerEnter={(e) =>
                        handleCellPointerEnter(startSnapshotRowIndex, cell, e)
                      }
                    >
                      {renderStory?.(cell.storyId, {
                        compact: true,
                        readonly: Boolean(rowDelRevId),
                      })}

                      {showFormattingMarks &&
                      cellIdx === vr.cells.length - 1 &&
                      (isHeaderRow || isCantSplit) ? (
                        <span
                          className="word-doc-table-row-badge"
                          aria-hidden="true"
                        >
                          {isHeaderRow && isCantSplit
                            ? "H · K"
                            : isHeaderRow
                              ? "H"
                              : "K"}
                        </span>
                      ) : null}

                      {!isReadonly ? (
                        <div
                          className="word-doc-table-col-resize"
                          role="separator"
                          tabIndex={isPrimaryColHandle ? 0 : -1}
                          aria-orientation="vertical"
                          aria-label={t["com.myoxus.word-doc.table.resize-col"](
                            {
                              index: String(cell.endColIndex + 1),
                            },
                          )}
                          aria-valuenow={Math.round(endCol.width)}
                          aria-valuemin={MIN_COL_WIDTH_PT}
                          aria-valuemax={MAX_COL_WIDTH_PT}
                          data-resizing={
                            resizingCol?.colId === endCol.colId
                              ? "true"
                              : undefined
                          }
                          data-testid={
                            isPrimaryColHandle
                              ? `word-doc-table-col-resize-${cell.endColIndex}`
                              : `word-doc-table-col-resize-${visibleRowIdx}-${cell.endColIndex}`
                          }
                          onPointerDown={(e) =>
                            startColumnResize(endCol.colId, endCol.width, e)
                          }
                          onKeyDown={(e) => {
                            if (
                              e.key !== "ArrowLeft" &&
                              e.key !== "ArrowRight"
                            ) {
                              return;
                            }
                            e.preventDefault();
                            e.stopPropagation();
                            const delta =
                              e.key === "ArrowRight"
                                ? KEYBOARD_RESIZE_STEP_PT
                                : -KEYBOARD_RESIZE_STEP_PT;
                            const nextW = Math.max(
                              MIN_COL_WIDTH_PT,
                              Math.min(MAX_COL_WIDTH_PT, endCol.width + delta),
                            );
                            commitColumnWidth(endCol.colId, nextW);
                          }}
                        />
                      ) : null}

                      {showRowHandle ? (
                        <div
                          className="word-doc-table-row-resize"
                          role="separator"
                          tabIndex={isPrimaryRowHandle ? 0 : -1}
                          aria-orientation="horizontal"
                          aria-label={t["com.myoxus.word-doc.table.resize-row"](
                            {
                              index: String(targetVisibleRowIdx + 1),
                            },
                          )}
                          aria-valuenow={Math.round(targetRowHeightPt ?? 24)}
                          aria-valuemin={MIN_ROW_HEIGHT_PT}
                          aria-valuemax={MAX_ROW_HEIGHT_PT}
                          data-resizing={
                            resizingRow?.rowId === targetRowModel.row.rowId
                              ? "true"
                              : undefined
                          }
                          data-testid={
                            isPrimaryRowHandle
                              ? `word-doc-table-row-resize-${targetVisibleRowIdx}`
                              : `word-doc-table-row-resize-${targetVisibleRowIdx}-${cell.startColIndex}`
                          }
                          onPointerDown={(e) =>
                            startRowResize(targetRowModel.row, e)
                          }
                          onKeyDown={(e) => {
                            if (e.key !== "ArrowUp" && e.key !== "ArrowDown") {
                              return;
                            }
                            e.preventDefault();
                            e.stopPropagation();
                            const base = targetRowHeightPt ?? 24;
                            const delta =
                              e.key === "ArrowDown"
                                ? KEYBOARD_RESIZE_STEP_PT
                                : -KEYBOARD_RESIZE_STEP_PT;
                            const nextH = Math.max(
                              MIN_ROW_HEIGHT_PT,
                              Math.min(MAX_ROW_HEIGHT_PT, base + delta),
                            );
                            setRowProps(
                              session,
                              storyId,
                              block.blockId,
                              targetRowModel.row.rowId,
                              {
                                height: nextH,
                                heightRule:
                                  targetRowModel.row.props?.heightRule ===
                                  "exact"
                                    ? "exact"
                                    : "atLeast",
                              },
                            );
                          }}
                        />
                      ) : null}
                    </CellTag>
                  );
                })}
                {vr.gridAfter > 0 ? (
                  <td
                    className="word-doc-table-spacer"
                    colSpan={vr.gridAfter}
                    aria-hidden="true"
                  />
                ) : null}
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
