// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import type {
  CellStyle,
  PaintedCell,
  WorkbookSession,
} from "@virgultum/content/workbook";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { FormatActions } from "./format";
import { formatWorkbookChoices } from "./calc-picker";
import {
  freezeClipPath,
  isCellFrozenX,
  isCellFrozenY,
  paintCellStyle,
  rowGutterForCapacity,
} from "./grid";

vi.mock("@myoxus/i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/i18n")>();
  return {
    ...actual,
    useI18n: () =>
      new Proxy(
        {},
        {
          get: (_target, key) => () => String(key),
        },
      ),
  };
});

const mountedStyles: HTMLStyleElement[] = [];

afterEach(() => {
  cleanup();
  mountedStyles.splice(0).forEach((style) => style.remove());
  vi.restoreAllMocks();
});

function mountBrandingFonts(families: string[]) {
  const style = document.createElement("style");
  style.dataset.myoxusBranding = "true";
  style.textContent = families
    .map(
      (family) =>
        `@font-face { font-family: "${family}"; src: url(${family.toLowerCase().replace(/\s+/g, "-")}.woff2); }`,
    )
    .join("\n");
  document.head.append(style);
  mountedStyles.push(style);
  return style;
}

function createMockSession(font: string | null | "mixed" = null) {
  const format = vi.fn();
  const toggle = vi.fn();
  const session = {
    viewportWidth: 1440,
    edit: {
      formatting: {
        disabled: undefined,
        number: "GENERAL",
        horizontal: "GENERAL",
        vertical: "BOTTOM",
        wrap: false,
        bold: false,
        italic: false,
        underline: false,
        strike: false,
        font,
        fontSize: 11,
        foreground: null,
        background: null,
        hasBorder: false,
        merged: false,
        canMerge: false,
      },
      format,
      toggle,
    },
  } as unknown as WorkbookSession;
  return { session, format, toggle };
}

describe("FormatActions server font projection", () => {
  test("lists exclusively server-projected fonts and never hardcoded Microsoft fonts", async () => {
    mountBrandingFonts(["IBM Plex Sans", "Lora"]);
    const { session, format } = createMockSession(null);

    render(
      <MyoxusUIProvider>
        <FormatActions session={session} surface="ribbon" />
      </MyoxusUIProvider>,
    );

    const trigger = screen.getByTestId("workbook-font-family");
    expect(trigger.textContent).toContain(
      "com.myoxus.editor.toolbar.font-default",
    );

    fireEvent.click(trigger);

    const ibmItem = await screen.findByText("IBM Plex Sans");
    expect(screen.getByText("Lora").textContent).toBe("Lora");
    expect(screen.queryByText("Calibri")).toBeNull();
    expect(screen.queryByText("Arial")).toBeNull();
    expect(screen.queryByText("Times New Roman")).toBeNull();
    expect(screen.queryByTestId("workbook-font-external")).toBeNull();

    fireEvent.click(ibmItem);
    expect(format).toHaveBeenCalledWith({ fontFamily: "IBM Plex Sans" });
  });

  test("shows imported external font in trigger and as non-selectable status notice", async () => {
    mountBrandingFonts(["Inter", "Lora"]);
    const { session, format } = createMockSession("Calibri");

    render(
      <MyoxusUIProvider>
        <FormatActions session={session} surface="ribbon" />
      </MyoxusUIProvider>,
    );

    const trigger = screen.getByTestId("workbook-font-family");
    expect(trigger.textContent).toContain("Calibri");

    fireEvent.click(trigger);

    const externalNotice = await screen.findByTestId("workbook-font-external");
    expect(externalNotice.textContent).toContain("Calibri");
    expect(externalNotice.textContent).toContain(
      "com.myoxus.workbook.font-imported-unavailable",
    );
    expect(externalNotice.hasAttribute("disabled")).toBe(true);
    expect(externalNotice.getAttribute("data-checked")).toBe("true");

    fireEvent.click(externalNotice);
    expect(format).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText("Inter"));
    expect(format).toHaveBeenCalledWith({ fontFamily: "Inter" });
  });

  test("renders Font, Alignment, and Number ToolbarRibbonGroups with fixed-width selects and preserves compact mode", () => {
    mountBrandingFonts(["Inter"]);
    const { session } = createMockSession(null);

    const { container, rerender } = render(
      <MyoxusUIProvider>
        <FormatActions session={session} surface="ribbon" />
      </MyoxusUIProvider>,
    );

    const groupLabels = Array.from(
      container.querySelectorAll(
        '[data-myoxus-ui-role="toolbar-ribbon-group-label"]',
      ),
    ).map((el) => el.textContent);
    expect(groupLabels).toEqual([
      "com.myoxus.editor.toolbar.font",
      "com.myoxus.workbook.alignment",
      "com.myoxus.workbook.number",
    ]);

    const fontTrigger = screen.getByTestId("workbook-font-family");
    const sizeTrigger = screen.getByTestId("workbook-font-size");
    const numberTrigger = screen.getByTestId("workbook-number-format");
    expect(fontTrigger.getAttribute("data-myoxus-ui-role")).toBe(
      "toolbar-ribbon-select",
    );
    expect(fontTrigger.style.width).toBe("9.75rem");
    expect(sizeTrigger.style.width).toBe("3.75rem");
    expect(numberTrigger.style.width).toBe("8rem");

    rerender(
      <MyoxusUIProvider>
        <FormatActions session={session} surface="compact" />
      </MyoxusUIProvider>,
    );
    expect(
      container.querySelectorAll(
        '[data-myoxus-ui-role="toolbar-ribbon-group"]',
      ),
    ).toHaveLength(0);
    expect(screen.queryByTestId("workbook-font-family")).toBeNull();
  });
});

describe("paintCellStyle border contrast and seam deduplication", () => {
  const baseStyle: CellStyle = {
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

  const makePainted = (
    row: number,
    column: number,
    style: Partial<CellStyle>,
  ): PaintedCell => ({
    row,
    column,
    left: column * 112,
    top: row * 24,
    width: 112,
    height: 24,
    style: { ...baseStyle, ...style },
  });

  test("uses uniform theme ink on enclosing borders, dark-slate on light-light interior seams, and deduplicates 1px seams", () => {
    const plainLeft = makePainted(1, 0, {});
    const darkHeader = makePainted(1, 1, {
      background: "#1E3A5F",
      borders: [
        { edge: "top", width: 1, color: null, pattern: "solid" },
        { edge: "left", width: 1, color: null, pattern: "solid" },
        { edge: "right", width: 1, color: null, pattern: "solid" },
        { edge: "bottom", width: 1, color: null, pattern: "solid" },
      ],
    });
    const lightLeft = makePainted(2, 1, {
      background: "#E0F2FE",
      borders: [
        { edge: "top", width: 1, color: null, pattern: "solid" },
        { edge: "left", width: 1, color: null, pattern: "solid" },
        { edge: "right", width: 1, color: null, pattern: "solid" },
        { edge: "bottom", width: 1, color: null, pattern: "solid" },
      ],
    });
    const lightRight = makePainted(2, 2, {
      background: "#DCFCE7",
      borders: [
        { edge: "left", width: 1, color: null, pattern: "solid" },
        { edge: "right", width: 1, color: null, pattern: "solid" },
      ],
    });

    const cellAt = new Map<number, PaintedCell>([
      [1 * 16384 + 0, plainLeft],
      [1 * 16384 + 1, darkHeader],
      [2 * 16384 + 1, lightLeft],
      [2 * 16384 + 2, lightRight],
    ]);

    // Plain cell left of authored border suppresses default grey right gridline.
    expect(paintCellStyle(plainLeft, cellAt, true).borderRight).toBe("none");

    // Dark-filled cell uses uniform theme text color (never currentColor/white).
    const darkCss = paintCellStyle(darkHeader, cellAt, true);
    expect(darkCss.borderTop).toBe("1px solid var(--mantine-color-text)");
    expect(darkCss.borderLeft).toBe("1px solid var(--mantine-color-text)");

    // Light cell touching plain outer left keeps uniform outer border, suppresses duplicate top seam,
    // and paints light-light interior right seam with dark-slate Dark Mode contrast.
    const lightLeftCss = paintCellStyle(lightLeft, cellAt, true);
    expect(lightLeftCss.borderTop).toBeUndefined();
    expect(lightLeftCss.borderLeft).toBe("1px solid var(--mantine-color-text)");
    expect(lightLeftCss.borderRight).toBe(
      "1px solid light-dark(var(--mantine-color-text), var(--mantine-color-dark-5))",
    );

    // Adjacent right light cell suppresses duplicate left seam while keeping outer right uniform.
    const lightRightCss = paintCellStyle(lightRight, cellAt, true);
    expect(lightRightCss.borderLeft).toBeUndefined();
    expect(lightRightCss.borderRight).toBe(
      "1px solid var(--mantine-color-text)",
    );
  });

  test("honors stronger neighbor borders, visible-axis merge clipping, showGridlines=false, and explicit RGB contrast safety", () => {
    const thinLeft = makePainted(0, 0, {
      borders: [{ edge: "right", width: 1, color: null, pattern: "solid" }],
    });
    const doubleRight = makePainted(0, 1, {
      borders: [{ edge: "left", width: 3, color: null, pattern: "double" }],
    });
    // Merged cell spanning rows 0..999999 where only rows [0, 1] are visible in the viewport.
    const hugeMerge: PaintedCell = {
      ...makePainted(0, 2, {
        background: "#E0F2FE",
        borders: [
          { edge: "left", width: 1, color: null, pattern: "solid" },
          { edge: "right", width: 2, color: "#1E3A5F", pattern: "solid" },
        ],
      }),
      merge: { row: 0, column: 2, rows: 1000000, columns: 1 },
    };
    const neighborRow0 = makePainted(0, 3, { background: "#DCFCE7" });
    const neighborRow1 = makePainted(1, 3, { background: "#DCFCE7" });
    const unborderedPlain = makePainted(2, 0, {});
    const borderedBesidePlain = makePainted(2, 1, {
      borders: [{ edge: "left", width: 1, color: "#E5E7EB", pattern: "solid" }],
    });

    const cellAt = new Map<number, PaintedCell>([
      [0 * 16384 + 0, thinLeft],
      [0 * 16384 + 1, doubleRight],
      [0 * 16384 + 2, hugeMerge],
      [1 * 16384 + 2, hugeMerge],
      [0 * 16384 + 3, neighborRow0],
      [1 * 16384 + 3, neighborRow1],
      [2 * 16384 + 0, unborderedPlain],
      [2 * 16384 + 1, borderedBesidePlain],
    ]);
    const visible = { rows: [0, 1, 2], cols: [0, 1, 2, 3] };

    // Stronger 3px double border on right cell suppresses weaker 1px thin right border on left cell.
    expect(paintCellStyle(thinLeft, cellAt, true, visible).borderRight).toBe(
      "none",
    );
    expect(paintCellStyle(doubleRight, cellAt, true, visible).borderLeft).toBe(
      "3px double var(--mantine-color-text)",
    );

    // Massive merge intersected with visible rows completes cleanly and keeps explicit RGB border on filled cell.
    const mergeCss = paintCellStyle(hugeMerge, cellAt, true, visible);
    expect(mergeCss.borderRight).toBe("2px solid #1E3A5F");

    // showGridlines=false does not emit borderRight:"none" on plain unbordered neighbors.
    expect(
      paintCellStyle(unborderedPlain, cellAt, false, visible).borderRight,
    ).toBeUndefined();

    // Explicit light RGB border on transparent cell uses contrast-safe light-dark() wrapper.
    expect(
      paintCellStyle(borderedBesidePlain, cellAt, true, visible).borderLeft,
    ).toBe("1px solid light-dark(var(--mantine-color-default-border),#E5E7EB)");
  });
});

describe("GC10-05 stable row gutter and freeze-pane merge geometry", () => {
  test("computes sheet-level row gutter width without mid-scroll jumps", () => {
    expect(rowGutterForCapacity(1)).toBe("3.25rem");
    expect(rowGutterForCapacity(128)).toBe("3.25rem");
    expect(rowGutterForCapacity(9_999)).toBe("3.25rem");
    expect(rowGutterForCapacity(10_000)).toBe("4rem");
    expect(rowGutterForCapacity(99_999)).toBe("4rem");
    expect(rowGutterForCapacity(100_000)).toBe("4.5rem");
  });

  test("freezes merged ranges only when their full span fits inside frozenRows/frozenColumns", () => {
    // Unmerged cells
    expect(isCellFrozenX(0, 1)).toBe(true);
    expect(isCellFrozenX(1, 1)).toBe(false);
    expect(isCellFrozenX(0, 0)).toBe(false);
    expect(isCellFrozenY(0, 1)).toBe(true);
    expect(isCellFrozenY(1, 1)).toBe(false);
    expect(isCellFrozenY(0, 0)).toBe(false);

    // Spanning horizontal banner A15:G15 with Freeze Panes at B2 (frozenRows=1, frozenColumns=1):
    // must NOT freeze on X (no overhang into unfrozen columns) and NOT freeze on Y.
    const bannerA15G15 = { row: 14, column: 0, rows: 1, columns: 7 };
    expect(isCellFrozenX(0, 1, bannerA15G15)).toBe(false);
    expect(isCellFrozenY(14, 1, bannerA15G15)).toBe(false);

    // Top banner A1:G1 with Freeze Panes at B2: frozen on Y (fits inside frozenRows=1), scrolls on X.
    const topBannerA1G1 = { row: 0, column: 0, rows: 1, columns: 7 };
    expect(isCellFrozenX(0, 1, topBannerA1G1)).toBe(false);
    expect(isCellFrozenY(0, 1, topBannerA1G1)).toBe(true);

    // Vertical merge A1:A5 with Freeze Panes at B2: frozen on X (fits inside frozenColumns=1), scrolls on Y.
    const sideMergeA1A5 = { row: 0, column: 0, rows: 5, columns: 1 };
    expect(isCellFrozenX(0, 1, sideMergeA1A5)).toBe(true);
    expect(isCellFrozenY(0, 1, sideMergeA1A5)).toBe(false);

    // Fully contained merge A1:B2 inside C3 freeze (frozenRows=2, frozenColumns=2): frozen on both axes.
    const cornerMerge = { row: 0, column: 0, rows: 2, columns: 2 };
    expect(isCellFrozenX(0, 2, cornerMerge)).toBe(true);
    expect(isCellFrozenY(0, 2, cornerMerge)).toBe(true);

    // Freeze boundary clipping: A5 scrolled into row 1 behind frozen A1:G1 is fully clipped,
    // partially scrolled A6 clips only the portion above frozenTop, B1 clips at frozenLeft,
    // dual-axis clipping combines both insets, straddling merges inside multi-row freezes clip
    // against their start boundary, left-overflowing cells clip overhanging spans at frozenLeft,
    // and unclipped scrolled cells & spanning top banner A1:G1 return undefined.
    expect(freezeClipPath(112, 24, 0, 0, 0, 29)).toBe("inset(100%)");
    expect(freezeClipPath(112, 24, 0, 24, 0, 29)).toBe(
      "inset(5px -100vw -100vw -100vw)",
    );
    expect(freezeClipPath(112, 29, 60, 0, 112, 0)).toBe(
      "inset(-100vw -100vw -100vw 52px)",
    );
    expect(freezeClipPath(112, 24, 60, 24, 112, 29)).toBe(
      "inset(5px -100vw -100vw 52px)",
    );
    expect(freezeClipPath(112, 72, 0, 0, 0, 29)).toBe(
      "inset(29px -100vw -100vw -100vw)",
    );
    expect(freezeClipPath(112, 29, 160, 0, 112, 0, 112)).toBe(
      "inset(-100vw -100vw -100vw -48px)",
    );
    expect(freezeClipPath(112, 24, 120, 40, 112, 29)).toBeUndefined();
    expect(freezeClipPath(784, 29, -180, 0, 0, 0)).toBeUndefined();
  });
});

describe("GC10-07 CalcPicker duplicate workbook disambiguation", () => {
  test("keeps unique titles clean, adds folder paths on duplicates, and falls back to short ID when folder paths collide", () => {
    const choices = [
      { id: "111111aa-0000", title: "Unique Budget" },
      { id: "222222bb-0000", title: "Q3 Report" },
      { id: "333333cc-0000", title: "Q3 Report" },
      { id: "444444dd-0000", title: "Q3 Report" },
      { id: "555555ee-0000", title: "Shared Root" },
      { id: "666666ff-0000", title: "Shared Root" },
    ];
    const folders: Record<string, string[]> = {
      "222222bb-0000": ["Finance", "2026"],
      "333333cc-0000": ["Ops"],
      "444444dd-0000": ["Ops"],
      "555555ee-0000": [],
      "666666ff-0000": [],
    };
    const formatted = formatWorkbookChoices(
      choices,
      "Untitled",
      (id) => folders[id] ?? [],
    );
    expect(formatted).toEqual([
      { value: "111111aa-0000", label: "Unique Budget" },
      { value: "222222bb-0000", label: "Q3 Report (Finance / 2026)" },
      { value: "333333cc-0000", label: "Q3 Report (Ops · 333333)" },
      { value: "444444dd-0000", label: "Q3 Report (Ops · 444444)" },
      { value: "555555ee-0000", label: "Shared Root (555555)" },
      { value: "666666ff-0000", label: "Shared Root (666666)" },
    ]);
  });
});
