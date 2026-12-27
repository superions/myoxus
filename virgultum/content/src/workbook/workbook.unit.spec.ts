// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, test } from "vitest";
import type {
  Cell,
  CellStyle,
  Rectangle,
  Tile,
  WorkbookHost,
  WorkbookInfo,
} from "./contract";
import { selectionFormat } from "./format";
import { project, SheetView, tileKey } from "./projection";
import { WorkbookSession } from "./session";

const NORMAL_STYLE: CellStyle = {
  id: 0,
  font: null,
  fontSize: null,
  foreground: null,
  background: null,
  bold: false,
  italic: false,
  underline: false,
  strike: false,
  wrap: false,
  horizontal: "GENERAL",
  vertical: "BOTTOM",
  format: "General",
  preset: "GENERAL",
  borders: [],
};

const BOLD_EURO_STYLE: CellStyle = {
  ...NORMAL_STYLE,
  id: 7,
  font: "IBM Plex Sans",
  fontSize: 14,
  bold: true,
  format: '#,##0.00" €"',
  preset: "EURO",
};

function makeTile(
  revisionId: string,
  sheetId: string,
  startRow: number,
  startColumn: number,
  rows: number,
  columns: number,
  options?: {
    cells?: Cell[];
    styles?: CellStyle[];
    merges?: Rectangle[];
  },
): Tile {
  return {
    revisionId,
    sheetId,
    rows: Array.from({ length: rows }, (_, i) => ({
      index: startRow + i,
      offset: (startRow + i) * 24,
      size: 24,
    })),
    columns: Array.from({ length: columns }, (_, i) => ({
      index: startColumn + i,
      offset: (startColumn + i) * 112,
      size: 112,
    })),
    cells: options?.cells ?? [],
    styles: [NORMAL_STYLE, ...(options?.styles ?? [])],
    merges: options?.merges ?? [],
    objects: [],
  };
}

function createHarness(initialRevision = "rev-1") {
  let revisionId = initialRevision;
  const cellsBySheet = new Map<string, Cell[]>();
  const stylesBySheet = new Map<string, CellStyle[]>();
  const mergesBySheet = new Map<string, Rectangle[]>();

  cellsBySheet.set("sheet-1", [
    {
      row: 0,
      column: 0,
      display: "1.840,00 €",
      styleId: 7,
      hasFormula: false,
      spill: false,
      preservedOnly: false,
      result: "LITERAL",
      kind: "NUMBER",
      number: 1840,
      text: null,
      boolean: null,
      error: null,
    },
  ]);
  stylesBySheet.set("sheet-1", [BOLD_EURO_STYLE]);
  mergesBySheet.set("sheet-1", [{ row: 0, column: 0, rows: 2, columns: 2 }]);
  cellsBySheet.set("sheet-2", []);
  stylesBySheet.set("sheet-2", []);
  mergesBySheet.set("sheet-2", []);

  let invalidate: (() => void) | undefined;

  const host: WorkbookHost = {
    watch(onInvalidate) {
      invalidate = onInvalidate;
    },
    async info(): Promise<WorkbookInfo> {
      return {
        revisionId,
        headId: revisionId,
        signed: false,
        sheets: [
          {
            id: "sheet-1",
            name: "Sheet1",
            active: true,
            visibility: "VISIBLE",
            rowCount: 2000,
            columnCount: 40,
            defaultRowHeight: 24,
            defaultColumnWidth: 112,
            frozenRows: 0,
            frozenColumns: 0,
            gridlines: true,
            protected: false,
            formatCells: true,
            objectCount: 0,
          },
          {
            id: "sheet-2",
            name: "Sheet2",
            active: false,
            visibility: "VISIBLE",
            rowCount: 100,
            columnCount: 20,
            defaultRowHeight: 24,
            defaultColumnWidth: 112,
            frozenRows: 0,
            frozenColumns: 0,
            gridlines: true,
            protected: false,
            formatCells: true,
            objectCount: 0,
          },
        ],
        actions: ["INSPECT", "EDIT"],
        calculation: "UPDATED",
        unsupportedFeatures: false,
      };
    },
    async range(position, rows, columns): Promise<Tile> {
      const sheetCells = (cellsBySheet.get(position.sheetId) ?? []).filter(
        (c) =>
          c.row >= position.row &&
          c.row < position.row + rows &&
          c.column >= position.column &&
          c.column < position.column + columns,
      );
      const sheetMerges = (mergesBySheet.get(position.sheetId) ?? []).filter(
        (m) =>
          m.row < position.row + rows &&
          m.row + m.rows > position.row &&
          m.column < position.column + columns &&
          m.column + m.columns > position.column,
      );
      return makeTile(
        position.revisionId,
        position.sheetId,
        position.row,
        position.column,
        rows,
        columns,
        {
          cells: sheetCells,
          styles: stylesBySheet.get(position.sheetId),
          merges: sheetMerges,
        },
      );
    },
  };

  return {
    host,
    setRevision(
      nextRevision: string,
      nextCells: Cell[],
      nextMerges: Rectangle[],
    ) {
      revisionId = nextRevision;
      cellsBySheet.set("sheet-1", nextCells);
      mergesBySheet.set("sheet-1", nextMerges);
      invalidate?.();
    },
  };
}

async function flush() {
  for (let i = 0; i < 6; i++) {
    await Promise.resolve();
  }
}

describe("selectionFormat scroll stability", () => {
  test("retains populated and sparse cell formatting across far scrolls beyond tile cache capacity", async () => {
    const harness = createHarness();
    const session = new WorkbookSession(harness.host);
    try {
      await session.open();
      session.layout(0, 0, 800, 480);
      await flush();

      const beforeStyled = selectionFormat(session);
      expect(beforeStyled.number).toBe("EURO");
      expect(beforeStyled.bold).toBe(true);
      expect(beforeStyled.font).toBe("IBM Plex Sans");
      expect(beforeStyled.fontSize).toBe(14);
      expect(beforeStyled.merged).toBe(true);

      // Scroll through >18 distinct tiles so LRU eviction executes while A1 stays selected.
      for (let tileRow = 1; tileRow <= 20; tileRow++) {
        session.layout(0, tileRow * 64 * 24, 800, 480);
        await flush();
      }

      // Tile 0 must stay pinned in cache (not just satisfied by formatSnapshot).
      expect(session.cachedTile(0)?.sheetId).toBe("sheet-1");
      const afterStyled = selectionFormat(session);
      expect(afterStyled).toEqual(beforeStyled);

      // Select an offscreen sparse cell on pinned tile 0 with no prior snapshot -> resolves from tile.
      session.select({ row: 2, column: 2 });
      const offscreenSparse = selectionFormat(session);
      expect(offscreenSparse.number).toBe("GENERAL");
      expect(offscreenSparse.bold).toBe(false);
      expect(offscreenSparse.font).toBeNull();
      expect(offscreenSparse.merged).toBe(false);

      // Multi-cell mixed range on pinned tile 0 while scrolled away: A1 (bold/EURO) + C1 (normal/GENERAL).
      session.selectRange({ row: 0, column: 0, rows: 1, columns: 3 });
      const offscreenMixed = selectionFormat(session);
      expect(offscreenMixed.number).toBe("mixed");
      expect(offscreenMixed.bold).toBe("mixed");
      expect(offscreenMixed.merged).toBe(true);
      expect(offscreenMixed.canMerge).toBe(true);
    } finally {
      session.dispose();
    }
  });

  test("does not fabricate GENERAL during initial or partial multi-tile loads", async () => {
    let resolveFirst!: (tile: Tile) => void;
    let resolveSecond!: (tile: Tile) => void;
    const host: WorkbookHost = {
      async info(): Promise<WorkbookInfo> {
        return {
          revisionId: "rev-partial",
          headId: "rev-partial",
          signed: false,
          sheets: [
            {
              id: "sheet-1",
              name: "Sheet1",
              active: true,
              visibility: "VISIBLE",
              rowCount: 100,
              columnCount: 80,
              defaultRowHeight: 24,
              defaultColumnWidth: 112,
              frozenRows: 0,
              frozenColumns: 0,
              gridlines: true,
              protected: false,
              formatCells: true,
              objectCount: 0,
            },
          ],
          actions: ["INSPECT", "EDIT"],
          calculation: "UPDATED",
          unsupportedFeatures: false,
        };
      },
      range(position): Promise<Tile> {
        if (position.column === 0) {
          return new Promise<Tile>((resolve) => {
            resolveFirst = resolve;
          });
        }
        return new Promise<Tile>((resolve) => {
          resolveSecond = resolve;
        });
      },
    };

    const session = new WorkbookSession(host);
    try {
      await session.open();
      // Wide viewport covering column 0 (Tile 0) and column 32 (Tile 1).
      session.layout(0, 0, 4200, 240);

      // Before Tile 0 loads, format must remain unknown (undefined), never GENERAL.
      expect(selectionFormat(session).number).toBeUndefined();
      expect(selectionFormat(session).bold).toBeUndefined();

      // Load Tile 0 with bold EURO on A1 and AF1 (col 31), while Tile 1 (col 32+) is still pending.
      resolveFirst(
        makeTile("rev-partial", "sheet-1", 0, 0, 64, 32, {
          cells: [
            {
              row: 0,
              column: 31,
              display: "10,00 €",
              styleId: 7,
              hasFormula: false,
              spill: false,
              preservedOnly: false,
              result: "LITERAL",
              kind: "NUMBER",
              number: 10,
              text: null,
              boolean: null,
              error: null,
            },
          ],
          styles: [BOLD_EURO_STYLE],
        }),
      );
      await flush();

      // Selecting unloaded AG1 (col 32) on pending Tile 1 must stay unknown and never cache GENERAL.
      session.select({ row: 0, column: 32 });
      expect(selectionFormat(session).number).toBeUndefined();
      expect(selectionFormat(session).bold).toBeUndefined();

      // Selecting AF1:AG1 (bold on loaded Tile 0 + pending Tile 1) must stay unknown, not falsely "mixed".
      session.selectRange({ row: 0, column: 31, rows: 1, columns: 2 });
      expect(selectionFormat(session).bold).toBeUndefined();
      expect(selectionFormat(session).number).toBeUndefined();

      // Once Tile 1 resolves with matching bold EURO on AG1, AF1:AG1 resolves uniformly.
      resolveSecond(
        makeTile("rev-partial", "sheet-1", 0, 32, 64, 32, {
          cells: [
            {
              row: 0,
              column: 32,
              display: "20,00 €",
              styleId: 7,
              hasFormula: false,
              spill: false,
              preservedOnly: false,
              result: "LITERAL",
              kind: "NUMBER",
              number: 20,
              text: null,
              boolean: null,
              error: null,
            },
          ],
          styles: [BOLD_EURO_STYLE],
        }),
      );
      await flush();
      expect(selectionFormat(session).bold).toBe(true);
      expect(selectionFormat(session).number).toBe("EURO");
    } finally {
      session.dispose();
    }
  });

  test("resets immediately on selection, sheet, and revision changes", async () => {
    const harness = createHarness();
    const session = new WorkbookSession(harness.host);
    try {
      await session.open();
      session.layout(0, 0, 800, 480);
      await flush();

      expect(selectionFormat(session).number).toBe("EURO");
      expect(selectionFormat(session).bold).toBe(true);

      // Selection change to sparse C3 resets immediately without leaking A1.
      session.select({ row: 2, column: 2 });
      expect(selectionFormat(session).number).toBe("GENERAL");
      expect(selectionFormat(session).bold).toBe(false);

      // Select A1 again, then switch sheet -> Sheet2 A1 is GENERAL, not EURO.
      session.select({ row: 0, column: 0 });
      expect(selectionFormat(session).number).toBe("EURO");
      session.switchSheet("sheet-2");
      await flush();
      expect(selectionFormat(session).number).toBe("GENERAL");
      expect(selectionFormat(session).merged).toBe(false);

      // Back to Sheet1, then revision changes and clears A1 styling/merge.
      session.switchSheet("sheet-1");
      await flush();
      expect(selectionFormat(session).number).toBe("EURO");

      harness.setRevision("rev-2", [], []);
      await flush();
      const afterRevision = selectionFormat(session);
      expect(afterRevision.number).toBe("GENERAL");
      expect(afterRevision.bold).toBe(false);
      expect(afterRevision.font).toBeNull();
      expect(afterRevision.merged).toBe(false);
    } finally {
      session.dispose();
    }
  });
});

describe("projection merged 4-corner borders", () => {
  test("requests all 4 corner tiles and composes merged perimeter borders without mutating Tile.styles", () => {
    const tlStyle: CellStyle = {
      ...NORMAL_STYLE,
      id: 1,
      background: "#1E3A5F",
      borders: [
        { edge: "top", width: 2, pattern: "solid", color: null },
        { edge: "left", width: 2, pattern: "solid", color: null },
      ],
    };
    const trStyle: CellStyle = {
      ...NORMAL_STYLE,
      id: 2,
      borders: [{ edge: "right", width: 2, pattern: "solid", color: null }],
    };
    const blStyle: CellStyle = {
      ...NORMAL_STYLE,
      id: 3,
      borders: [{ edge: "bottom", width: 3, pattern: "double", color: null }],
    };
    const brStyle: CellStyle = {
      ...NORMAL_STYLE,
      id: 4,
      borders: [
        { edge: "right", width: 1, pattern: "solid", color: null },
        { edge: "bottom", width: 1, pattern: "solid", color: null },
      ],
    };

    const merge: Rectangle = { row: 0, column: 0, rows: 70, columns: 35 };
    const tlTile = makeTile("rev-1", "sheet-1", 0, 0, 64, 32, {
      cells: [
        {
          row: 0,
          column: 0,
          display: "Merged Banner",
          styleId: 1,
          hasFormula: false,
          spill: false,
          preservedOnly: false,
          result: "LITERAL",
          kind: "TEXT",
          number: null,
          text: "Merged Banner",
          boolean: null,
          error: null,
        },
      ],
      styles: [tlStyle],
      merges: [merge],
    });
    const trTile = makeTile("rev-1", "sheet-1", 0, 32, 64, 32, {
      cells: [
        {
          row: 0,
          column: 34,
          display: "",
          styleId: 2,
          hasFormula: false,
          spill: false,
          preservedOnly: false,
          result: "LITERAL",
          kind: "EMPTY",
          number: null,
          text: null,
          boolean: null,
          error: null,
        },
      ],
      styles: [trStyle],
      merges: [merge],
    });
    const blTile = makeTile("rev-1", "sheet-1", 64, 0, 64, 32, {
      cells: [
        {
          row: 69,
          column: 0,
          display: "",
          styleId: 3,
          hasFormula: false,
          spill: false,
          preservedOnly: false,
          result: "LITERAL",
          kind: "EMPTY",
          number: null,
          text: null,
          boolean: null,
          error: null,
        },
      ],
      styles: [blStyle],
      merges: [merge],
    });
    const brTile = makeTile("rev-1", "sheet-1", 64, 32, 64, 32, {
      cells: [
        {
          row: 69,
          column: 34,
          display: "",
          styleId: 4,
          hasFormula: false,
          spill: false,
          preservedOnly: false,
          result: "LITERAL",
          kind: "EMPTY",
          number: null,
          text: null,
          boolean: null,
          error: null,
        },
      ],
      styles: [brStyle],
      merges: [merge],
    });

    const sheet = {
      id: "sheet-1",
      name: "Sheet1",
      active: true,
      visibility: "VISIBLE" as const,
      rowCount: 200,
      columnCount: 80,
      defaultRowHeight: 24,
      defaultColumnWidth: 112,
      frozenRows: 0,
      frozenColumns: 0,
      gridlines: true,
      protected: false,
      formatCells: true,
      objectCount: 0,
    };

    // First pass: only TL tile is cached -> all 4 corner tiles must be in needed.
    const view = new SheetView(sheet);
    const partial = project(
      view,
      400,
      200,
      new Map([[tileKey({ row: 0, column: 0 }), tlTile]]),
    );
    const neededCoords = Array.from(partial.needed.values()).map(
      (a) => `${a.row},${a.column}`,
    );
    expect(neededCoords).toEqual(["0,0", "0,32", "64,0", "64,32"]);
    expect(partial.viewport.pending).toBe(true);

    // Second pass: all 4 corner tiles are cached -> merged cell composes all 4 edges cleanly.
    const full = project(
      view,
      400,
      200,
      new Map([
        [tileKey({ row: 0, column: 0 }), tlTile],
        [tileKey({ row: 0, column: 32 }), trTile],
        [tileKey({ row: 64, column: 0 }), blTile],
        [tileKey({ row: 64, column: 32 }), brTile],
      ]),
    );
    const mergedCell = full.viewport.cells.find(
      (c) => c.row === 0 && c.column === 0,
    );
    expect(mergedCell?.merge).toEqual(merge);
    expect(mergedCell?.style?.borders).toEqual([
      { edge: "top", width: 2, pattern: "solid", color: null },
      { edge: "right", width: 2, pattern: "solid", color: null },
      { edge: "bottom", width: 3, pattern: "double", color: null },
      { edge: "left", width: 2, pattern: "solid", color: null },
    ]);
    // Shared Tile.styles object must remain completely untouched.
    expect(tlStyle.borders).toEqual([
      { edge: "top", width: 2, pattern: "solid", color: null },
      { edge: "left", width: 2, pattern: "solid", color: null },
    ]);
    expect(mergedCell?.style).not.toBe(tlStyle);
  });

  test("falls back to BR then TL edges, preserves pure PaintedCell borders for allowTextOverflow and hasBorder, and respects bounded CalcTable views", async () => {
    const sheet = {
      id: "sheet-1",
      name: "Sheet1",
      active: true,
      visibility: "VISIBLE" as const,
      rowCount: 100,
      columnCount: 80,
      defaultRowHeight: 24,
      defaultColumnWidth: 112,
      frozenRows: 0,
      frozenColumns: 0,
      gridlines: true,
      protected: false,
      formatCells: true,
      objectCount: 0,
    };

    // Case 1: unstyled TL (styleId 0) + unstyled TR/BL + bordered BR -> BR supplies right & bottom;
    // Case 2: anchor-only borders on TL -> TL supplies fallback right & bottom.
    const brBorderStyle: CellStyle = {
      ...NORMAL_STYLE,
      id: 10,
      borders: [
        { edge: "right", width: 2, pattern: "solid", color: null },
        { edge: "bottom", width: 1, pattern: "solid", color: null },
      ],
    };
    const tlOnlyStyle: CellStyle = {
      ...NORMAL_STYLE,
      id: 11,
      borders: [
        { edge: "top", width: 1, pattern: "solid", color: null },
        { edge: "right", width: 1, pattern: "solid", color: null },
        { edge: "bottom", width: 1, pattern: "solid", color: null },
        { edge: "left", width: 1, pattern: "solid", color: null },
      ],
    };
    const overflowBorderStyle: CellStyle = {
      ...NORMAL_STYLE,
      id: 12,
      borders: [{ edge: "right", width: 1, pattern: "solid", color: null }],
    };

    const mergeBrFallback: Rectangle = {
      row: 0,
      column: 0,
      rows: 2,
      columns: 2,
    };
    const mergeTlFallback: Rectangle = {
      row: 3,
      column: 0,
      rows: 2,
      columns: 2,
    };
    const tile = makeTile("rev-2", "sheet-1", 0, 0, 64, 32, {
      cells: [
        {
          row: 1,
          column: 1,
          display: "",
          styleId: 10,
          hasFormula: false,
          spill: false,
          preservedOnly: false,
          result: "LITERAL",
          kind: "EMPTY",
          number: null,
          text: null,
          boolean: null,
          error: null,
        },
        {
          row: 3,
          column: 0,
          display: "Anchor Only",
          styleId: 11,
          hasFormula: false,
          spill: false,
          preservedOnly: false,
          result: "LITERAL",
          kind: "TEXT",
          number: null,
          text: "Anchor Only",
          boolean: null,
          error: null,
        },
        {
          row: 6,
          column: 0,
          display: "Long text stopped by pure right border",
          styleId: 12,
          hasFormula: false,
          spill: false,
          preservedOnly: false,
          result: "LITERAL",
          kind: "TEXT",
          number: null,
          text: "Long text stopped by pure right border",
          boolean: null,
          error: null,
        },
      ],
      styles: [brBorderStyle, tlOnlyStyle, overflowBorderStyle],
      merges: [mergeBrFallback, mergeTlFallback],
    });

    const view = new SheetView(sheet);
    const projected = project(
      view,
      500,
      300,
      new Map([[tileKey({ row: 0, column: 0 }), tile]]),
    );
    const brMerged = projected.viewport.cells.find(
      (c) => c.row === 0 && c.column === 0,
    );
    expect(brMerged?.style?.borders).toEqual([
      { edge: "right", width: 2, pattern: "solid", color: null },
      { edge: "bottom", width: 1, pattern: "solid", color: null },
    ]);
    const tlMerged = projected.viewport.cells.find(
      (c) => c.row === 3 && c.column === 0,
    );
    expect(tlMerged?.style?.borders).toEqual(tlOnlyStyle.borders);
    // Pure authored right border on A7 must block text overflow into empty B7.
    const borderedText = projected.viewport.cells.find(
      (c) => c.row === 6 && c.column === 0,
    );
    expect(borderedText?.textOverflow).toBeUndefined();
    expect(borderedText?.style?.borders).toEqual(overflowBorderStyle.borders);

    // selectionFormat.hasBorder reads pure borders via session without mutation.
    const host: WorkbookHost = {
      async info() {
        return {
          revisionId: "rev-2",
          headId: "rev-2",
          signed: false,
          sheets: [sheet],
          actions: ["INSPECT", "EDIT"],
          calculation: "UPDATED",
          unsupportedFeatures: false,
        };
      },
      async range() {
        return tile;
      },
    };
    const session = new WorkbookSession(host);
    try {
      await session.open();
      session.layout(0, 0, 500, 300);
      await flush();
      session.select({ row: 6, column: 0 });
      expect(selectionFormat(session).hasBorder).toBe(true);
      session.select({ row: 6, column: 1 });
      expect(selectionFormat(session).hasBorder).toBe(false);
    } finally {
      session.dispose();
    }

    // Bounded CalcTable view (A1:J10): merge extending into col 34 must NOT request out-of-bounds tile (0,32)
    // and offscreen corner tile drawings must never leak into viewport.objects.
    const boundedSheet = { ...sheet, rowCount: 10, columnCount: 10 };
    const clippedMerge: Rectangle = { row: 0, column: 5, rows: 1, columns: 30 };
    const boundedTile = makeTile("rev-2", "sheet-1", 0, 0, 10, 10, {
      merges: [clippedMerge],
    });
    const boundedView = new SheetView(boundedSheet, false, {
      row: 0,
      column: 0,
      rows: 10,
      columns: 10,
    });
    const boundedProjected = project(
      boundedView,
      500,
      300,
      new Map([[tileKey({ row: 0, column: 0 }), boundedTile]]),
    );
    expect(
      Array.from(boundedProjected.needed.values()).map(
        (a) => `${a.row},${a.column}`,
      ),
    ).toEqual(["0,0"]);
    expect(boundedProjected.viewport.pending).toBe(false);
  });
});
