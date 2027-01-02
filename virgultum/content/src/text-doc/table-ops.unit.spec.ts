// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { describe, expect, test } from "vitest";
import * as Y from "yjs";

import {
  BODY_STORY_ID,
  CELL_STORY_PREFIX,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  TEXT_DOC_MAX_TABLE_COLS,
  TEXT_DOC_MAX_TABLE_DEPTH,
  TEXT_DOC_MAX_TABLE_ROWS,
} from "./story-ops";
import { TextDocSession } from "./session";
import {
  deleteTable,
  deleteTableColumn,
  deleteTableRow,
  ensureCellStoryTrailingParagraph,
  getTableBlockMap,
  getTableNestingDepth,
  insertTable,
  insertTableColumn,
  insertTableRow,
  makeTableCellKey,
  mergeTableCells,
  readTableSnapshot,
  reconcileTableGrid,
  resolveVerticalMergeExtent,
  setCellBorders,
  setCellMargins,
  setCellShading,
  setColumnWidth,
  setRowCantSplit,
  setRowGridAfter,
  setRowGridBefore,
  setRowHeader,
  setRowProps,
  setTableBorders,
  setTableCellMargins,
  setTableProps,
  setTableShading,
  splitTableCell,
  type TextDocTableSnapshot,
} from "./table-ops";

function syncPeers(docA: Y.Doc, docB: Y.Doc): void {
  const svA = Y.encodeStateVector(docA);
  const svB = Y.encodeStateVector(docB);
  Y.applyUpdate(docA, Y.encodeStateAsUpdate(docB, svA), "sync");
  Y.applyUpdate(docB, Y.encodeStateAsUpdate(docA, svB), "sync");
}

function loadGoldenBytes(name: string): Uint8Array {
  const dir = resolve(process.cwd(), "build/fixtures/contracts/text-doc");
  return new Uint8Array(readFileSync(resolve(dir, `${name}.yjs`)));
}

function assertValidTableInvariants(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
): TextDocTableSnapshot {
  const snap = readTableSnapshot(ydoc, storyId, blockId);
  expect(snap).toBeDefined();
  const table = snap!;

  expect(table.gridCols.length).toBeGreaterThanOrEqual(1);
  expect(table.gridCols.length).toBeLessThanOrEqual(TEXT_DOC_MAX_TABLE_COLS);
  expect(table.rows.length).toBeGreaterThanOrEqual(1);
  expect(table.rows.length).toBeLessThanOrEqual(TEXT_DOC_MAX_TABLE_ROWS);

  for (let r = 0; r < table.rows.length; r++) {
    const row = table.rows[r];
    const rowCells = table.cellsByRow.get(row.rowId) ?? [];
    const gridBefore = row.props?.gridBefore ?? 0;
    const gridAfter = row.props?.gridAfter ?? 0;
    const activeEnd = table.gridCols.length - gridAfter;

    // Every cell key must match `"{rowId}:{startColId}"`
    for (const cell of rowCells) {
      expect(cell.key).toBe(makeTableCellKey(cell.rowId, cell.startColId));
      expect(cell.rowId).toBe(row.rowId);
      expect(cell.storyId.startsWith(CELL_STORY_PREFIX)).toBe(true);

      // Trailing empty paragraph invariant per cell
      const cellBlocks = listOrderedStoryBlocks(ydoc, cell.storyId);
      expect(cellBlocks.length).toBeGreaterThanOrEqual(1);
      expect(cellBlocks[cellBlocks.length - 1].kind).toBe("para");

      // Valid vmerge chains
      if (cell.vmerge === "continue") {
        expect(r).toBeGreaterThan(0);
        const above = table.grid[r - 1]?.[cell.startColIndex];
        expect(above).not.toBeNull();
        expect(above?.startColIndex).toBe(cell.startColIndex);
        expect(above?.endColIndex).toBe(cell.endColIndex);
        expect(
          above?.vmerge === "restart" || above?.vmerge === "continue",
        ).toBe(true);
      }
    }

    // No gaps inside `[gridBefore .. activeEnd)` and null outside it
    for (let c = 0; c < table.gridCols.length; c++) {
      if (c < gridBefore || c >= activeEnd) {
        expect(table.grid[r][c]).toBeNull();
      } else {
        expect(table.grid[r][c]).not.toBeNull();
      }
    }
  }

  return table;
}

function snapshotComparableView(ydoc: Y.Doc, snap: TextDocTableSnapshot) {
  return {
    colIds: snap.gridCols.map((c) => c.colId),
    colWidths: snap.gridCols.map((c) => Number(c.width.toFixed(4))),
    rowIds: snap.rows.map((r) => r.rowId),
    rowProps: snap.rows.map((r) => r.props ?? null),
    grid: snap.grid.map((row) =>
      row.map((cell) =>
        cell
          ? {
              key: cell.key,
              startColId: cell.startColId,
              endColId: cell.endColId,
              vmerge: cell.vmerge,
              storyId: cell.storyId,
              text: listOrderedStoryBlocks(ydoc, cell.storyId)
                .map((b) => (b.kind === "para" ? b.text.toString() : "<table>"))
                .join("\n"),
            }
          : null,
      ),
    ),
  };
}

describe("TextDoc OOXML table-ops CRDT", () => {
  test("creates tables, manages row/column insert & delete, and tracks TextDocSession undo/redo", () => {
    const ydoc = new Y.Doc();
    const session = new TextDocSession(ydoc, undefined, {
      captureTimeoutMs: 0,
    });

    const tbl = insertTable(session, BODY_STORY_ID, {
      rows: 2,
      cols: 3,
      width: 300,
    });
    expect(tbl.colIds).toHaveLength(3);
    expect(tbl.rowIds).toHaveLength(2);
    expect(tbl.cellKeys).toHaveLength(6);

    const snap0 = assertValidTableInvariants(ydoc, BODY_STORY_ID, tbl.blockId);
    expect(snap0.gridCols.map((c) => c.width)).toEqual([100, 100, 100]);

    // Write cell text into (0, 0)
    const firstCellStory = tbl.cellStoryIds[0];
    const firstParaId = listOrderedStoryBlocks(ydoc, firstCellStory)[0].blockId;
    insertTextInParagraph(
      ydoc,
      firstCellStory,
      firstParaId,
      0,
      "Header A",
      undefined,
      session.localOrigin,
    );
    expect(session.getPlainText(BODY_STORY_ID)).toContain("Header A");

    // Insert row in middle & verify fractional order sorting
    const midRow = insertTableRow(session, BODY_STORY_ID, tbl.blockId, {
      afterRowId: tbl.rowIds[0],
    });
    expect(midRow).not.toBeNull();
    const snap1 = assertValidTableInvariants(ydoc, BODY_STORY_ID, tbl.blockId);
    expect(snap1.rows.map((r) => r.rowId)).toEqual([
      tbl.rowIds[0],
      midRow!.rowId,
      tbl.rowIds[1],
    ]);

    // Insert column at index 1
    const midCol = insertTableColumn(session, BODY_STORY_ID, tbl.blockId, {
      beforeColId: tbl.colIds[1],
      width: 50,
    });
    expect(midCol).not.toBeNull();
    const snap2 = assertValidTableInvariants(ydoc, BODY_STORY_ID, tbl.blockId);
    expect(snap2.gridCols.map((c) => c.colId)).toEqual([
      tbl.colIds[0],
      midCol!.colId,
      tbl.colIds[1],
      tbl.colIds[2],
    ]);

    // Delete inserted column and row
    expect(
      deleteTableColumn(session, BODY_STORY_ID, tbl.blockId, midCol!.colId),
    ).toBe(true);
    expect(
      deleteTableRow(session, BODY_STORY_ID, tbl.blockId, midRow!.rowId),
    ).toBe(true);
    const snap3 = assertValidTableInvariants(ydoc, BODY_STORY_ID, tbl.blockId);
    expect(snap3.gridCols.map((c) => c.colId)).toEqual(tbl.colIds);
    expect(snap3.rows.map((r) => r.rowId)).toEqual(tbl.rowIds);

    // Undo restores deleted row, redo deletes it again
    expect(session.canUndo()).toBe(true);
    expect(session.undo()).toBe(true);
    expect(
      readTableSnapshot(session, BODY_STORY_ID, tbl.blockId)!.rows,
    ).toHaveLength(3);
    expect(session.redo()).toBe(true);
    expect(
      readTableSnapshot(session, BODY_STORY_ID, tbl.blockId)!.rows,
    ).toHaveLength(2);

    // Cannot delete the last remaining column
    expect(
      deleteTableColumn(session, BODY_STORY_ID, tbl.blockId, tbl.colIds[0]),
    ).toBe(true);
    expect(
      deleteTableColumn(session, BODY_STORY_ID, tbl.blockId, tbl.colIds[1]),
    ).toBe(true);
    expect(
      deleteTableColumn(session, BODY_STORY_ID, tbl.blockId, tbl.colIds[2]),
    ).toBe(false);

    // Readonly session blocks writes
    session.setReadonly(true);
    expect(() =>
      setTableShading(session, BODY_STORY_ID, tbl.blockId, [255, 0, 0]),
    ).toThrow("TextDocSession is readonly");

    session.dispose();
  });

  test("handles endColId + vmerge cell merge, gridCols refinement on split, and deleteRow vmerge promotion", () => {
    const ydoc = new Y.Doc();
    const tbl = insertTable(ydoc, BODY_STORY_ID, {
      rows: 3,
      cols: 2,
      colWidths: [120, 120],
    });

    // Put text in (0,0), (0,1), and (1,0) before merging
    const putText = (r: number, c: number, text: string) => {
      const snap = readTableSnapshot(ydoc, BODY_STORY_ID, tbl.blockId)!;
      const cell = snap.grid[r][c]!;
      const pid = listOrderedStoryBlocks(ydoc, cell.storyId)[0].blockId;
      insertTextInParagraph(ydoc, cell.storyId, pid, 0, text);
    };
    putText(0, 0, "TopLeft");
    putText(0, 1, "TopRight");
    putText(1, 0, "MidLeft");

    // Merge rectangle (0..1, 0..1) -> single merged cell across 2x2
    const merged = mergeTableCells(ydoc, BODY_STORY_ID, tbl.blockId, {
      startRowId: tbl.rowIds[0],
      endRowId: tbl.rowIds[1],
      startColId: tbl.colIds[0],
      endColId: tbl.colIds[1],
    });
    expect(merged).not.toBeNull();
    expect(merged!.vmerge).toBe("restart");
    expect(merged!.startColId).toBe(tbl.colIds[0]);
    expect(merged!.endColId).toBe(tbl.colIds[1]);

    const afterMerge = assertValidTableInvariants(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
    );
    expect(afterMerge.grid[0][0]?.colSpan).toBe(2);
    expect(afterMerge.grid[1][0]?.vmerge).toBe("continue");
    expect(afterMerge.grid[1][0]?.endColId).toBe(tbl.colIds[1]);
    expect(
      listOrderedStoryBlocks(ydoc, merged!.storyId).map((b) =>
        b.kind === "para" ? b.text.toString() : "",
      ),
    ).toEqual(["TopLeft", "TopRight", "MidLeft"]);

    // Insert a column INSIDE the horizontal span -> span automatically widens across new col!
    const innerCol = insertTableColumn(ydoc, BODY_STORY_ID, tbl.blockId, {
      afterColId: tbl.colIds[0],
      width: 60,
    });
    expect(innerCol).not.toBeNull();
    const afterColInsert = assertValidTableInvariants(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
    );
    expect(afterColInsert.grid[0][1]?.key).toBe(merged!.anchorKey);
    expect(afterColInsert.grid[0][1]?.colSpan).toBe(3);
    expect(afterColInsert.grid[2]).toHaveLength(3);

    // Split cell (2, 0) into 2 cols horizontally -> refines gridCols[0] (120 -> 60 + 60)
    // and widens cells above in rows 0 and 1 without shifting columns!
    const splitHoriz = splitTableCell(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
      tbl.rowIds[2],
      tbl.colIds[0],
      { cols: 2, rows: 1 },
    );
    expect(splitHoriz).not.toBeNull();
    expect(splitHoriz!.createdColIds).toHaveLength(1);
    const afterHorizSplit = assertValidTableInvariants(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
    );
    expect(afterHorizSplit.gridCols.map((c) => c.width)).toEqual([
      60, 60, 60, 120,
    ]);
    // Unsplit cell in row 2 at last column keeps exact width 120 & position at col index 3
    expect(afterHorizSplit.grid[2][3]?.startColId).toBe(tbl.colIds[1]);
    expect(afterHorizSplit.grid[2][3]?.colSpan).toBe(1);

    // Split cell (2, 3) into 2x2 -> inserts 1 row and merges sibling cells vertically
    const split2d = splitTableCell(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
      tbl.rowIds[2],
      tbl.colIds[1],
      { cols: 2, rows: 2 },
    );
    expect(split2d).not.toBeNull();
    expect(split2d!.createdRowIds).toHaveLength(1);
    expect(split2d!.createdColIds).toHaveLength(1);
    const after2d = assertValidTableInvariants(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
    );
    expect(after2d.rows).toHaveLength(4);
    expect(after2d.gridCols.map((c) => c.width)).toEqual([60, 60, 60, 60, 60]);

    // Regrouping a 2-row merged cell into 3 rows must fail cleanly without mutation
    expect(
      splitTableCell(
        ydoc,
        BODY_STORY_ID,
        tbl.blockId,
        tbl.rowIds[0],
        tbl.colIds[0],
        { cols: 1, rows: 3 },
      ),
    ).toBeNull();

    // Deleting row 0 promotes row 1's `vmerge: "continue"` to `"none"` (since row 2 doesn't continue)
    expect(
      deleteTableRow(ydoc, BODY_STORY_ID, tbl.blockId, tbl.rowIds[0]),
    ).toBe(true);
    const afterDeleteRow0 = assertValidTableInvariants(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
    );
    expect(afterDeleteRow0.grid[0][0]?.vmerge).toBe("none");
    expect(resolveVerticalMergeExtent(afterDeleteRow0, 0, 0)).toEqual({
      topRowIndex: 0,
      rowCount: 1,
    });
  });

  test("applies table, row, and cell borders, shading, margins, tblHeader, cantSplit, and ragged rows", () => {
    const ydoc = new Y.Doc();
    const tbl = insertTable(ydoc, BODY_STORY_ID, {
      rows: 3,
      cols: 4,
      width: 400,
    });

    setTableProps(ydoc, BODY_STORY_ID, tbl.blockId, {
      align: "center",
      fixed: true,
    });
    setTableBorders(ydoc, BODY_STORY_ID, tbl.blockId, {
      top: { style: "single", width: 1, color: [10, 20, 30] },
      insideV: { style: "dashed", width: 0.5, color: [40, 50, 60] },
    });
    setTableShading(ydoc, BODY_STORY_ID, tbl.blockId, [245, 245, 245]);
    setTableCellMargins(ydoc, BODY_STORY_ID, tbl.blockId, [4, 6, 4, 6]);

    setRowHeader(ydoc, BODY_STORY_ID, tbl.blockId, tbl.rowIds[0], true);
    setRowCantSplit(ydoc, BODY_STORY_ID, tbl.blockId, tbl.rowIds[0], true);
    setRowProps(ydoc, BODY_STORY_ID, tbl.blockId, tbl.rowIds[0], {
      height: 24,
      heightRule: "exact",
    });

    setCellBorders(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
      tbl.rowIds[0],
      tbl.colIds[0],
      {
        bottom: { style: "double", width: 1.5, color: [0, 0, 0] },
      },
    );
    setCellShading(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
      tbl.rowIds[0],
      tbl.colIds[0],
      [254, 243, 161],
    );
    setCellMargins(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
      tbl.rowIds[0],
      tbl.colIds[0],
      null,
      [8, null, 8, null],
    );
    setColumnWidth(ydoc, BODY_STORY_ID, tbl.blockId, tbl.colIds[0], 150);

    // Ragged row 1: gridBefore = 1, gridAfter = 1 -> 2 active cells at cols[1..2]
    setRowGridBefore(ydoc, BODY_STORY_ID, tbl.blockId, tbl.rowIds[1], 1, 150);
    setRowGridAfter(ydoc, BODY_STORY_ID, tbl.blockId, tbl.rowIds[1], 1, 100);

    const snap = assertValidTableInvariants(ydoc, BODY_STORY_ID, tbl.blockId);
    expect(snap.props?.align).toBe("center");
    expect(snap.props?.fixed).toBe(true);
    expect(snap.props?.borders?.inside_v?.style).toBe("dashed");
    expect(snap.props?.shading).toEqual([245, 245, 245]);
    expect(snap.props?.cellMargins).toEqual([4, 6, 4, 6]);
    expect(snap.rows[0].props?.header).toBe(true);
    expect(snap.rows[0].props?.cantSplit).toBe(true);
    expect(snap.rows[0].props?.height).toBe(24);
    expect(snap.rows[0].props?.heightRule).toBe("exact");
    expect(snap.grid[0][0]?.props?.shading).toEqual([254, 243, 161]);
    expect(snap.grid[0][0]?.props?.partialMargins).toEqual([8, null, 8, null]);
    expect(snap.grid[0][0]?.props?.width).toBe(150);

    expect(snap.rows[1].props?.gridBefore).toBe(1);
    expect(snap.rows[1].props?.wBefore).toBe(150);
    expect(snap.rows[1].props?.gridAfter).toBe(1);
    expect(snap.rows[1].props?.wAfter).toBe(100);
    expect(snap.cellsByRow.get(tbl.rowIds[1])).toHaveLength(2);
    expect(snap.grid[1][0]).toBeNull();
    expect(snap.grid[1][1]?.startColId).toBe(tbl.colIds[1]);
    expect(snap.grid[1][2]?.startColId).toBe(tbl.colIds[2]);
    expect(snap.grid[1][3]).toBeNull();

    // `reconcileTableGrid` must respect ragged rows and leave them untouched!
    expect(reconcileTableGrid(ydoc, BODY_STORY_ID, tbl.blockId)).toEqual({
      repaired: false,
    });

    // Inserting column before gridBefore increments gridBefore cleanly
    const leadCol = insertTableColumn(ydoc, BODY_STORY_ID, tbl.blockId, {
      atIndex: 0,
      width: 50,
    });
    expect(leadCol).not.toBeNull();
    const afterLeadInsert = assertValidTableInvariants(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
    );
    expect(afterLeadInsert.rows[1].props?.gridBefore).toBe(2);
    expect(afterLeadInsert.rows[1].props?.gridAfter).toBe(1);

    // Deleting that leading column decrements gridBefore back to 1
    expect(
      deleteTableColumn(ydoc, BODY_STORY_ID, tbl.blockId, leadCol!.colId),
    ).toBe(true);
    const afterLeadDelete = assertValidTableInvariants(
      ydoc,
      BODY_STORY_ID,
      tbl.blockId,
    );
    expect(afterLeadDelete.rows[1].props?.gridBefore).toBe(1);
  });

  test("adjusts ragged row bounds in mergeTableCells and promotes orphaned vmerge continue cells", () => {
    // 1. Ragged-row mergeTableCells adjusts gridBefore/gridAfter cleanly to cover [lo..hi]
    const docMerge = new Y.Doc();
    const tblMerge = insertTable(docMerge, BODY_STORY_ID, {
      rows: 3,
      cols: 4,
    });
    setRowGridBefore(
      docMerge,
      BODY_STORY_ID,
      tblMerge.blockId,
      tblMerge.rowIds[1],
      2,
    );
    setRowGridAfter(
      docMerge,
      BODY_STORY_ID,
      tblMerge.blockId,
      tblMerge.rowIds[2],
      2,
    );
    expect(
      mergeTableCells(docMerge, BODY_STORY_ID, tblMerge.blockId, {
        startRowId: tblMerge.rowIds[0],
        endRowId: tblMerge.rowIds[1],
        startColId: tblMerge.colIds[0],
        endColId: tblMerge.colIds[1],
      }),
    ).not.toBeNull();
    expect(
      mergeTableCells(docMerge, BODY_STORY_ID, tblMerge.blockId, {
        startRowId: tblMerge.rowIds[0],
        endRowId: tblMerge.rowIds[2],
        startColId: tblMerge.colIds[2],
        endColId: tblMerge.colIds[3],
      }),
    ).not.toBeNull();
    const mergedSnap = assertValidTableInvariants(
      docMerge,
      BODY_STORY_ID,
      tblMerge.blockId,
    );
    expect(mergedSnap.rows[1].props?.gridBefore).toBeUndefined();
    expect(mergedSnap.rows[2].props?.gridAfter).toBeUndefined();
    expect(mergedSnap.grid[1][0]?.vmerge).toBe("continue");
    expect(mergedSnap.grid[2][2]?.vmerge).toBe("continue");
    expect(
      reconcileTableGrid(docMerge, BODY_STORY_ID, tblMerge.blockId),
    ).toEqual({ repaired: false });

    // 2. setRowGridBefore and setRowGridAfter promote orphaned vmerge: "continue" chains below
    const docRagged = new Y.Doc();
    const tblRagged = insertTable(docRagged, BODY_STORY_ID, {
      rows: 3,
      cols: 3,
    });
    mergeTableCells(docRagged, BODY_STORY_ID, tblRagged.blockId, {
      startRowId: tblRagged.rowIds[0],
      endRowId: tblRagged.rowIds[2],
      startColId: tblRagged.colIds[0],
      endColId: tblRagged.colIds[0],
    });
    mergeTableCells(docRagged, BODY_STORY_ID, tblRagged.blockId, {
      startRowId: tblRagged.rowIds[0],
      endRowId: tblRagged.rowIds[2],
      startColId: tblRagged.colIds[2],
      endColId: tblRagged.colIds[2],
    });

    setRowGridBefore(
      docRagged,
      BODY_STORY_ID,
      tblRagged.blockId,
      tblRagged.rowIds[0],
      1,
    );
    setRowGridAfter(
      docRagged,
      BODY_STORY_ID,
      tblRagged.blockId,
      tblRagged.rowIds[0],
      1,
    );
    const afterRaggedTrim = assertValidTableInvariants(
      docRagged,
      BODY_STORY_ID,
      tblRagged.blockId,
    );
    expect(afterRaggedTrim.grid[1][0]?.vmerge).toBe("restart");
    expect(afterRaggedTrim.grid[2][0]?.vmerge).toBe("continue");
    expect(afterRaggedTrim.grid[1][2]?.vmerge).toBe("restart");
    expect(afterRaggedTrim.grid[2][2]?.vmerge).toBe("continue");

    // 3. deleteTableColumn deleting a 1-cell row (rowCells.length <= 1) promotes surviving wide below cell
    const docColDel = new Y.Doc();
    const tblColDel = insertTable(docColDel, BODY_STORY_ID, {
      rows: 3,
      cols: 2,
    });
    setRowGridAfter(
      docColDel,
      BODY_STORY_ID,
      tblColDel.blockId,
      tblColDel.rowIds[0],
      1,
    );
    mergeTableCells(docColDel, BODY_STORY_ID, tblColDel.blockId, {
      startRowId: tblColDel.rowIds[1],
      endRowId: tblColDel.rowIds[2],
      startColId: tblColDel.colIds[0],
      endColId: tblColDel.colIds[1],
    });
    const colDelCells = getTableBlockMap(
      docColDel,
      BODY_STORY_ID,
      tblColDel.blockId,
    )!.get("cells") as Y.Map<unknown>;
    (
      colDelCells.get(
        makeTableCellKey(tblColDel.rowIds[0], tblColDel.colIds[0]),
      ) as Y.Map<unknown>
    ).set("vmerge", "restart");
    (
      colDelCells.get(
        makeTableCellKey(tblColDel.rowIds[1], tblColDel.colIds[0]),
      ) as Y.Map<unknown>
    ).set("vmerge", "continue");

    expect(
      deleteTableColumn(
        docColDel,
        BODY_STORY_ID,
        tblColDel.blockId,
        tblColDel.colIds[0],
      ),
    ).toBe(true);
    const afterColDel = assertValidTableInvariants(
      docColDel,
      BODY_STORY_ID,
      tblColDel.blockId,
    );
    expect(afterColDel.rows).toHaveLength(2);
    expect(afterColDel.grid[0][0]?.vmerge).toBe("restart");
    expect(afterColDel.grid[1][0]?.vmerge).toBe("continue");

    // 4. mergeTableCells detaches/promotes wide vmerge: "continue" cells below (endColIndex > hi)
    const docWideBelow = new Y.Doc();
    const tblWideBelow = insertTable(docWideBelow, BODY_STORY_ID, {
      rows: 4,
      cols: 3,
    });
    mergeTableCells(docWideBelow, BODY_STORY_ID, tblWideBelow.blockId, {
      startRowId: tblWideBelow.rowIds[1],
      endRowId: tblWideBelow.rowIds[3],
      startColId: tblWideBelow.colIds[1],
      endColId: tblWideBelow.colIds[2],
    });
    mergeTableCells(docWideBelow, BODY_STORY_ID, tblWideBelow.blockId, {
      startRowId: tblWideBelow.rowIds[0],
      endRowId: tblWideBelow.rowIds[1],
      startColId: tblWideBelow.colIds[0],
      endColId: tblWideBelow.colIds[1],
    });
    const afterWideBelow = assertValidTableInvariants(
      docWideBelow,
      BODY_STORY_ID,
      tblWideBelow.blockId,
    );
    expect(afterWideBelow.grid[2][1]?.vmerge).toBe("restart");
    expect(afterWideBelow.grid[3][1]?.vmerge).toBe("continue");
  });

  test("enforces nested table depth <= TEXT_DOC_MAX_TABLE_DEPTH (18), MAX_ROWS/MAX_COLS, and trailing paragraph invariant", () => {
    const ydoc = new Y.Doc();
    let currentStory = BODY_STORY_ID;
    let rootTableId = "";

    for (let depth = 1; depth <= TEXT_DOC_MAX_TABLE_DEPTH; depth++) {
      expect(getTableNestingDepth(ydoc, currentStory)).toBe(depth - 1);
      const inserted = insertTable(ydoc, currentStory, { rows: 1, cols: 1 });
      if (depth === 1) {
        rootTableId = inserted.blockId;
      }
      if (currentStory.startsWith(CELL_STORY_PREFIX)) {
        // Parent cell story must still end with a trailing paragraph block
        const blocks = listOrderedStoryBlocks(ydoc, currentStory);
        expect(blocks.length).toBeGreaterThanOrEqual(2);
        expect(blocks[blocks.length - 1].kind).toBe("para");
        expect(ensureCellStoryTrailingParagraph(ydoc, currentStory)).toBe(
          false,
        );
      }
      currentStory = inserted.cellStoryIds[0];
    }

    expect(getTableNestingDepth(ydoc, currentStory)).toBe(
      TEXT_DOC_MAX_TABLE_DEPTH,
    );
    expect(() => insertTable(ydoc, currentStory, { rows: 1, cols: 1 })).toThrow(
      `Table nesting depth cannot exceed ${TEXT_DOC_MAX_TABLE_DEPTH}`,
    );

    // Deleting root table recursively prunes all 18 nested `cell:*` stories
    const storiesMap = ydoc
      .getMap("myoxus:text-doc")
      .get("stories") as Y.Map<unknown>;
    expect(storiesMap.size).toBe(1 + TEXT_DOC_MAX_TABLE_DEPTH);
    expect(deleteTable(ydoc, BODY_STORY_ID, rootTableId)).toBe(true);
    expect(storiesMap.size).toBe(1);

    // MAX_COLS and MAX_ROWS enforcement
    const wide = insertTable(ydoc, BODY_STORY_ID, {
      rows: 1,
      cols: TEXT_DOC_MAX_TABLE_COLS + 10,
    });
    expect(wide.colIds).toHaveLength(TEXT_DOC_MAX_TABLE_COLS);
    expect(insertTableColumn(ydoc, BODY_STORY_ID, wide.blockId)).toBeNull();

    const tall = insertTable(ydoc, BODY_STORY_ID, {
      rows: TEXT_DOC_MAX_TABLE_ROWS + 10,
      cols: 1,
    });
    expect(tall.rowIds).toHaveLength(TEXT_DOC_MAX_TABLE_ROWS);
    expect(insertTableRow(ydoc, BODY_STORY_ID, tall.blockId)).toBeNull();
    expect(
      splitTableCell(
        ydoc,
        BODY_STORY_ID,
        tall.blockId,
        tall.rowIds[0],
        tall.colIds[0],
        { cols: 1, rows: 2 },
      ),
    ).toBeNull();
  });

  test("converges deterministically under two-peer concurrent split + merge + row/col insert + delete without shifted columns", () => {
    // Scenario A: Concurrent col insert + cell split (Peer A) vs row insert + horizontal merge (Peer B)
    const docA = new Y.Doc();
    docA.clientID = 10;
    const docB = new Y.Doc();
    docB.clientID = 20;

    const tbl = insertTable(docA, BODY_STORY_ID, {
      rows: 2,
      cols: 3,
      colWidths: [100, 100, 100],
    });
    const setCellLabel = (
      doc: Y.Doc,
      rIdx: number,
      cIdx: number,
      txt: string,
    ) => {
      const snap = readTableSnapshot(doc, BODY_STORY_ID, tbl.blockId)!;
      const cell = snap.grid[rIdx][cIdx]!;
      const pid = listOrderedStoryBlocks(doc, cell.storyId)[0].blockId;
      insertTextInParagraph(doc, cell.storyId, pid, 0, txt);
    };
    setCellLabel(docA, 0, 0, "A0");
    setCellLabel(docA, 0, 1, "B0");
    setCellLabel(docA, 1, 2, "C1");

    syncPeers(docA, docB);

    // Peer A: insert column between col 0 and col 1, AND split cell (1, 2) into 2 cols (refining gridCols)
    const peerACol = insertTableColumn(docA, BODY_STORY_ID, tbl.blockId, {
      afterColId: tbl.colIds[0],
      width: 50,
    });
    expect(peerACol).not.toBeNull();
    const peerASplit = splitTableCell(
      docA,
      BODY_STORY_ID,
      tbl.blockId,
      tbl.rowIds[1],
      tbl.colIds[2],
      { cols: 2 },
    );
    expect(peerASplit).not.toBeNull();

    // Peer B: insert row after row 0, AND merge (0, col 0..col 1)
    const peerBRow = insertTableRow(docB, BODY_STORY_ID, tbl.blockId, {
      afterRowId: tbl.rowIds[0],
    });
    expect(peerBRow).not.toBeNull();
    const peerBMerge = mergeTableCells(docB, BODY_STORY_ID, tbl.blockId, {
      startRowId: tbl.rowIds[0],
      endRowId: tbl.rowIds[0],
      startColId: tbl.colIds[0],
      endColId: tbl.colIds[1],
    });
    expect(peerBMerge).not.toBeNull();

    // Sync peers, then reconcile deterministically on BOTH peers independently
    syncPeers(docA, docB);
    reconcileTableGrid(docA, BODY_STORY_ID, tbl.blockId);
    reconcileTableGrid(docB, BODY_STORY_ID, tbl.blockId);
    syncPeers(docA, docB);

    const snapA = assertValidTableInvariants(docA, BODY_STORY_ID, tbl.blockId);
    const snapB = assertValidTableInvariants(docB, BODY_STORY_ID, tbl.blockId);

    expect(snapshotComparableView(docA, snapA)).toEqual(
      snapshotComparableView(docB, snapB),
    );
    // All 5 columns exist in deterministic order, 3 rows exist, merged cell spans across inserted col!
    expect(snapA.gridCols).toHaveLength(5);
    expect(snapA.rows).toHaveLength(3);
    expect(snapA.grid[0][0]?.startColId).toBe(tbl.colIds[0]);
    expect(snapA.grid[0][0]?.endColId).toBe(tbl.colIds[1]);
    expect(snapA.grid[0][0]?.colSpan).toBe(3);

    // Scenario B: Concurrent column delete (Peer A) vs row insert + merge referencing deleted column (Peer B)
    const docC = new Y.Doc();
    docC.clientID = 30;
    const docD = new Y.Doc();
    docD.clientID = 40;
    const tblB = insertTable(docC, BODY_STORY_ID, { rows: 2, cols: 3 });
    syncPeers(docC, docD);

    expect(
      deleteTableColumn(docC, BODY_STORY_ID, tblB.blockId, tblB.colIds[1]),
    ).toBe(true);
    expect(
      insertTableRow(docD, BODY_STORY_ID, tblB.blockId, {
        afterRowId: tblB.rowIds[1],
      }),
    ).not.toBeNull();
    expect(
      mergeTableCells(docD, BODY_STORY_ID, tblB.blockId, {
        startRowId: tblB.rowIds[0],
        endRowId: tblB.rowIds[0],
        startColId: tblB.colIds[0],
        endColId: tblB.colIds[1],
      }),
    ).not.toBeNull();

    syncPeers(docC, docD);
    reconcileTableGrid(docC, BODY_STORY_ID, tblB.blockId);
    reconcileTableGrid(docD, BODY_STORY_ID, tblB.blockId);
    syncPeers(docC, docD);

    const snapC = assertValidTableInvariants(docC, BODY_STORY_ID, tblB.blockId);
    const snapD = assertValidTableInvariants(docD, BODY_STORY_ID, tblB.blockId);
    expect(snapshotComparableView(docC, snapC)).toEqual(
      snapshotComparableView(docD, snapD),
    );
    expect(snapC.gridCols.map((c) => c.colId)).toEqual([
      tblB.colIds[0],
      tblB.colIds[2],
    ]);
    expect(snapC.rows).toHaveLength(3);

    // Scenario C: Concurrent row delete (Peer E) vs vertical merge across that row (Peer F)
    const docE = new Y.Doc();
    docE.clientID = 50;
    const docF = new Y.Doc();
    docF.clientID = 60;
    const tblC = insertTable(docE, BODY_STORY_ID, { rows: 3, cols: 2 });
    syncPeers(docE, docF);

    expect(
      deleteTableRow(docE, BODY_STORY_ID, tblC.blockId, tblC.rowIds[0]),
    ).toBe(true);
    expect(
      mergeTableCells(docF, BODY_STORY_ID, tblC.blockId, {
        startRowId: tblC.rowIds[0],
        endRowId: tblC.rowIds[2],
        startColId: tblC.colIds[0],
        endColId: tblC.colIds[0],
      }),
    ).not.toBeNull();

    syncPeers(docE, docF);
    reconcileTableGrid(docE, BODY_STORY_ID, tblC.blockId);
    reconcileTableGrid(docF, BODY_STORY_ID, tblC.blockId);
    syncPeers(docE, docF);

    const snapE = assertValidTableInvariants(docE, BODY_STORY_ID, tblC.blockId);
    const snapF = assertValidTableInvariants(docF, BODY_STORY_ID, tblC.blockId);
    expect(snapshotComparableView(docE, snapE)).toEqual(
      snapshotComparableView(docF, snapF),
    );
    expect(snapE.rows).toHaveLength(2);
    expect(snapE.grid[0][0]?.vmerge).toBe("none");
    expect(snapE.grid[1][0]?.vmerge).toBe("none");

    // Scenario D: Same-startIdx collision in reconcileTableGrid + deterministic block cloning across two peers
    const docG = new Y.Doc();
    docG.clientID = 70;
    const docH = new Y.Doc();
    docH.clientID = 80;
    const tblD = insertTable(docG, BODY_STORY_ID, { rows: 2, cols: 3 });
    setRowGridBefore(docG, BODY_STORY_ID, tblD.blockId, tblD.rowIds[0], 2);
    syncPeers(docG, docH);

    // Peer G restores cols 0..1, puts "FromG" in (0, 0), and merges (0, 0..1) -> key "r0:col0", endColId "col1"
    setRowGridBefore(docG, BODY_STORY_ID, tblD.blockId, tblD.rowIds[0], 0);
    const snapG0 = readTableSnapshot(docG, BODY_STORY_ID, tblD.blockId)!;
    const gPara = listOrderedStoryBlocks(docG, snapG0.grid[0][0]!.storyId)[0]
      .blockId;
    insertTextInParagraph(docG, snapG0.grid[0][0]!.storyId, gPara, 0, "FromG");
    mergeTableCells(docG, BODY_STORY_ID, tblD.blockId, {
      startRowId: tblD.rowIds[0],
      endRowId: tblD.rowIds[0],
      startColId: tblD.colIds[0],
      endColId: tblD.colIds[1],
    });

    // Peer H concurrently sets gridBefore=1 (creating "r0:col1" with "FromH") and deletes col0
    setRowGridBefore(docH, BODY_STORY_ID, tblD.blockId, tblD.rowIds[0], 1);
    const snapH0 = readTableSnapshot(docH, BODY_STORY_ID, tblD.blockId)!;
    const hPara = listOrderedStoryBlocks(docH, snapH0.grid[0][1]!.storyId)[0]
      .blockId;
    insertTextInParagraph(docH, snapH0.grid[0][1]!.storyId, hPara, 0, "FromH");
    expect(
      deleteTableColumn(docH, BODY_STORY_ID, tblD.blockId, tblD.colIds[0]),
    ).toBe(true);

    syncPeers(docG, docH);
    expect(reconcileTableGrid(docG, BODY_STORY_ID, tblD.blockId)).toEqual({
      repaired: true,
    });
    expect(reconcileTableGrid(docH, BODY_STORY_ID, tblD.blockId)).toEqual({
      repaired: true,
    });
    syncPeers(docG, docH);

    const snapG = assertValidTableInvariants(docG, BODY_STORY_ID, tblD.blockId);
    const snapH = assertValidTableInvariants(docH, BODY_STORY_ID, tblD.blockId);
    expect(snapshotComparableView(docG, snapG)).toEqual(
      snapshotComparableView(docH, snapH),
    );
    // Both stories' text preserved without duplicate cloned blocks across peers
    const mergedBlocksG = listOrderedStoryBlocks(
      docG,
      snapG.grid[0][0]!.storyId,
    );
    const mergedBlocksH = listOrderedStoryBlocks(
      docH,
      snapH.grid[0][0]!.storyId,
    );
    expect(mergedBlocksG.map((b) => b.blockId)).toEqual(
      mergedBlocksH.map((b) => b.blockId),
    );
    const expectedTexts =
      tblD.colIds[0] < tblD.colIds[1] ? ["FromG", "FromH"] : ["FromH", "FromG"];
    expect(
      mergedBlocksG.map((b) => (b.kind === "para" ? b.text.toString() : "")),
    ).toEqual(expectedTexts);

    // Scenario E: Concurrent setRowGridBefore/setRowGridAfter + insertTableColumn/mergeTableCells trims out-of-bounds cells
    const docI = new Y.Doc();
    docI.clientID = 110;
    const docJ = new Y.Doc();
    docJ.clientID = 100;
    const tblE = insertTable(docI, BODY_STORY_ID, { rows: 2, cols: 4 });
    syncPeers(docI, docJ);

    setRowGridBefore(docI, BODY_STORY_ID, tblE.blockId, tblE.rowIds[0], 1);
    setRowGridAfter(docI, BODY_STORY_ID, tblE.blockId, tblE.rowIds[0], 1);
    const addedLead = insertTableColumn(docJ, BODY_STORY_ID, tblE.blockId, {
      atIndex: 0,
      width: 50,
    });
    expect(addedLead).not.toBeNull();
    mergeTableCells(docJ, BODY_STORY_ID, tblE.blockId, {
      startRowId: tblE.rowIds[0],
      endRowId: tblE.rowIds[0],
      startColId: tblE.colIds[1],
      endColId: tblE.colIds[3],
    });

    syncPeers(docI, docJ);
    expect(reconcileTableGrid(docI, BODY_STORY_ID, tblE.blockId)).toEqual({
      repaired: true,
    });
    expect(reconcileTableGrid(docJ, BODY_STORY_ID, tblE.blockId)).toEqual({
      repaired: true,
    });
    syncPeers(docI, docJ);

    const snapI = assertValidTableInvariants(docI, BODY_STORY_ID, tblE.blockId);
    const snapJ = assertValidTableInvariants(docJ, BODY_STORY_ID, tblE.blockId);
    expect(snapshotComparableView(docI, snapI)).toEqual(
      snapshotComparableView(docJ, snapJ),
    );
    expect(snapI.rows[0].props?.gridBefore).toBe(1);
    expect(snapI.rows[0].props?.gridAfter).toBe(1);
    expect(snapI.grid[0][0]).toBeNull();
    expect(snapI.grid[0][2]?.startColId).toBe(tblE.colIds[1]);
    expect(snapI.grid[0][2]?.endColId).toBe(tblE.colIds[2]);
    expect(snapI.grid[0][4]).toBeNull();

    // 6. vmerge: "continue" with matching startIdx but mismatched endIdx must be cleared
    const docVM = new Y.Doc();
    const tblVM = insertTable(docVM, BODY_STORY_ID, { rows: 2, cols: 3 });
    mergeTableCells(docVM, BODY_STORY_ID, tblVM.blockId, {
      startRowId: tblVM.rowIds[0],
      endRowId: tblVM.rowIds[0],
      startColId: tblVM.colIds[0],
      endColId: tblVM.colIds[1],
    });
    docVM.transact(() => {
      const cellsMap = getTableBlockMap(
        docVM,
        BODY_STORY_ID,
        tblVM.blockId,
      )!.get("cells") as Y.Map<unknown>;
      const topCell = cellsMap.get(
        makeTableCellKey(tblVM.rowIds[0], tblVM.colIds[0]),
      ) as Y.Map<unknown>;
      topCell.set("vmerge", "restart");
      const botCell = cellsMap.get(
        makeTableCellKey(tblVM.rowIds[1], tblVM.colIds[0]),
      ) as Y.Map<unknown>;
      botCell.set("vmerge", "continue");
    });
    expect(reconcileTableGrid(docVM, BODY_STORY_ID, tblVM.blockId)).toEqual({
      repaired: true,
    });
    const snapVM = assertValidTableInvariants(
      docVM,
      BODY_STORY_ID,
      tblVM.blockId,
    );
    expect(snapVM.grid[1][0]?.vmerge).toBe("none");
  });

  test("roundtrips golden complex-fidelity.yjs and rich-features.yjs tables cleanly", () => {
    for (const fixtureName of ["complex-fidelity", "rich-features"]) {
      const ydoc = new Y.Doc();
      Y.applyUpdate(ydoc, loadGoldenBytes(fixtureName), "seed");

      const stories = ydoc
        .getMap("myoxus:text-doc")
        .get("stories") as Y.Map<unknown>;
      let tableCount = 0;

      stories.forEach((_rawStory, storyId) => {
        const blocks = listOrderedStoryBlocks(ydoc, storyId);
        for (const block of blocks) {
          if (block.kind !== "table") continue;
          tableCount += 1;
          if (fixtureName === "complex-fidelity") {
            assertValidTableInvariants(ydoc, storyId, block.blockId);
            expect(reconcileTableGrid(ydoc, storyId, block.blockId)).toEqual({
              repaired: false,
            });
          } else {
            // rich-features.yjs seeds a span=2 restart above a span=1 continue cell;
            // reconcileTableGrid repairs that mismatched endColIndex cleanly and idempotently.
            reconcileTableGrid(ydoc, storyId, block.blockId);
            assertValidTableInvariants(ydoc, storyId, block.blockId);
            expect(reconcileTableGrid(ydoc, storyId, block.blockId)).toEqual({
              repaired: false,
            });
          }
        }
      });

      expect(tableCount).toBeGreaterThanOrEqual(2);

      // Mutate a golden complex-fidelity table via TextDocSession and verify Undo restores cleanly
      if (fixtureName === "complex-fidelity") {
        const session = new TextDocSession(ydoc, undefined, {
          ensureRoot: false,
          captureTimeoutMs: 0,
        });
        const bodyTable = session
          .getOrderedBlocks(BODY_STORY_ID)
          .find((b) => b.kind === "table");
        expect(bodyTable).toBeDefined();

        const before = readTableSnapshot(
          session,
          BODY_STORY_ID,
          bodyTable!.blockId,
        )!;
        const addedRow = insertTableRow(
          session,
          BODY_STORY_ID,
          bodyTable!.blockId,
        );
        expect(addedRow).not.toBeNull();
        const addedCol = insertTableColumn(
          session,
          BODY_STORY_ID,
          bodyTable!.blockId,
        );
        expect(addedCol).not.toBeNull();

        const mutated = assertValidTableInvariants(
          ydoc,
          BODY_STORY_ID,
          bodyTable!.blockId,
        );
        expect(mutated.rows.length).toBe(before.rows.length + 1);
        expect(mutated.gridCols.length).toBe(before.gridCols.length + 1);

        expect(session.undo()).toBe(true);
        expect(session.undo()).toBe(true);
        const restored = assertValidTableInvariants(
          ydoc,
          BODY_STORY_ID,
          bodyTable!.blockId,
        );
        expect(restored.rows.length).toBe(before.rows.length);
        expect(restored.gridCols.length).toBe(before.gridCols.length);

        session.dispose();
      }
    }
  });
});
