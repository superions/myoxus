// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  WorkbookSession,
  type Cell,
  type CellStyle,
  type Tile,
  type WorkbookHost,
  type WorkbookInfo,
} from "@virgultum/content/workbook";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { StrictMode, useSyncExternalStore } from "react";
import { afterEach, describe, expect, test } from "vitest";
import { WorkbookGrid, cellEntryStyle } from "./grid";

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

const DARK_HEADER_STYLE: CellStyle = {
  ...NORMAL_STYLE,
  id: 2,
  background: "#1E3A5F",
  foreground: null,
  font: "IBM Plex Sans",
  fontSize: 14,
  bold: true,
  horizontal: "CENTER",
  vertical: "CENTER",
  borders: [
    { edge: "top", width: 2, color: null, pattern: "solid" },
    { edge: "bottom", width: 2, color: null, pattern: "solid" },
  ],
};

function createWritableSession(options?: {
  frozenRows?: number;
  frozenColumns?: number;
}): WorkbookSession {
  const cells: Cell[] = [
    {
      row: 0,
      column: 0,
      display: "Revenue",
      styleId: 2,
      hasFormula: false,
      spill: false,
      preservedOnly: false,
      result: "LITERAL",
      kind: "TEXT",
      number: null,
      text: "Revenue",
      boolean: null,
      error: null,
    },
  ];
  let opSeq = 0;
  const host: WorkbookHost = {
    writer: {
      newId: () => `op-${++opSeq}`,
      execute: async () => ({
        revisionId: "rev-2",
        blocked: null,
        confirmExcel: 0,
      }),
    },
    async info(): Promise<WorkbookInfo> {
      return {
        revisionId: "rev-1",
        headId: "rev-1",
        signed: false,
        sheets: [
          {
            id: "sheet-1",
            name: "Sheet1",
            active: true,
            visibility: "VISIBLE",
            rowCount: 100,
            columnCount: 20,
            defaultRowHeight: 24,
            defaultColumnWidth: 112,
            frozenRows: options?.frozenRows ?? 0,
            frozenColumns: options?.frozenColumns ?? 0,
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
      return {
        revisionId: position.revisionId,
        sheetId: position.sheetId,
        rows: Array.from({ length: rows }, (_, i) => ({
          index: position.row + i,
          offset: (position.row + i) * 24,
          size: 24,
        })),
        columns: Array.from({ length: columns }, (_, i) => ({
          index: position.column + i,
          offset: (position.column + i) * 112,
          size: 112,
        })),
        cells,
        styles: [NORMAL_STYLE, DARK_HEADER_STYLE],
        merges: [],
        objects: [],
      };
    },
  };
  return new WorkbookSession(host);
}

function GridHarness({ session }: { session: WorkbookSession }) {
  useSyncExternalStore(session.subscribe, session.snapshot);
  if (!session.view || !session.viewport) return null;
  return <WorkbookGrid session={session} />;
}

async function waitForReadyViewport(session: WorkbookSession) {
  for (let step = 0; step < 30; step++) {
    if (
      session.viewport &&
      !session.viewport.pending &&
      session.viewport.cells.length > 0
    ) {
      return;
    }
    await Promise.resolve();
  }
}

async function openAndRender(session: WorkbookSession) {
  await session.open();
  session.layout(0, 0, 800, 400);
  await waitForReadyViewport(session);
  const rendered = render(
    <StrictMode>
      <MyoxusUIProvider>
        <GridHarness session={session} />
      </MyoxusUIProvider>
    </StrictMode>,
  );
  await act(async () => {
    session.layout(0, 0, 800, 400);
    await waitForReadyViewport(session);
  });
  return rendered;
}

afterEach(() => {
  cleanup();
});

describe("GC10-06 inline cell editing keystroke guard and cell surface", () => {
  test("prevents single-keystroke doubling under StrictMode while allowing fast abc, repeated aa, IME, and wrapper clicks", async () => {
    const session = createWritableSession();
    try {
      const { container } = await openAndRender(session);
      const grid = container.querySelector<HTMLDivElement>('[role="grid"]')!;

      // 1. Single printable key 'a' + stray cancelable beforeinput('a') without textarea keydown -> "a" (never "aa").
      await act(async () => {
        session.select({ row: 0, column: 1 });
      });
      await act(async () => {
        fireEvent.keyDown(grid, { key: "a" });
      });
      const textarea = container.querySelector<HTMLTextAreaElement>(
        '[data-testid="workbook-cell"]',
      )!;
      expect(textarea.getAttribute("data-presentation")).toBe("cell");
      expect(document.activeElement).toBe(textarea);
      expect(textarea.value).toBe("a");

      const strayBeforeInput = new InputEvent("beforeinput", {
        bubbles: true,
        cancelable: true,
        inputType: "insertText",
        data: "a",
      });
      let prevented = false;
      await act(async () => {
        prevented = !textarea.dispatchEvent(strayBeforeInput);
      });
      expect(prevented).toBe(true);
      expect(textarea.value).toBe("a");

      // 2. Intentional second 'a' arrives via textarea keydown -> clears guard -> "aa".
      await act(async () => {
        fireEvent.keyDown(textarea, { key: "a" });
        fireEvent.change(textarea, { target: { value: "aa" } });
      });
      expect(textarea.value).toBe("aa");

      // Clicking empty wrapper space inside .workbook-cell-entry prevents focus loss and refocuses textarea.
      const entryWrap = container.querySelector<HTMLDivElement>(
        ".workbook-cell-entry",
      )!;
      grid.focus();
      let wrapMouseDownNotPrevented = true;
      await act(async () => {
        wrapMouseDownNotPrevented = fireEvent.mouseDown(entryWrap);
      });
      expect(wrapMouseDownNotPrevented).toBe(false);
      expect(document.activeElement).toBe(textarea);

      // Cancel back to grid.
      await act(async () => {
        fireEvent.keyDown(textarea, { key: "Escape" });
      });
      expect(
        container.querySelector('[data-testid="workbook-cell"]'),
      ).toBeNull();

      // 3. Non-cancelable beforeinput + fallback onChange guard suppresses duplicate 'x' -> "x",
      // and subsequent real keydown 'x' still fires React onChange ("xx").
      await act(async () => {
        fireEvent.keyDown(grid, { key: "x" });
      });
      const fallbackTa = container.querySelector<HTMLTextAreaElement>(
        '[data-testid="workbook-cell"]',
      )!;
      expect(fallbackTa.value).toBe("x");
      await act(async () => {
        fallbackTa.dispatchEvent(
          new InputEvent("beforeinput", {
            bubbles: true,
            cancelable: false,
            inputType: "insertText",
            data: "x",
          }),
        );
        fireEvent.change(fallbackTa, { target: { value: "xx" } });
      });
      expect(fallbackTa.value).toBe("x");
      await act(async () => {
        fireEvent.keyDown(fallbackTa, { key: "x" });
        fireEvent.change(fallbackTa, { target: { value: "xx" } });
      });
      expect(fallbackTa.value).toBe("xx");

      // Cancel and test fast multi-character "abc" typing.
      await act(async () => {
        fireEvent.keyDown(fallbackTa, { key: "Escape" });
      });
      await act(async () => {
        fireEvent.keyDown(grid, { key: "a" });
      });
      const fastTa = container.querySelector<HTMLTextAreaElement>(
        '[data-testid="workbook-cell"]',
      )!;
      await act(async () => {
        fireEvent.keyDown(fastTa, { key: "b" });
        fireEvent.change(fastTa, { target: { value: "ab" } });
        fireEvent.keyDown(fastTa, { key: "c" });
        fireEvent.change(fastTa, { target: { value: "abc" } });
      });
      expect(fastTa.value).toBe("abc");

      // Cancel and test IME composition (`Process` / keyCode 229).
      await act(async () => {
        fireEvent.keyDown(fastTa, { key: "Escape" });
      });
      await act(async () => {
        fireEvent.keyDown(grid, { key: "Process", keyCode: 229 });
      });
      const imeTa = container.querySelector<HTMLTextAreaElement>(
        '[data-testid="workbook-cell"]',
      )!;
      await act(async () => {
        fireEvent.compositionStart(imeTa);
        fireEvent.change(imeTa, { target: { value: "東京" } });
        fireEvent.compositionEnd(imeTa);
      });
      expect(imeTa.value).toBe("東京");
    } finally {
      session.dispose();
    }
  });

  test("inherits dark-fill/empty-cell surface and layers zIndex strictly by freeze quadrant", async () => {
    const session = createWritableSession({ frozenRows: 1, frozenColumns: 1 });
    try {
      const { container } = await openAndRender(session);
      const grid = container.querySelector<HTMLDivElement>('[role="grid"]')!;

      // A1 is both frozenX and frozenY (zIndex 5) and has dark fill #1E3A5F, 14pt bold IBM Plex Sans.
      await act(async () => {
        session.select({ row: 0, column: 0 });
      });
      await act(async () => {
        fireEvent.keyDown(grid, { key: "F2" });
      });
      const cornerWrap = container.querySelector<HTMLDivElement>(
        ".workbook-cell-entry",
      )!;
      const entryTextarea = container.querySelector<HTMLTextAreaElement>(
        '[data-testid="workbook-cell"]',
      )!;
      expect(entryTextarea.getAttribute("data-presentation")).toBe("cell");
      expect(entryTextarea.getAttribute("data-myoxus-ui-role")).toBe(
        "form-textarea:cell",
      );
      expect(cornerWrap.style.backgroundColor).toBe("#1E3A5F");
      expect(cornerWrap.style.color).toBe("var(--mantine-color-white)");
      expect(cornerWrap.style.fontFamily).toContain("IBM Plex Sans");
      expect(cornerWrap.style.fontWeight).toBe("bold");
      expect(cornerWrap.style.fontSize).toBe("14pt");
      expect(cornerWrap.style.textAlign).toBe("center");
      expect(cornerWrap.style.alignItems).toBe("center");
      expect(cornerWrap.style.zIndex).toBe("5");
      // Borders and alignContent must never leak onto .workbook-cell-entry.
      expect(cornerWrap.style.borderTop).toBe("");
      expect(cornerWrap.style.borderBottom).toBe("");
      expect(cornerWrap.style.alignContent).toBe("");

      // B1 is single-axis frozen (frozenY only) -> zIndex 4.
      await act(async () => {
        fireEvent.keyDown(entryTextarea, { key: "Escape" });
        session.select({ row: 0, column: 1 });
      });
      await act(async () => {
        fireEvent.keyDown(grid, { key: "F2" });
      });
      const frozenRowWrap = container.querySelector<HTMLDivElement>(
        ".workbook-cell-entry",
      )!;
      expect(frozenRowWrap.style.zIndex).toBe("4");

      // B2 is unfrozen -> zIndex 3.
      await act(async () => {
        fireEvent.keyDown(
          container.querySelector('[data-testid="workbook-cell"]')!,
          { key: "Escape" },
        );
        session.select({ row: 1, column: 1 });
      });
      await act(async () => {
        fireEvent.keyDown(grid, { key: "F2" });
      });
      const unfrozenWrap = container.querySelector<HTMLDivElement>(
        ".workbook-cell-entry",
      )!;
      expect(unfrozenWrap.style.zIndex).toBe("3");

      // Empty cell defaults to theme body surface & text ink (never hardcoded white).
      const emptyStyle = cellEntryStyle(
        {
          row: 1,
          column: 1,
          left: 112,
          top: 24,
          width: 112,
          height: 24,
          style: NORMAL_STYLE,
        },
        new Map(),
        true,
      );
      expect(emptyStyle.backgroundColor).toBe("var(--mantine-color-body)");
      expect(emptyStyle.color).toBe("var(--mantine-color-text)");
      expect(emptyStyle.alignItems).toBe("flex-end");
      expect(emptyStyle.width).toBeUndefined();
      expect(emptyStyle.height).toBeUndefined();
      expect(emptyStyle.borderTop).toBeUndefined();

      // Scroll down 20px so row 2 (index 1, top 24px -> cellY 4px) straddles frozenTop (24px):
      // A2 cell clips 20px off its top, and its fill handle (bottom 28px -> top 22px) clips 2px above frozenTop.
      await act(async () => {
        fireEvent.keyDown(
          container.querySelector('[data-testid="workbook-cell"]')!,
          { key: "Escape" },
        );
        session.select({ row: 1, column: 0 });
        session.layout(0, 20, 800, 400);
      });
      const a2Cell = container.querySelector<HTMLDivElement>(
        '[role="gridcell"][data-row="1"][data-column="0"]',
      )!;
      expect(a2Cell.style.clipPath).toBe("inset(20px -100vw -100vw -100vw)");
      const clippedHandle = container.querySelector<HTMLDivElement>(
        "[data-workbook-fill]",
      )!;
      expect(clippedHandle.style.clipPath).toBe(
        "inset(2px -100vw -100vw -100vw)",
      );

      // Scrolling further past frozenTop ensures no orphaned fill handle renders above the freeze line.
      await act(async () => {
        session.layout(0, 26, 800, 400);
      });
      expect(container.querySelector("[data-workbook-fill]")).toBeNull();
    } finally {
      session.dispose();
    }
  });
});
