// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  AlignBottomIcon,
  AlignHorizontalCenterIcon,
  AlignLeftIcon,
  AlignRightIcon,
  AlignTopIcon,
  AlignVerticalCenterIcon,
  CaptionIcon,
  DeleteIcon,
  DistributeHorizontalIcon,
  GridIcon,
  HeaderRowIcon,
  InsertAboveIcon,
  InsertBelowIcon,
  InsertLeftIcon,
  InsertRightIcon,
  LockIcon,
  PaletteIcon,
  SplitViewIcon,
  TableIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Divider,
  Group,
  IconButton,
  Input,
  Menu,
  MenuItem,
  MenuSeparator,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
  ToolbarRibbonGroup,
  ToolbarRibbonRow,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import {
  applyWordColorTintShade,
  DEFAULT_WORD_THEME_COLORS,
  listOrderedStoryBlocks,
  rgbToHex,
  WORD_HIGHLIGHT_BY_ID,
  WORD_THEME_TINT_SHADE_STEPS,
  type TextDocAlign,
  type TextDocSession,
  type WordRgbTuple,
} from "@virgultum/content/text-doc";
import { insertWordCaption } from "@virgultum/content/text-doc/image-ops";
import {
  deleteTable,
  deleteTableColumn,
  deleteTableRow,
  insertTableColumn,
  insertTableRow,
  mergeTableCells,
  readTableSnapshot,
  setCellBorders,
  setCellMargins,
  setCellProps,
  setCellShading,
  setColumnWidth,
  setRowCantSplit,
  setRowHeader,
  setTableBorders,
  setTableCellMargins,
  setTableProps,
  splitTableCell,
  type TextDocBorder,
  type TextDocBorders,
  type TextDocCellMargins,
  type TextDocCellVAlign,
  type TextDocRgb,
} from "@virgultum/content/text-doc/table-ops";
import {
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  focusWordStoryBlock,
  isTableRowDeleted,
  locateActiveWordTable,
  pickVisibleCellInRow,
  syncTablePropsWidthToGrid,
} from "./node-renderers/table-view";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

export interface TextDocTableContextRibbonProps {
  readonly session: TextDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
}

type TableBorderPreset = "all" | "outside" | "horizontal" | "none";
type CellBorderPreset = "all" | "top" | "bottom" | "left" | "right" | "none";

const PADDING_PRESETS: ReadonlyArray<{
  readonly id: "compact" | "normal" | "spacious" | "none";
  /** [top, left, bottom, right] in pt matching `craft_wordmodel`. */
  readonly margins: TextDocCellMargins;
}> = [
  { id: "compact", margins: [2, 4, 2, 4] },
  { id: "normal", margins: [4, 6, 4, 6] },
  { id: "spacious", margins: [6, 10, 6, 10] },
  { id: "none", margins: [0, 0, 0, 0] },
];

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function defaultBorderEdge(): TextDocBorder {
  const raw = WORD_HIGHLIGHT_BY_ID.get("gray50")?.rgb ?? [128, 128, 128];
  const color: TextDocRgb = [raw[0], raw[1], raw[2]];
  return { style: "single", width: 0.5, color };
}

function noneBorderEdge(): TextDocBorder {
  return { style: "none", width: 0 };
}

function buildTableBorderPreset(preset: TableBorderPreset): TextDocBorders {
  const line = defaultBorderEdge();
  const none = noneBorderEdge();
  switch (preset) {
    case "all":
      return {
        top: line,
        left: line,
        bottom: line,
        right: line,
        between: line,
        inside_v: line,
      };
    case "outside":
      return {
        top: line,
        left: line,
        bottom: line,
        right: line,
        between: none,
        inside_v: none,
      };
    case "horizontal":
      return {
        top: line,
        left: none,
        bottom: line,
        right: none,
        between: line,
        inside_v: none,
      };
    case "none":
      return {
        top: none,
        left: none,
        bottom: none,
        right: none,
        between: none,
        inside_v: none,
      };
  }
}

function buildCellBorderPreset(preset: CellBorderPreset): TextDocBorders {
  const line = defaultBorderEdge();
  const none = noneBorderEdge();
  switch (preset) {
    case "all":
      return { top: line, left: line, bottom: line, right: line };
    case "top":
      return { top: line, left: none, bottom: none, right: none };
    case "bottom":
      return { top: none, left: none, bottom: line, right: none };
    case "left":
      return { top: none, left: line, bottom: none, right: none };
    case "right":
      return { top: none, left: none, bottom: none, right: line };
    case "none":
      return { top: none, left: none, bottom: none, right: none };
  }
}

/**
 * Contextual 2-row **Table** Ribbon tab (`WD-08a-2`), mounted automatically by
 * `TextDocRibbon` whenever the caret or cell selection lies inside a table.
 */
export function TextDocTableContextRibbon({
  session,
  activeStoryId,
  readonly,
}: TextDocTableContextRibbonProps) {
  const t = useI18n();
  const [splitOpen, setSplitOpen] = useState(false);
  const [splitCols, setSplitCols] = useState("2");
  const [splitRows, setSplitRows] = useState("1");
  const [shadingOpen, setShadingOpen] = useState(false);
  const [preferredSwatchKey, setPreferredSwatchKey] = useState<string | null>(
    null,
  );
  const focusRafRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (focusRafRef.current !== null) {
        cancelAnimationFrame(focusRafRef.current);
        focusRafRef.current = null;
      }
    };
  }, []);

  const disabled = readonly || session.readonly;
  const tableCtx = locateActiveWordTable(
    session.ydoc,
    activeStoryId,
    session.selection,
  );

  const themeSwatches = useMemo(
    () =>
      WORD_THEME_TINT_SHADE_STEPS.map((step, rowIdx) =>
        DEFAULT_WORD_THEME_COLORS.map((entry) => {
          const rgb = applyWordColorTintShade(entry.rgb, step);
          return {
            key: `${rowIdx}:${entry.slot}`,
            label: `${entry.label} (${rgbToHex(rgb)})`,
            rgb,
            hex: rgbToHex(rgb),
          };
        }),
      ),
    [],
  );

  const scheduleFocusStoryBlock = useCallback(
    (targetStoryId: string, targetBlockId: string, toEnd = false) => {
      if (focusRafRef.current !== null) {
        cancelAnimationFrame(focusRafRef.current);
      }
      focusRafRef.current = requestAnimationFrame(() => {
        focusRafRef.current = null;
        focusWordStoryBlock(session, targetStoryId, targetBlockId, toEnd);
      });
    },
    [session],
  );

  const focusCellStory = useCallback(
    (cellStoryId: string, options?: { readonly newlyMounted?: boolean }) => {
      const firstPara = session
        .getOrderedBlocks(cellStoryId)
        .find((b) => b.kind === "para");
      if (!firstPara) return;
      if (options?.newlyMounted) {
        // Commit selection synchronously so `locateActiveWordTable` and
        // `showTableTab` stay continuous with zero flicker before rAF focus.
        session.commitSelection({
          kind: "text",
          storyId: cellStoryId,
          anchor: { blockId: firstPara.blockId, offset: 0 },
          focus: { blockId: firstPara.blockId, offset: 0 },
        });
        scheduleFocusStoryBlock(cellStoryId, firstPara.blockId, false);
        return;
      }
      focusWordStoryBlock(session, cellStoryId, firstPara.blockId, false);
    },
    [scheduleFocusStoryBlock, session],
  );

  if (!tableCtx) {
    return null;
  }

  const {
    parentStoryId,
    tableBlockId,
    snapshot,
    anchorCell,
    anchorRow,
    anchorRowIndex,
    anchorRowSpan,
    selectedRange,
    selectedRowIds,
    selectedCells,
    isMultiCell,
  } = tableCtx;

  const visibleRows = snapshot.rows.filter((r) => !isTableRowDeleted(r));
  const canDeleteRow = visibleRows.length > 1;
  const canDeleteCol = snapshot.gridCols.length > 1;

  const allSelectedRowsHeader =
    selectedRowIds.length > 0 &&
    selectedRowIds.every((rowId) =>
      Boolean(snapshot.rows.find((r) => r.rowId === rowId)?.props?.header),
    );
  const allSelectedRowsCantSplit =
    selectedRowIds.length > 0 &&
    selectedRowIds.every((rowId) =>
      Boolean(snapshot.rows.find((r) => r.rowId === rowId)?.props?.cantSplit),
    );

  const currentVAlign: TextDocCellVAlign = anchorCell.props?.valign ?? "top";
  const currentTableAlign: TextDocAlign = snapshot.props?.align ?? "left";
  const currentShadingHex = anchorCell.props?.shading
    ? rgbToHex(anchorCell.props.shading)
    : null;

  // Derive single active swatch key directly from the active cell's shading,
  // using `preferredSwatchKey` only to disambiguate identical hex entries.
  const selectedSwatchKey = (() => {
    if (!currentShadingHex) return null;
    const lower = currentShadingHex.toLowerCase();
    let fallback: string | null = null;
    for (const row of themeSwatches) {
      for (const swatch of row) {
        if (swatch.hex.toLowerCase() === lower) {
          if (swatch.key === preferredSwatchKey) return swatch.key;
          if (!fallback) fallback = swatch.key;
        }
      }
    }
    return fallback;
  })();

  const handleInsertRow = (position: "above" | "below") => {
    if (disabled) return;
    const refRowId =
      position === "above" ? selectedRange.startRowId : selectedRange.endRowId;
    const res = insertTableRow(session, parentStoryId, tableBlockId, {
      ...(position === "above"
        ? { beforeRowId: refRowId }
        : { afterRowId: refRowId }),
      likeRowId: refRowId,
    });
    if (!res) return;
    const updatedSnap = readTableSnapshot(
      session.ydoc,
      parentStoryId,
      tableBlockId,
    );
    const targetCell = updatedSnap
      ? pickVisibleCellInRow(updatedSnap, res.rowId)
      : null;
    const nextStoryId = targetCell?.storyId ?? res.cellStoryIds[0];
    if (nextStoryId) {
      focusCellStory(nextStoryId, { newlyMounted: true });
    }
  };

  const handleInsertCol = (position: "left" | "right") => {
    if (disabled) return;
    const refColId =
      position === "left" ? selectedRange.startColId : selectedRange.endColId;
    session.transactLocal(() => {
      insertTableColumn(
        session,
        parentStoryId,
        tableBlockId,
        position === "left"
          ? { beforeColId: refColId }
          : { afterColId: refColId },
      );
      syncTablePropsWidthToGrid(session, parentStoryId, tableBlockId);
    });
  };

  const handleDeleteRow = () => {
    if (disabled || !canDeleteRow) return;
    const rowsToDelete = selectedRowIds.slice(
      0,
      Math.max(0, visibleRows.length - 1),
    );
    if (rowsToDelete.length === 0) return;

    const deletedVisibleIndex = Math.max(
      0,
      visibleRows.findIndex((r) => r.rowId === anchorRow.rowId),
    );
    session.transactLocal(() => {
      for (const rowId of rowsToDelete) {
        deleteTableRow(session, parentStoryId, tableBlockId, rowId);
      }
    });

    const updatedSnap = readTableSnapshot(
      session.ydoc,
      parentStoryId,
      tableBlockId,
    );
    if (!updatedSnap) return;
    const survivingVisible = updatedSnap.rows.filter(
      (r) => !isTableRowDeleted(r),
    );
    const fallbackRow =
      survivingVisible[
        Math.min(deletedVisibleIndex, survivingVisible.length - 1)
      ] ?? survivingVisible[0];
    if (!fallbackRow) return;
    const fallbackCell = pickVisibleCellInRow(updatedSnap, fallbackRow.rowId);
    if (fallbackCell) {
      focusCellStory(fallbackCell.storyId);
    }
  };

  const handleDeleteCol = () => {
    if (disabled || !canDeleteCol) return;
    const startIdx = snapshot.gridCols.findIndex(
      (c) => c.colId === selectedRange.startColId,
    );
    const endIdx = snapshot.gridCols.findIndex(
      (c) => c.colId === selectedRange.endColId,
    );
    if (startIdx === -1 || endIdx === -1) return;
    const lo = Math.min(startIdx, endIdx);
    const hi = Math.max(startIdx, endIdx);
    const colIds = snapshot.gridCols
      .slice(lo, hi + 1)
      .map((c) => c.colId)
      .slice(0, Math.max(0, snapshot.gridCols.length - 1));
    if (colIds.length === 0) return;

    session.transactLocal(() => {
      for (const colId of colIds) {
        deleteTableColumn(session, parentStoryId, tableBlockId, colId);
      }
      syncTablePropsWidthToGrid(session, parentStoryId, tableBlockId);
    });

    // Always read the post-delete snapshot (handles re-keyed merged cells and
    // pruned ragged rows cleanly).
    const updatedSnap = readTableSnapshot(
      session.ydoc,
      parentStoryId,
      tableBlockId,
    );
    if (!updatedSnap) return;
    const survivingVisible = updatedSnap.rows.filter(
      (r) => !isTableRowDeleted(r),
    );
    const preferredRow =
      survivingVisible.find((r) => r.rowId === anchorRow.rowId) ??
      survivingVisible[Math.min(anchorRowIndex, survivingVisible.length - 1)] ??
      survivingVisible[0];
    if (!preferredRow) return;

    const preferredRowCells = (
      updatedSnap.cellsByRow.get(preferredRow.rowId) ?? []
    ).filter((c) => c.vmerge !== "continue");
    const targetColIdx = Math.min(lo, updatedSnap.gridCols.length - 1);
    const fallbackCell =
      preferredRowCells.find(
        (c) => c.startColIndex <= targetColIdx && c.endColIndex >= targetColIdx,
      ) ??
      preferredRowCells[0] ??
      pickVisibleCellInRow(updatedSnap, preferredRow.rowId);
    if (fallbackCell) {
      focusCellStory(fallbackCell.storyId, { newlyMounted: true });
    }
  };

  const handleDistributeColumns = () => {
    if (disabled || snapshot.gridCols.length < 2) return;
    const totalW = snapshot.gridCols.reduce((sum, c) => sum + c.width, 0);
    const equalW = Math.max(
      24,
      Math.round((totalW / snapshot.gridCols.length) * 10) / 10,
    );
    session.transactLocal(() => {
      for (const col of snapshot.gridCols) {
        setColumnWidth(session, parentStoryId, tableBlockId, col.colId, equalW);
      }
      syncTablePropsWidthToGrid(session, parentStoryId, tableBlockId);
    });
  };

  const handleDeleteTable = () => {
    if (disabled) return;
    const blocksBefore = listOrderedStoryBlocks(session.ydoc, parentStoryId);
    const tblIdx = blocksBefore.findIndex((b) => b.blockId === tableBlockId);
    deleteTable(session, parentStoryId, tableBlockId);
    const blocksAfter = listOrderedStoryBlocks(session.ydoc, parentStoryId);
    const nextPara =
      blocksAfter.slice(Math.max(0, tblIdx)).find((b) => b.kind === "para") ??
      blocksAfter
        .slice(0, Math.max(0, tblIdx))
        .reverse()
        .find((b) => b.kind === "para") ??
      blocksAfter.find((b) => b.kind === "para");
    if (nextPara?.kind === "para") {
      // Focus synchronously before `deleteTable` unmounts this contextual ribbon.
      focusWordStoryBlock(session, parentStoryId, nextPara.blockId, false);
    } else {
      session.setSelection(null);
    }
  };

  const handleMergeCells = () => {
    if (disabled || !isMultiCell) return;
    const res = mergeTableCells(
      session,
      parentStoryId,
      tableBlockId,
      selectedRange,
    );
    if (res?.storyId) {
      focusCellStory(res.storyId);
    }
  };

  const handleSplitCell = () => {
    if (disabled) return;
    const cols = Number.parseInt(splitCols, 10);
    const rows = Number.parseInt(splitRows, 10);
    if (
      !Number.isFinite(cols) ||
      !Number.isFinite(rows) ||
      cols < 1 ||
      cols > 8 ||
      rows < 1 ||
      rows > 8 ||
      (cols === 1 && rows === 1) ||
      (anchorRowSpan > 1 && rows > 1 && anchorRowSpan % rows !== 0)
    ) {
      return;
    }
    const res = splitTableCell(
      session,
      parentStoryId,
      tableBlockId,
      anchorCell.rowId,
      anchorCell.startColId,
      { cols, rows },
    );
    if (res) {
      setSplitOpen(false);
      focusCellStory(anchorCell.storyId);
    }
  };

  const handleSetCellVAlign = (valign: TextDocCellVAlign) => {
    if (disabled) return;
    session.transactLocal(() => {
      for (const cell of selectedCells) {
        setCellProps(
          session,
          parentStoryId,
          tableBlockId,
          cell.rowId,
          cell.startColId,
          { valign },
        );
      }
    });
  };

  const handleSetTableAlign = (align: TextDocAlign) => {
    if (disabled) return;
    setTableProps(session, parentStoryId, tableBlockId, { align });
  };

  const handleApplyPadding = (margins: TextDocCellMargins) => {
    if (disabled) return;
    session.transactLocal(() => {
      if (isMultiCell) {
        for (const cell of selectedCells) {
          setCellMargins(
            session,
            parentStoryId,
            tableBlockId,
            cell.rowId,
            cell.startColId,
            margins,
            null,
          );
        }
      } else {
        setTableCellMargins(session, parentStoryId, tableBlockId, margins);
        for (const cell of snapshot.cellsByKey.values()) {
          if (cell.props?.margins || cell.props?.partialMargins) {
            setCellMargins(
              session,
              parentStoryId,
              tableBlockId,
              cell.rowId,
              cell.startColId,
              null,
              null,
            );
          }
        }
      }
    });
  };

  const handleApplyCellShading = (
    rgb: WordRgbTuple | null,
    swatchKey: string | null,
  ) => {
    if (disabled) return;
    setPreferredSwatchKey(swatchKey);
    const value: TextDocRgb | null = rgb ? [rgb[0], rgb[1], rgb[2]] : null;
    session.transactLocal(() => {
      for (const cell of selectedCells) {
        setCellShading(
          session,
          parentStoryId,
          tableBlockId,
          cell.rowId,
          cell.startColId,
          value,
        );
      }
    });
    setShadingOpen(false);
  };

  const handleApplyTableBorders = (preset: TableBorderPreset) => {
    if (disabled) return;
    const borders = buildTableBorderPreset(preset);
    session.transactLocal(() => {
      setTableBorders(session, parentStoryId, tableBlockId, borders);
      for (const cell of snapshot.cellsByKey.values()) {
        if (cell.props?.borders !== undefined) {
          setCellBorders(
            session,
            parentStoryId,
            tableBlockId,
            cell.rowId,
            cell.startColId,
            null,
          );
        }
      }
    });
  };

  const handleApplyCellBorders = (preset: CellBorderPreset) => {
    if (disabled) return;
    const borders = buildCellBorderPreset(preset);
    session.transactLocal(() => {
      for (const cell of selectedCells) {
        setCellBorders(
          session,
          parentStoryId,
          tableBlockId,
          cell.rowId,
          cell.startColId,
          borders,
        );
      }
    });
  };

  const handleToggleHeaderRow = () => {
    if (disabled) return;
    const next = !allSelectedRowsHeader;
    session.transactLocal(() => {
      for (const rowId of selectedRowIds) {
        setRowHeader(session, parentStoryId, tableBlockId, rowId, next);
      }
    });
  };

  const handleToggleCantSplit = () => {
    if (disabled) return;
    const next = !allSelectedRowsCantSplit;
    session.transactLocal(() => {
      for (const rowId of selectedRowIds) {
        setRowCantSplit(session, parentStoryId, tableBlockId, rowId, next);
      }
    });
  };

  const handleInsertCaption = () => {
    if (disabled) return;
    const res = insertWordCaption(session.ydoc, parentStoryId, tableBlockId, {
      sequenceName: "Table",
      label: t["com.myoxus.editor.slash.table"](),
      separator: ": ",
      captionText: "",
      origin: session.localOrigin,
    });
    scheduleFocusStoryBlock(parentStoryId, res.blockId, true);
  };

  const parsedSplitCols = Number.parseInt(splitCols, 10);
  const parsedSplitRows = Number.parseInt(splitRows, 10);
  const splitValid =
    Number.isFinite(parsedSplitCols) &&
    Number.isFinite(parsedSplitRows) &&
    parsedSplitCols >= 1 &&
    parsedSplitCols <= 8 &&
    parsedSplitRows >= 1 &&
    parsedSplitRows <= 8 &&
    !(parsedSplitCols === 1 && parsedSplitRows === 1) &&
    !(
      anchorRowSpan > 1 &&
      parsedSplitRows > 1 &&
      anchorRowSpan % parsedSplitRows !== 0
    );

  return (
    <ToolbarRibbonRow band="primary" data-testid="text-doc-ribbon-table">
      <ToolbarScrollGroup>
        <ToolbarRibbonGroup
          label={t["com.myoxus.text-doc.table.group.rows-cols"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="small"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.editor.table.insert-above"]()}
                tooltip={t["com.myoxus.editor.table.insert-above"]()}
                data-testid="text-doc-table-insert-above"
                onMouseDown={keepEditorFocus}
                onClick={() => handleInsertRow("above")}
              >
                <InsertAboveIcon />
              </IconButton>
              <IconButton
                size="small"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.editor.table.insert-below"]()}
                tooltip={t["com.myoxus.editor.table.insert-below"]()}
                data-testid="text-doc-table-insert-below"
                onMouseDown={keepEditorFocus}
                onClick={() => handleInsertRow("below")}
              >
                <InsertBelowIcon />
              </IconButton>
              <IconButton
                size="small"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.editor.table.insert-left"]()}
                tooltip={t["com.myoxus.editor.table.insert-left"]()}
                data-testid="text-doc-table-insert-left"
                onMouseDown={keepEditorFocus}
                onClick={() => handleInsertCol("left")}
              >
                <InsertLeftIcon />
              </IconButton>
              <IconButton
                size="small"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.editor.table.insert-right"]()}
                tooltip={t["com.myoxus.editor.table.insert-right"]()}
                data-testid="text-doc-table-insert-right"
                onMouseDown={keepEditorFocus}
                onClick={() => handleInsertCol("right")}
              >
                <InsertRightIcon />
              </IconButton>
            </Group>

            <Group gap="2xs" wrap="nowrap">
              <Button
                size="compact"
                variant="plain"
                disabled={disabled || !canDeleteRow}
                data-testid="text-doc-table-delete-row"
                onMouseDown={keepEditorFocus}
                onClick={handleDeleteRow}
              >
                {t["com.myoxus.text-doc.table.delete-row"]()}
              </Button>
              <Button
                size="compact"
                variant="plain"
                disabled={disabled || !canDeleteCol}
                data-testid="text-doc-table-delete-col"
                onMouseDown={keepEditorFocus}
                onClick={handleDeleteCol}
              >
                {t["com.myoxus.text-doc.table.delete-column"]()}
              </Button>
              <IconButton
                size="small"
                variant="plain"
                disabled={disabled || snapshot.gridCols.length < 2}
                aria-label={t["com.myoxus.editor.table.distribute-columns"]()}
                tooltip={t["com.myoxus.editor.table.distribute-columns"]()}
                data-testid="text-doc-table-distribute-cols"
                onMouseDown={keepEditorFocus}
                onClick={handleDistributeColumns}
              >
                <DistributeHorizontalIcon />
              </IconButton>
              <IconButton
                size="small"
                variant="plain"
                disabled={disabled}
                aria-label={t["com.myoxus.text-doc.table.delete-table"]()}
                tooltip={t["com.myoxus.text-doc.table.delete-table"]()}
                data-testid="text-doc-table-delete-table"
                onMouseDown={keepEditorFocus}
                onClick={handleDeleteTable}
              >
                <DeleteIcon />
              </IconButton>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup
          label={t["com.myoxus.text-doc.table.group.merge"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <Button
                size="compact"
                variant="plain"
                prefix={<TableIcon />}
                disabled={disabled || !isMultiCell}
                data-testid="text-doc-table-merge-cells"
                onMouseDown={keepEditorFocus}
                onClick={handleMergeCells}
              >
                {t["com.myoxus.editor.table.merge-cells"]()}
              </Button>
            </Group>

            <Group gap="2xs" wrap="nowrap">
              <Popover
                open={splitOpen && !disabled}
                onOpenChange={(next) => {
                  if (!disabled) setSplitOpen(next);
                }}
                trapFocus={false}
                returnFocus={false}
                clickOutsideCapture
              >
                <PopoverTarget>
                  <Button
                    size="compact"
                    variant="plain"
                    prefix={<SplitViewIcon />}
                    disabled={disabled}
                    data-testid="text-doc-table-split-cell-btn"
                    onMouseDown={keepEditorFocus}
                    onClick={() => {
                      if (disabled) return;
                      if (!splitOpen) {
                        setSplitCols(
                          anchorCell.colSpan > 1
                            ? String(anchorCell.colSpan)
                            : "2",
                        );
                        setSplitRows(String(Math.max(1, anchorRowSpan)));
                      }
                      setSplitOpen((prev) => !prev);
                    }}
                  >
                    {t["com.myoxus.text-doc.table.split-cell"]()}
                  </Button>
                </PopoverTarget>
                <PopoverContent data-testid="text-doc-table-split-popover">
                  <Stack gap="xs" p="xs">
                    <MyoxusText typographySlot="label-compact">
                      {t["com.myoxus.text-doc.table.split-cell"]()}
                    </MyoxusText>
                    <Group gap="xs" wrap="nowrap">
                      <Input
                        type="number"
                        size="default"
                        min={1}
                        max={8}
                        label={t["com.myoxus.text-doc.table.cols-label"]()}
                        value={splitCols}
                        data-testid="text-doc-table-split-cols"
                        onChange={setSplitCols}
                      />
                      <Input
                        type="number"
                        size="default"
                        min={1}
                        max={8}
                        label={t["com.myoxus.text-doc.table.rows-label"]()}
                        value={splitRows}
                        data-testid="text-doc-table-split-rows"
                        onChange={setSplitRows}
                      />
                    </Group>
                    <Group justify="flex-end" gap="xs">
                      <Button
                        size="compact"
                        variant="secondary"
                        onClick={() => setSplitOpen(false)}
                      >
                        {t["Cancel"]()}
                      </Button>
                      <Button
                        size="compact"
                        variant="primary"
                        disabled={!splitValid}
                        data-testid="text-doc-table-split-apply"
                        onClick={handleSplitCell}
                      >
                        {t["Apply"]()}
                      </Button>
                    </Group>
                  </Stack>
                </PopoverContent>
              </Popover>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup
          label={t["com.myoxus.text-doc.table.group.alignment"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <IconButton
                size="small"
                variant={currentVAlign === "top" ? "soft" : "plain"}
                aria-pressed={currentVAlign === "top"}
                disabled={disabled}
                aria-label={t[
                  "com.myoxus.text-doc.layout.page-setup.valign-top"
                ]()}
                tooltip={t[
                  "com.myoxus.text-doc.layout.page-setup.valign-top"
                ]()}
                data-testid="text-doc-table-valign-top"
                onMouseDown={keepEditorFocus}
                onClick={() => handleSetCellVAlign("top")}
              >
                <AlignTopIcon />
              </IconButton>
              <IconButton
                size="small"
                variant={currentVAlign === "center" ? "soft" : "plain"}
                aria-pressed={currentVAlign === "center"}
                disabled={disabled}
                aria-label={t[
                  "com.myoxus.text-doc.layout.page-setup.valign-center"
                ]()}
                tooltip={t[
                  "com.myoxus.text-doc.layout.page-setup.valign-center"
                ]()}
                data-testid="text-doc-table-valign-center"
                onMouseDown={keepEditorFocus}
                onClick={() => handleSetCellVAlign("center")}
              >
                <AlignVerticalCenterIcon />
              </IconButton>
              <IconButton
                size="small"
                variant={currentVAlign === "bottom" ? "soft" : "plain"}
                aria-pressed={currentVAlign === "bottom"}
                disabled={disabled}
                aria-label={t[
                  "com.myoxus.text-doc.layout.page-setup.valign-bottom"
                ]()}
                tooltip={t[
                  "com.myoxus.text-doc.layout.page-setup.valign-bottom"
                ]()}
                data-testid="text-doc-table-valign-bottom"
                onMouseDown={keepEditorFocus}
                onClick={() => handleSetCellVAlign("bottom")}
              >
                <AlignBottomIcon />
              </IconButton>
              <Divider orientation="vertical" />
              <Group
                role="group"
                aria-label={t["com.myoxus.text-doc.table.table-align"]()}
                gap="2xs"
                wrap="nowrap"
              >
                <IconButton
                  size="small"
                  variant={currentTableAlign === "left" ? "soft" : "plain"}
                  aria-pressed={currentTableAlign === "left"}
                  disabled={disabled}
                  aria-label={t["com.myoxus.editor.toolbar.align-left"]()}
                  tooltip={t["com.myoxus.editor.toolbar.align-left"]()}
                  data-testid="text-doc-table-align-left"
                  onMouseDown={keepEditorFocus}
                  onClick={() => handleSetTableAlign("left")}
                >
                  <AlignLeftIcon />
                </IconButton>
                <IconButton
                  size="small"
                  variant={currentTableAlign === "center" ? "soft" : "plain"}
                  aria-pressed={currentTableAlign === "center"}
                  disabled={disabled}
                  aria-label={t["com.myoxus.editor.toolbar.align-center"]()}
                  tooltip={t["com.myoxus.editor.toolbar.align-center"]()}
                  data-testid="text-doc-table-align-center"
                  onMouseDown={keepEditorFocus}
                  onClick={() => handleSetTableAlign("center")}
                >
                  <AlignHorizontalCenterIcon />
                </IconButton>
                <IconButton
                  size="small"
                  variant={currentTableAlign === "right" ? "soft" : "plain"}
                  aria-pressed={currentTableAlign === "right"}
                  disabled={disabled}
                  aria-label={t["com.myoxus.editor.toolbar.align-right"]()}
                  tooltip={t["com.myoxus.editor.toolbar.align-right"]()}
                  data-testid="text-doc-table-align-right"
                  onMouseDown={keepEditorFocus}
                  onClick={() => handleSetTableAlign("right")}
                >
                  <AlignRightIcon />
                </IconButton>
              </Group>
            </Group>

            <Group gap="2xs" wrap="nowrap">
              <Menu
                rootOptions={{ returnFocus: false, clickOutsideCapture: true }}
                items={
                  <>
                    {PADDING_PRESETS.map((preset) => (
                      <MenuItem
                        key={preset.id}
                        data-testid={`text-doc-table-padding-${preset.id}`}
                        onSelect={() => handleApplyPadding(preset.margins)}
                      >
                        {preset.id === "compact"
                          ? t["com.myoxus.editor.table.density.compact"]()
                          : preset.id === "normal"
                            ? t["com.myoxus.editor.table.density.normal"]()
                            : preset.id === "spacious"
                              ? t[
                                  "com.myoxus.text-doc.table.padding-spacious"
                                ]()
                              : t["com.myoxus.text-doc.table.padding-none"]()}
                      </MenuItem>
                    ))}
                  </>
                }
              >
                <Button
                  size="compact"
                  variant="plain"
                  disabled={disabled}
                  data-testid="text-doc-table-padding-menu"
                  onMouseDown={keepEditorFocus}
                >
                  {t["com.myoxus.text-doc.table.cell-padding"]()}
                </Button>
              </Menu>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup
          label={t["com.myoxus.text-doc.table.group.borders-shading"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <Popover
                open={shadingOpen && !disabled}
                onOpenChange={(next) => {
                  if (!disabled) setShadingOpen(next);
                }}
                trapFocus={false}
                returnFocus={false}
                clickOutsideCapture
              >
                <PopoverTarget>
                  <Button
                    size="compact"
                    variant="plain"
                    prefix={
                      <span
                        className="text-doc-swatch-indicator-icon"
                        style={
                          currentShadingHex
                            ? ({
                                "--word-swatch-bg": currentShadingHex,
                              } as CssVarsStyle)
                            : undefined
                        }
                      >
                        <PaletteIcon />
                      </span>
                    }
                    disabled={disabled}
                    data-testid="text-doc-table-shading-btn"
                    onMouseDown={keepEditorFocus}
                    onClick={() => {
                      if (!disabled) setShadingOpen((prev) => !prev);
                    }}
                  >
                    {t["com.myoxus.text-doc.table.cell-shading"]()}
                  </Button>
                </PopoverTarget>
                <PopoverContent data-testid="text-doc-table-shading-popover">
                  <Stack gap="xs" p="xs">
                    <div className="text-doc-color-matrix">
                      {themeSwatches.map((row, rIdx) => (
                        <div key={rIdx} className="text-doc-color-row">
                          {row.map((swatch) => {
                            const isSelected = selectedSwatchKey === swatch.key;
                            return (
                              <button
                                key={swatch.key}
                                type="button"
                                className="text-doc-color-swatch"
                                style={
                                  {
                                    "--word-swatch-bg": swatch.hex,
                                  } as CssVarsStyle
                                }
                                aria-label={swatch.label}
                                aria-pressed={isSelected}
                                data-testid={`text-doc-table-shade-${rIdx}-${swatch.key.split(":")[1]}`}
                                onClick={() =>
                                  handleApplyCellShading(swatch.rgb, swatch.key)
                                }
                              />
                            );
                          })}
                        </div>
                      ))}
                    </div>
                    <Button
                      size="compact"
                      variant="secondary"
                      data-testid="text-doc-table-shade-none"
                      onClick={() => handleApplyCellShading(null, null)}
                    >
                      {t["com.myoxus.text-doc.ribbon.no-shading"]()}
                    </Button>
                  </Stack>
                </PopoverContent>
              </Popover>

              <Menu
                rootOptions={{ returnFocus: false, clickOutsideCapture: true }}
                items={
                  <>
                    <MenuItem
                      data-testid="text-doc-table-borders-all"
                      onSelect={() => handleApplyTableBorders("all")}
                    >
                      {t["com.myoxus.text-doc.table.borders.all"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="text-doc-table-borders-outside"
                      onSelect={() => handleApplyTableBorders("outside")}
                    >
                      {t["com.myoxus.text-doc.table.borders.outside"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="text-doc-table-borders-horizontal"
                      onSelect={() => handleApplyTableBorders("horizontal")}
                    >
                      {t["com.myoxus.text-doc.table.borders.horizontal"]()}
                    </MenuItem>
                    <MenuSeparator />
                    <MenuItem
                      data-testid="text-doc-table-borders-none"
                      onSelect={() => handleApplyTableBorders("none")}
                    >
                      {t["com.myoxus.text-doc.layout.page-borders.none"]()}
                    </MenuItem>
                  </>
                }
              >
                <Button
                  size="compact"
                  variant="plain"
                  prefix={<GridIcon />}
                  disabled={disabled}
                  data-testid="text-doc-table-borders-menu"
                  onMouseDown={keepEditorFocus}
                >
                  {t["com.myoxus.text-doc.table.borders.table-label"]()}
                </Button>
              </Menu>
            </Group>

            <Group gap="2xs" wrap="nowrap">
              <Menu
                rootOptions={{ returnFocus: false, clickOutsideCapture: true }}
                items={
                  <>
                    <MenuItem
                      data-testid="text-doc-cell-borders-all"
                      onSelect={() => handleApplyCellBorders("all")}
                    >
                      {t["com.myoxus.text-doc.table.borders.all"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="text-doc-cell-borders-top"
                      onSelect={() => handleApplyCellBorders("top")}
                    >
                      {t["com.myoxus.text-doc.table.borders.top"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="text-doc-cell-borders-bottom"
                      onSelect={() => handleApplyCellBorders("bottom")}
                    >
                      {t["com.myoxus.text-doc.table.borders.bottom"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="text-doc-cell-borders-left"
                      onSelect={() => handleApplyCellBorders("left")}
                    >
                      {t["com.myoxus.text-doc.table.borders.left"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="text-doc-cell-borders-right"
                      onSelect={() => handleApplyCellBorders("right")}
                    >
                      {t["com.myoxus.text-doc.table.borders.right"]()}
                    </MenuItem>
                    <MenuSeparator />
                    <MenuItem
                      data-testid="text-doc-cell-borders-none"
                      onSelect={() => handleApplyCellBorders("none")}
                    >
                      {t["com.myoxus.text-doc.layout.page-borders.none"]()}
                    </MenuItem>
                  </>
                }
              >
                <Button
                  size="compact"
                  variant="plain"
                  disabled={disabled}
                  data-testid="text-doc-cell-borders-menu"
                  onMouseDown={keepEditorFocus}
                >
                  {t["com.myoxus.text-doc.table.borders.cell-label"]()}
                </Button>
              </Menu>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup
          label={t["com.myoxus.text-doc.table.group.options"]()}
        >
          <Stack gap="2xs">
            <Group gap="2xs" wrap="nowrap">
              <Button
                size="compact"
                variant={allSelectedRowsHeader ? "secondary" : "plain"}
                aria-pressed={allSelectedRowsHeader}
                prefix={<HeaderRowIcon />}
                disabled={disabled}
                data-testid="text-doc-table-repeat-header"
                onMouseDown={keepEditorFocus}
                onClick={handleToggleHeaderRow}
              >
                {t["com.myoxus.text-doc.table.repeat-header"]()}
              </Button>
              <Button
                size="compact"
                variant={allSelectedRowsCantSplit ? "secondary" : "plain"}
                aria-pressed={allSelectedRowsCantSplit}
                prefix={<LockIcon />}
                disabled={disabled}
                data-testid="text-doc-table-cant-split"
                onMouseDown={keepEditorFocus}
                onClick={handleToggleCantSplit}
              >
                {t["com.myoxus.text-doc.table.cant-split"]()}
              </Button>
            </Group>

            <Group gap="2xs" wrap="nowrap">
              <Button
                size="compact"
                variant="plain"
                prefix={<CaptionIcon />}
                disabled={disabled}
                data-testid="text-doc-table-insert-caption"
                onMouseDown={keepEditorFocus}
                onClick={handleInsertCaption}
              >
                {t["com.myoxus.text-doc.table.caption-insert"]()}
              </Button>
            </Group>
          </Stack>
        </ToolbarRibbonGroup>
      </ToolbarScrollGroup>
    </ToolbarRibbonRow>
  );
}
