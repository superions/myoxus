// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import { Badge, ContextMenu } from "@myoxus/ui-facade";
import {
  addressName,
  columnName,
  type CellStyle,
  type WorkbookSession,
  type SheetAxis,
  type Line,
  type PaintedCell,
  type Rectangle,
} from "@virgultum/content/workbook";
import {
  type CSSProperties,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { readCells, writeCells } from "./clipboard";
import { type EmbeddedContextActions, GridContextMenu } from "./context-menu";
import { useRangeDrag } from "./range-drag";
import { ColumnFilterButton } from "./tools";
import { EntryField } from "./entry";
import "./grid.css";

// Excel styles affect the authored content only. Resolve automatic ink or
// paper against the supplied counterpart when one side is explicit.
function luminance(hex: string) {
  const linear = [1, 3, 5]
    .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
}
function fillTone(background?: string): "light" | "dark" | undefined {
  if (!background || !/^#[0-9a-f]{6}$/i.test(background)) return undefined;
  return luminance(background) > 0.179 ? "light" : "dark";
}
const cellSlotKey = (row: number, column: number) => row * 16384 + column;
type BorderEdge = "top" | "right" | "bottom" | "left";
type BorderSpec = CellStyle["borders"][number];

function borderStrength(b: BorderSpec): number {
  const patternRank =
    b.pattern === "double"
      ? 4
      : b.pattern === "solid"
        ? 3
        : b.pattern === "dashed"
          ? 2
          : 1;
  return b.width * 10 + patternRank;
}

function borderOn(
  cell: PaintedCell | undefined,
  edge: BorderEdge,
): BorderSpec | undefined {
  return cell?.style?.borders.find((b) => b.edge === edge);
}

function cellFillTone(
  cell: PaintedCell | undefined,
): "light" | "dark" | undefined {
  const bg = cell?.cell?.conditional?.background ?? cell?.style?.background;
  return fillTone(bg ?? undefined);
}

export interface VisibleAxes {
  readonly rows: readonly number[];
  readonly cols: readonly number[];
}

function everyNeighbor(
  cell: PaintedCell,
  edge: BorderEdge,
  cellAt: ReadonlyMap<number, PaintedCell>,
  visible: VisibleAxes | undefined,
  predicate: (neighbor: PaintedCell | undefined) => boolean,
): boolean {
  const r0 = cell.row;
  const r1 = r0 + (cell.merge?.rows ?? 1) - 1;
  const c0 = cell.column;
  const c1 = c0 + (cell.merge?.columns ?? 1) - 1;
  if (edge === "left" || edge === "right") {
    const col = edge === "left" ? c0 - 1 : c1 + 1;
    if (col < 0) return predicate(undefined);
    if (!cell.merge || r0 === r1) {
      return predicate(cellAt.get(cellSlotKey(r0, col)));
    }
    let matched = false;
    if (visible) {
      for (const r of visible.rows) {
        if (r < r0 || r > r1) continue;
        matched = true;
        if (!predicate(cellAt.get(cellSlotKey(r, col)))) return false;
      }
    } else {
      for (let r = r0; r <= r1; r++) {
        matched = true;
        if (!predicate(cellAt.get(cellSlotKey(r, col)))) return false;
      }
    }
    return matched;
  }
  const row = edge === "top" ? r0 - 1 : r1 + 1;
  if (row < 0) return predicate(undefined);
  if (!cell.merge || c0 === c1) {
    return predicate(cellAt.get(cellSlotKey(row, c0)));
  }
  let matched = false;
  if (visible) {
    for (const c of visible.cols) {
      if (c < c0 || c > c1) continue;
      matched = true;
      if (!predicate(cellAt.get(cellSlotKey(row, c)))) return false;
    }
  } else {
    for (let c = c0; c <= c1; c++) {
      matched = true;
      if (!predicate(cellAt.get(cellSlotKey(row, c)))) return false;
    }
  }
  return matched;
}

/** Paint-only cell styling. Keeps `PaintedCell.style.borders` pure while
 * deduplicating adjacent seams, suppressing default grey gridlines behind
 * authored borders, and giving automatic borders uniform perimeter contrast. */
export function paintCellStyle(
  painted: PaintedCell,
  cellAt: ReadonlyMap<number, PaintedCell>,
  showGridlines = true,
  visible?: VisibleAxes,
): CSSProperties {
  const { cell, style: s, width, height } = painted;
  const css: CSSProperties = { width, height };
  if (cell?.kind === "NUMBER") css.textAlign = "right";
  if (cell?.kind === "ERROR" || cell?.kind === "BOOLEAN")
    css.textAlign = "center";
  if (cell?.kind === "ERROR") css.color = "var(--mantine-color-error)";
  const cf = cell?.conditional;
  const background = cf?.background ?? s?.background;
  const foreground = cf?.foreground ?? s?.foreground;
  if (background) {
    css.backgroundColor = background;
    css.color =
      foreground ??
      (luminance(background) > 0.179
        ? "var(--mantine-color-black)"
        : "var(--mantine-color-white)");
  } else if (foreground) {
    // Leave the sheet background automatic. Use theme ink on the low-contrast side.
    css.color =
      luminance(foreground) > 0.179
        ? "light-dark(var(--mantine-color-text)," + foreground + ")"
        : "light-dark(" + foreground + ",var(--mantine-color-text))";
  }
  const bold = cf?.bold ?? s?.bold;
  const italic = cf?.italic ?? s?.italic;
  const underline = cf?.underline ?? s?.underline;
  const strike = cf?.strike ?? s?.strike;
  if (bold) css.fontWeight = "bold";
  if (italic) css.fontStyle = "italic";
  if (underline || strike)
    css.textDecoration = [underline && "underline", strike && "line-through"]
      .filter(Boolean)
      .join(" ");
  if (s) {
    if (s.font)
      css.fontFamily = JSON.stringify(s.font) + ", var(--mantine-font-family)";
    if (s.fontSize) css.fontSize = s.fontSize + "pt";
    if (s.wrap) css.whiteSpace = "pre-wrap";
    if (s.horizontal === "LEFT") css.textAlign = "left";
    if (s.horizontal === "RIGHT") css.textAlign = "right";
    if (s.horizontal === "CENTER" || s.horizontal === "CENTER_ACROSS")
      css.textAlign = "center";
    css.alignContent =
      s.vertical === "CENTER"
        ? "center"
        : s.vertical === "TOP"
          ? "start"
          : "end";
  }

  const myTone = fillTone(background ?? undefined);
  const hasBorders = Boolean(s?.borders.length);

  const resolveEdge = (
    edge: BorderEdge,
    opposite: BorderEdge,
    suppressOnEqual: boolean,
  ) => {
    const b = hasBorders ? borderOn(painted, edge) : undefined;
    if (!b) {
      // Suppress default grey gridline when the neighbor paints an authored edge against it.
      if (
        showGridlines &&
        (edge === "right" || edge === "bottom") &&
        everyNeighbor(
          painted,
          edge,
          cellAt,
          visible,
          (n) => borderOn(n, opposite) !== undefined,
        )
      ) {
        if (edge === "right") css.borderRight = "none";
        else css.borderBottom = "none";
      }
      return;
    }

    const myRank = borderStrength(b);
    const suppressedByNeighbor = everyNeighbor(
      painted,
      edge,
      cellAt,
      visible,
      (n) => {
        const nb = borderOn(n, opposite);
        if (!nb) return false;
        const nbRank = borderStrength(nb);
        return suppressOnEqual ? nbRank >= myRank : nbRank > myRank;
      },
    );
    if (suppressedByNeighbor) {
      if (edge === "right") css.borderRight = "none";
      else if (edge === "bottom") css.borderBottom = "none";
      return;
    }

    let color: string;
    if (!b.color) {
      // Automatic OOXML borders (indexed="64"): keep enclosing perimeters uniform
      // via theme text color, while giving interior seams between two light pastel
      // fills crisp dark-slate contrast in Dark Mode.
      const lightOnBothSides =
        myTone === "light" &&
        everyNeighbor(
          painted,
          edge,
          cellAt,
          visible,
          (n) => cellFillTone(n) === "light",
        );
      color = lightOnBothSides
        ? "light-dark(var(--mantine-color-text), var(--mantine-color-dark-5))"
        : "var(--mantine-color-text)";
    } else {
      color =
        background || !/^#[0-9a-f]{6}$/i.test(b.color)
          ? b.color
          : luminance(b.color) > 0.179
            ? "light-dark(var(--mantine-color-default-border)," + b.color + ")"
            : "light-dark(" + b.color + ",var(--mantine-color-dimmed))";
    }
    const border = b.width + "px " + b.pattern + " " + color;
    if (edge === "bottom") css.borderBottom = border;
    else if (edge === "top") css.borderTop = border;
    else if (edge === "left") css.borderLeft = border;
    else css.borderRight = border;
  };

  resolveEdge("top", "bottom", true);
  resolveEdge("left", "right", true);
  resolveEdge("bottom", "top", false);
  resolveEdge("right", "left", false);
  return css;
}

/** Extract only surface, typography, and flex vertical-alignment tokens from
 * `paintCellStyle` for `.workbook-cell-entry` (never width, height, borders, or alignContent). */
export function cellEntryStyle(
  painted: PaintedCell,
  cellAt: ReadonlyMap<number, PaintedCell>,
  showGridlines = true,
  visible?: VisibleAxes,
): CSSProperties {
  const paintedCss = paintCellStyle(painted, cellAt, showGridlines, visible);
  const vertical = painted.style?.vertical;
  const alignItems: CSSProperties["alignItems"] =
    !painted.style || vertical === "CENTER"
      ? "center"
      : vertical === "TOP"
        ? "flex-start"
        : "flex-end";
  return {
    backgroundColor: paintedCss.backgroundColor ?? "var(--mantine-color-body)",
    color: paintedCss.color ?? "var(--mantine-color-text)",
    fontFamily: paintedCss.fontFamily,
    fontSize: paintedCss.fontSize,
    fontWeight: paintedCss.fontWeight,
    fontStyle: paintedCss.fontStyle,
    textAlign: paintedCss.textAlign,
    alignItems,
  };
}

// Keep the scroll spacer below browser layout limits. Painting uses viewport
// coordinates so a one-pixel grid line stays sharp even near row 1,048,576.
const span = (length: number) => Math.min(length, 8_000_000);
const scale = (length: number, space: number) =>
  length > span(length) ? (length - space) / (span(length) - space) : 1;

/** Sheet-level row-header gutter width: fits rows 1..9,999 without mid-scroll jumps. */
export function rowGutterForCapacity(rowCount: number): string {
  if (rowCount > 99_999) return "4.5rem";
  if (rowCount > 9_999) return "4rem";
  return "3.25rem";
}

/** A cell or merged range is frozen on X only when its entire horizontal span lies inside frozenColumns. */
export function isCellFrozenX(
  column: number,
  frozenColumns: number,
  merge?: Rectangle,
): boolean {
  return frozenColumns > 0 && column + (merge?.columns ?? 1) <= frozenColumns;
}

/** A cell or merged range is frozen on Y only when its entire vertical span lies inside frozenRows. */
export function isCellFrozenY(
  row: number,
  frozenRows: number,
  merge?: Rectangle,
): boolean {
  return frozenRows > 0 && row + (merge?.rows ?? 1) <= frozenRows;
}

/** Clip cells or handles scrolling across a freeze boundary (including left-overflowing
 * text) so they never paint over or intercept clicks on frozen rows/columns. */
export function freezeClipPath(
  width: number,
  height: number,
  cellX: number,
  cellY: number,
  clipBoundaryX: number,
  clipBoundaryY: number,
  overflowLeft = 0,
): string | undefined {
  const needsTop = clipBoundaryY > 0 && cellY < clipBoundaryY;
  const needsLeft = clipBoundaryX > 0 && cellX - overflowLeft < clipBoundaryX;
  if (!needsTop && !needsLeft) return undefined;
  const clipTop = needsTop ? clipBoundaryY - cellY : 0;
  const clipLeft = needsLeft ? clipBoundaryX - cellX : 0;
  if (
    width <= 0 ||
    height <= 0 ||
    (needsTop && clipTop >= height) ||
    (needsLeft && clipLeft >= width)
  ) {
    return "inset(100%)";
  }
  const topEdge = needsTop ? `${clipTop}px` : "-100vw";
  const leftEdge = needsLeft ? `${clipLeft}px` : "-100vw";
  return `inset(${topEdge} -100vw -100vw ${leftEdge})`;
}

function align(
  node: HTMLDivElement,
  corner: HTMLDivElement,
  session: WorkbookSession,
  showHeaders: boolean,
) {
  const view = session.view!;
  const gutterLeft = showHeaders ? corner.offsetWidth : 0;
  const gutterTop = showHeaders ? corner.offsetHeight : 0;
  node.scrollTo(
    view.left /
      scale(view.columns.length, Math.max(0, node.clientWidth - gutterLeft)),
    view.top /
      scale(view.rows.length, Math.max(0, node.clientHeight - gutterTop)),
  );
}

export function WorkbookGrid({
  session,
  onEscape,
  onActivate,
  onFindShortcut,
  embeddedActions,
  gridlines,
  showHeaders = true,
  active: gridActive = true,
}: {
  session: WorkbookSession;
  onEscape?: () => void;
  onActivate?: () => void;
  onFindShortcut?: (replace: boolean) => void;
  embeddedActions?: EmbeddedContextActions;
  gridlines?: boolean;
  showHeaders?: boolean;
  active?: boolean;
}) {
  const t = useI18n();
  const labels = {
    CHART: t["com.myoxus.workbook.chart"](),
    CONTROL: t["com.myoxus.workbook.control"](),
    IMAGE: t["com.myoxus.workbook.image"](),
    SLICER: t["com.myoxus.workbook.slicer"](),
    SHAPE: t["com.myoxus.workbook.shape"](),
  };
  const { edit, selection } = session;
  const drag = useRangeDrag(session);
  const structure = edit.structure;
  const [contextAxis, setContextAxis] = useState<SheetAxis>();
  useLayoutEffect(() => {
    const cancel = () => structure.end(false);
    window.addEventListener("blur", cancel);
    return () => window.removeEventListener("blur", cancel);
  }, [structure]);
  const grid = useRef<HTMLDivElement>(null);
  const spacer = useRef<HTMLDivElement>(null);
  const corner = useRef<HTMLDivElement>(null);
  const contentBox = useRef<{ width: number; height: number } | null>(null);
  const initialKeyGuardRef = useRef<string | null>(null);
  const prefix = useId();
  const menuId = useId();
  const view = session.view!;
  const viewport = session.viewport!;
  const { active, sheet } = view;
  const rowGutter = showHeaders
    ? rowGutterForCapacity(view.rows.count)
    : undefined;
  const [metrics, setMetrics] = useState({
    gutterLeft: 0,
    gutterTop: 0,
    planeWidth: 0,
    planeHeight: 0,
  });
  useLayoutEffect(() => {
    const node = grid.current!,
      origin = corner.current!,
      spacerNode = spacer.current!;
    const syncSpacer = () => {
      const gLeft = showHeaders ? origin.offsetWidth : 0,
        gTop = showHeaders ? origin.offsetHeight : 0;
      spacerNode.style.width = `${span(view.columns.length) + gLeft}px`;
      spacerNode.style.height = `${span(view.rows.length) + gTop}px`;
      return { gLeft, gTop };
    };
    syncSpacer();
    align(node, origin, session, showHeaders);
    const update = (entries?: ResizeObserverEntry[]) => {
      if (entries) {
        for (const entry of entries) {
          if (entry.target === node && entry.contentBoxSize?.length) {
            const box = entry.contentBoxSize[0];
            contentBox.current = {
              width: Math.floor(box.inlineSize),
              height: Math.floor(box.blockSize),
            };
          }
        }
      }
      const { gLeft, gTop } = syncSpacer();
      const rawW = node.clientWidth,
        rawH = node.clientHeight;
      // Floor subpixel scrollport dimensions (at most 1px below rounded clientWidth/Height)
      // so sticky .workbook-plane never overflows fractional containers and ignores stale cache on growth.
      const pWidth =
        rawW > 0 && contentBox.current?.width === rawW - 1 ? rawW - 1 : rawW;
      const pHeight =
        rawH > 0 && contentBox.current?.height === rawH - 1 ? rawH - 1 : rawH;
      setMetrics((prev) =>
        prev.gutterLeft === gLeft &&
        prev.gutterTop === gTop &&
        prev.planeWidth === pWidth &&
        prev.planeHeight === pHeight
          ? prev
          : {
              gutterLeft: gLeft,
              gutterTop: gTop,
              planeWidth: pWidth,
              planeHeight: pHeight,
            },
      );
      const width = Math.max(0, pWidth - gLeft),
        height = Math.max(0, pHeight - gTop);
      session.layout(
        Math.round(node.scrollLeft * scale(view.columns.length, width)),
        Math.round(node.scrollTop * scale(view.rows.length, height)),
        width,
        height,
      );
    };
    const onScroll = () => update();
    const observer = new ResizeObserver((entries) => update(entries));
    observer.observe(node);
    observer.observe(origin);
    node.addEventListener("scroll", onScroll);
    update();
    return () => {
      observer.disconnect();
      node.removeEventListener("scroll", onScroll);
    };
  }, [session, view, showHeaders, rowGutter]);
  useLayoutEffect(() => {
    if (!session.view?.bounds && session.edit.enabled && !session.edit.draft)
      grid.current?.focus({ preventScroll: true });
  }, [session]);
  const reveal = session.revealVersion;
  const previous = useRef(reveal);
  useLayoutEffect(() => {
    if (previous.current === reveal) return;
    previous.current = reveal;
    const node = grid.current!;
    align(node, corner.current!, session, showHeaders);
    if (!session.edit.draft) node.focus({ preventScroll: true });
  }, [reveal, view, session, showHeaders]);
  const gutterLeft = showHeaders ? metrics.gutterLeft : 0;
  const gutterTop = showHeaders ? metrics.gutterTop : 0;
  const frozenTop = view.rows.offset(sheet.frozenRows);
  const frozenLeft = view.columns.offset(sheet.frozenColumns);
  const x = (column: number, left: number, merge?: Rectangle) =>
    left - (isCellFrozenX(column, sheet.frozenColumns, merge) ? 0 : view.left);
  const y = (row: number, top: number, merge?: Rectangle) =>
    top - (isCellFrozenY(row, sheet.frozenRows, merge) ? 0 : view.top);
  const freezeBoundaryX = (column: number, frozenX: boolean) =>
    frozenX || sheet.frozenColumns === 0
      ? 0
      : column >= sheet.frozenColumns
        ? frozenLeft
        : view.columns.offset(column);
  const freezeBoundaryY = (row: number, frozenY: boolean) =>
    frozenY || sheet.frozenRows === 0
      ? 0
      : row >= sheet.frozenRows
        ? frozenTop
        : view.rows.offset(row);
  const place = ({
    row,
    column,
    left,
    top,
    width,
    height,
    merge,
    overflowLeft = 0,
    elevateOverflow = false,
  }: {
    row: number;
    column: number;
    left: number;
    top: number;
    width?: number;
    height?: number;
    merge?: Rectangle;
    overflowLeft?: number;
    elevateOverflow?: boolean;
  }): CSSProperties => {
    const frozenX = isCellFrozenX(column, sheet.frozenColumns, merge),
      frozenY = isCellFrozenY(row, sheet.frozenRows, merge);
    const cellX = x(column, left, merge),
      cellY = y(row, top, merge);
    const clipPath =
      width !== undefined && height !== undefined
        ? freezeClipPath(
            width,
            height,
            cellX,
            cellY,
            freezeBoundaryX(column, frozenX),
            freezeBoundaryY(row, frozenY),
            overflowLeft,
          )
        : undefined;
    return {
      left: gutterLeft + cellX,
      top: gutterTop + cellY,
      ...(frozenX || frozenY
        ? {
            zIndex: frozenX && frozenY ? 5 : 4,
            backgroundColor: "var(--mantine-color-body)",
          }
        : clipPath && elevateOverflow
          ? // Keep clipped right-overflowing cells above later empty neighbors once clipPath forms a stacking context.
            { zIndex: 1 }
          : {}),
      ...(clipPath ? { clipPath } : {}),
    };
  };
  const rows = new Map<number, PaintedCell[]>();
  const cellAt = new Map<number, PaintedCell>();
  const visibleRowList = viewport.rows.map((r) => r.index);
  const visibleColList = viewport.columns.map((c) => c.index);
  const visibleAxes: VisibleAxes = {
    rows: visibleRowList,
    cols: visibleColList,
  };
  for (const c of viewport.cells) {
    if (!rows.has(c.row)) rows.set(c.row, []);
    rows.get(c.row)!.push(c);
    if (!c.merge) {
      cellAt.set(cellSlotKey(c.row, c.column), c);
    } else {
      const mEndRow = c.merge.row + c.merge.rows;
      const mEndCol = c.merge.column + c.merge.columns;
      for (const vr of visibleRowList) {
        if (vr < c.merge.row || vr >= mEndRow) continue;
        for (const vc of visibleColList) {
          if (vc < c.merge.column || vc >= mEndCol) continue;
          cellAt.set(cellSlotKey(vr, vc), c);
        }
      }
      cellAt.set(cellSlotKey(c.row, c.column), c);
    }
  }
  // Paint a single outline across the projected cells, including frozen
  // panes. Virtualization can remove either endpoint during a drag.
  const ranges = edit.fill.target
    ? [edit.fill.target]
    : edit.formula.help?.references.filter((r) => r.sheetId === sheet.id);
  function rangeStyle(c: PaintedCell): CSSProperties {
    const hit = ranges?.find(
      (r) =>
        c.row >= r.row &&
        c.row < r.row + r.rows &&
        c.column >= r.column &&
        c.column < r.column + r.columns,
    );
    if (!hit) return {};
    const edges = [
      c.row === hit.row && "0 2px",
      c.row === hit.row + hit.rows - 1 && "0 -2px",
      c.column === hit.column && "2px 0",
      c.column === hit.column + hit.columns - 1 && "-2px 0",
    ]
      .filter(Boolean)
      .map((side) => "inset " + side + " var(--mantine-primary-color-filled)");
    return {
      boxShadow: [
        ...edges,
        "inset 0 0 0 100vmax var(--mantine-primary-color-light)",
      ].join(","),
    };
  }
  const showGridlines = gridlines ?? sheet.gridlines;
  const handle =
    gridActive &&
    edit.available &&
    !edit.pending &&
    !edit.fill.active &&
    viewport.cells.find(
      (c) =>
        c.row === selection.row + selection.rows - 1 &&
        c.column === selection.column + selection.columns - 1 &&
        !c.merge,
    );
  const selected = viewport.cells.find(
    (c) => c.row === active.row && c.column === active.column,
  );
  const inlineEditorActive = Boolean(
    edit.draft &&
    selected &&
    (!edit.formula.active ||
      (edit.draft.field === "cell" && edit.draft.origin.sheetId === sheet.id)),
  );
  useLayoutEffect(() => {
    if (!inlineEditorActive) {
      initialKeyGuardRef.current = null;
    }
  }, [inlineEditorActive]);
  function grip(axis: SheetAxis, line: Line) {
    if (!edit.enabled || edit.pending) return null;
    const rows = axis === "ROWS";
    const enabled = structure.canSize(axis);
    const title = enabled
      ? rows
        ? t["com.myoxus.workbook.resize-row"]()
        : t["com.myoxus.workbook.resize-column"]()
      : t["com.myoxus.workbook.protected"]();
    return (
      <span
        aria-hidden="true"
        data-resize={axis}
        data-disabled={!enabled}
        title={title}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.preventDefault();
          e.stopPropagation();
          if (!enabled) return;
          grid.current?.focus({ preventScroll: true });
          e.currentTarget.setPointerCapture(e.pointerId);
          structure.begin(
            axis,
            line.index,
            rows ? e.clientY : e.clientX,
            line.size,
          );
        }}
        onPointerMove={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId))
            structure.move(rows ? e.clientY : e.clientX);
        }}
        onPointerUp={(e) => {
          if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
          structure.move(rows ? e.clientY : e.clientX);
          structure.end(true);
        }}
        onLostPointerCapture={() => structure.end(false)}
        onPointerCancel={() => structure.end(false)}
      />
    );
  }
  const sizing = structure.drag;
  const contextEnabled = Boolean(
    edit.clipboard.enabled || edit.enabled || embeddedActions,
  );
  const autoFilter = !view.bounds ? sheet.autoFilter : null;
  const painterSource =
    edit.formatPainter?.source.sheetId === sheet.id
      ? edit.formatPainter.source
      : null;
  return (
    <ContextMenu
      asChild
      disabled={!contextEnabled}
      key={structure.revision}
      contentProps={{ id: menuId }}
      onOpenChange={(open) => {
        if (
          !open &&
          document.getElementById(menuId)?.contains(document.activeElement)
        )
          grid.current?.focus({ preventScroll: true });
      }}
      items={
        <GridContextMenu
          session={session}
          axis={contextAxis}
          embeddedActions={embeddedActions}
        />
      }
    >
      <div
        onContextMenu={(e) => {
          if (!contextEnabled) return;
          const el = (e.target as Element).closest<HTMLElement>(
            "[data-line],[role=gridcell]",
          );
          if (!el) {
            e.preventDefault();
            return;
          }
          onActivate?.();
          e.currentTarget.focus({ preventScroll: true });
          const axis = el.dataset.line as SheetAxis | undefined;
          if (axis) structure.header(axis, Number(el.dataset.index), true);
          else
            structure.context({
              row: Number(el.dataset.row),
              column: Number(el.dataset.column),
            });
          setContextAxis(axis ?? structure.band?.axis);
        }}
        ref={grid}
        role="grid"
        tabIndex={0}
        className="workbook-grid"
        aria-readonly={!edit.enabled}
        aria-multiselectable
        aria-label={sheet.name + " " + addressName(active)}
        aria-rowcount={view.rows.count + 1}
        aria-colcount={view.columns.count + 1}
        aria-activedescendant={
          selected ? prefix + addressName(active) : undefined
        }
        aria-busy={viewport.pending}
        data-embedded={!!view.bounds}
        data-gridlines={showGridlines}
        data-headers={showHeaders}
        data-grid-active={gridActive}
        data-format-painter={edit.formatPainter ? "true" : undefined}
        style={
          {
            ...(rowGutter ? { "--row-gutter": rowGutter } : {}),
            ...(metrics.planeWidth > 0
              ? { "--plane-width": `${metrics.planeWidth}px` }
              : {}),
            ...(metrics.planeHeight > 0
              ? { "--plane-height": `${metrics.planeHeight}px` }
              : {}),
          } as CSSProperties
        }
        {...drag.handlers}
        onCopy={(event) => {
          if (
            event.currentTarget !== event.target ||
            edit.pending ||
            !edit.clipboard.enabled
          )
            return;
          event.preventDefault();
          event.stopPropagation();
          void edit.clipboard.copy(writeCells);
        }}
        onPaste={(event) => {
          if (
            event.currentTarget !== event.target ||
            edit.pending ||
            !edit.enabled
          )
            return;
          event.preventDefault();
          event.stopPropagation();
          const text = event.clipboardData.getData("text/plain"),
            html = event.clipboardData.getData("text/html");
          void edit.clipboard.paste(async () => ({ text, html }));
        }}
        onKeyDown={(event) => {
          if (event.currentTarget !== event.target || edit.pending) return;
          if (structure.drag) {
            event.preventDefault();
            event.stopPropagation();
            if (event.key === "Escape") structure.end(false);
            return;
          }
          if (edit.fill.active) {
            event.preventDefault();
            event.stopPropagation();
            if (event.key === "Escape") drag.cancel();
            return;
          }
          if (event.key === "Escape" && edit.formatPainter) {
            event.preventDefault();
            event.stopPropagation();
            edit.cancelFormatPainter();
            return;
          }
          if (event.key === "Escape" && onEscape) {
            event.preventDefault();
            event.stopPropagation();
            onEscape();
            return;
          }
          if (
            contextEnabled &&
            (event.key === "ContextMenu" ||
              (event.shiftKey && event.key === "F10"))
          ) {
            event.preventDefault();
            event.stopPropagation();
            // The grid owns keyboard focus. Anchor the shared pointer menu
            // to its active descendant, preserving both selection corners.
            const cell = event.currentTarget.querySelector<HTMLElement>(
              '[data-origin="true"]',
            );
            if (cell) {
              const box = cell.getBoundingClientRect();
              cell.dispatchEvent(
                new MouseEvent("contextmenu", {
                  bubbles: true,
                  cancelable: true,
                  clientX: box.left + 4,
                  clientY: box.bottom,
                }),
              );
            }
            return;
          }
          if ((event.ctrlKey || event.metaKey) && !event.altKey) {
            const key = event.key.toLowerCase();
            if (!event.shiftKey && key === "f" && onFindShortcut) {
              event.preventDefault();
              event.stopPropagation();
              onFindShortcut(false);
              return;
            }
            if (
              !event.shiftKey &&
              key === "h" &&
              onFindShortcut &&
              edit.enabled
            ) {
              event.preventDefault();
              event.stopPropagation();
              onFindShortcut(true);
              return;
            }
            if (key === "c" || (key === "v" && !event.shiftKey)) {
              event.stopPropagation();
              return;
            }
            if (!edit.enabled) return;
            if (
              !event.shiftKey &&
              (key === "b" || key === "i" || key === "u")
            ) {
              event.preventDefault();
              event.stopPropagation();
              edit.toggle(
                key === "b" ? "bold" : key === "i" ? "italic" : "underline",
              );
              return;
            }
            if (
              key === "z" ||
              key === "y" ||
              key === "v" ||
              (key === "d" && selection.rows > 1) ||
              (key === "r" && selection.columns > 1)
            ) {
              event.preventDefault();
              event.stopPropagation();
              if (key === "v") void edit.clipboard.paste(readCells, true);
              else if (key === "z" || key === "y")
                edit.history(key === "y" || event.shiftKey ? "REDO" : "UNDO");
              else edit.fill.shortcut(key === "d");
              return;
            }
          }
          if (
            (event.ctrlKey || event.metaKey || event.altKey) &&
            !event.getModifierState("AltGraph")
          )
            return;
          if (edit.enabled) {
            if (event.key === "Delete" || event.key === "Backspace") {
              event.preventDefault();
              edit.clear();
              return;
            }
            if (event.key === "F2" || event.key === "Enter") {
              event.preventDefault();
              initialKeyGuardRef.current = null;
              edit.begin("cell");
              return;
            }
            if (event.key === "Process" || event.keyCode === 229) {
              initialKeyGuardRef.current = null;
              edit.begin("cell", "");
              return;
            }
            if ([...event.key].length === 1) {
              event.preventDefault();
              edit.begin("cell", event.key);
              initialKeyGuardRef.current =
                edit.draft?.field === "cell" && selected ? event.key : null;
              return;
            }
          }
          const delta = (
            {
              ArrowLeft: [0, -1],
              ArrowRight: [0, 1],
              ArrowUp: [-1, 0],
              ArrowDown: [1, 0],
            } as Record<string, number[]>
          )[event.key];
          if (!delta) return;
          event.preventDefault();
          session.move(delta[0], delta[1], event.shiftKey);
        }}
        onDoubleClick={(event) => {
          const node = event.currentTarget.ownerDocument.elementFromPoint(
            event.clientX,
            event.clientY,
          );
          if (
            node?.closest('[role="gridcell"]') &&
            event.currentTarget.contains(node)
          ) {
            initialKeyGuardRef.current = null;
            edit.begin("cell");
          }
        }}
      >
        <div
          ref={spacer}
          style={{
            width: span(view.columns.length) + gutterLeft,
            height: span(view.rows.length) + gutterTop,
          }}
        >
          <div className="workbook-plane">
            <div role="row" aria-rowindex={1}>
              <div
                ref={corner}
                className="workbook-corner"
                role="columnheader"
                aria-colindex={1}
                aria-hidden={!showHeaders}
              />
              {showHeaders &&
                viewport.columns.map((c) => {
                  const colLeft = gutterLeft + x(c.index, c.offset);
                  const isFrozenCol = c.index < sheet.frozenColumns;
                  const clipLeft = gutterLeft + frozenLeft;
                  const hiddenLeft =
                    !isFrozenCol && colLeft < clipLeft ? clipLeft - colLeft : 0;
                  const hiddenRight =
                    metrics.planeWidth > 0 &&
                    colLeft + c.size > metrics.planeWidth
                      ? colLeft + c.size - metrics.planeWidth
                      : 0;
                  const centerClipped =
                    (hiddenLeft > 0 || hiddenRight > 0) &&
                    c.size - hiddenLeft - hiddenRight >= 20;
                  return (
                    <div
                      role="columnheader"
                      aria-colindex={c.index + 2}
                      key={c.index}
                      data-line="COLUMNS"
                      data-index={c.index}
                      onPointerDown={(e) => {
                        if (e.button === 0 && !edit.pending) {
                          e.preventDefault();
                          grid.current?.focus({ preventScroll: true });
                          structure.header(
                            "COLUMNS",
                            c.index,
                            false,
                            e.shiftKey,
                          );
                        }
                      }}
                      data-active={
                        structure.band?.axis !== "ROWS" &&
                        c.index >= selection.column &&
                        c.index < selection.column + selection.columns
                      }
                      data-freeze-col-edge={
                        sheet.frozenColumns > 0 &&
                        c.index === sheet.frozenColumns - 1
                          ? "true"
                          : undefined
                      }
                      style={{
                        left: colLeft,
                        zIndex: isFrozenCol ? 7 : 6,
                        width: c.size,
                        ...(centerClipped && hiddenLeft > 0
                          ? { paddingLeft: hiddenLeft + 4 }
                          : undefined),
                        ...(centerClipped && hiddenRight > 0
                          ? { paddingRight: hiddenRight + 4 }
                          : undefined),
                      }}
                    >
                      {columnName(c.index)}
                      {grip("COLUMNS", c)}
                    </div>
                  );
                })}
            </div>
            {Array.from(
              new Set([...rows.keys(), ...viewport.rows.map((r) => r.index)]),
            )
              .sort((a, b) => a - b)
              .map((index) => {
                const r = viewport.rows.find((item) => item.index === index);
                return (
                  <div key={index} role="row" aria-rowindex={index + 2}>
                    {showHeaders && r && (
                      <div
                        role="rowheader"
                        aria-colindex={1}
                        data-line="ROWS"
                        data-index={r.index}
                        onPointerDown={(e) => {
                          if (e.button === 0 && !edit.pending) {
                            e.preventDefault();
                            grid.current?.focus({ preventScroll: true });
                            structure.header(
                              "ROWS",
                              r.index,
                              false,
                              e.shiftKey,
                            );
                          }
                        }}
                        data-active={
                          structure.band?.axis !== "COLUMNS" &&
                          r.index >= selection.row &&
                          r.index < selection.row + selection.rows
                        }
                        data-freeze-row-edge={
                          sheet.frozenRows > 0 &&
                          r.index === sheet.frozenRows - 1
                            ? "true"
                            : undefined
                        }
                        style={{
                          top: gutterTop + y(r.index, r.offset),
                          zIndex: r.index < sheet.frozenRows ? 7 : 6,
                          height: r.size,
                          fontSize:
                            "min(var(--mantine-font-size-xs), " +
                            r.size * 0.72 +
                            "px)",
                          lineHeight: 1,
                        }}
                      >
                        {r.index + 1}
                        {grip("ROWS", r)}
                      </div>
                    )}
                    {rows.get(index)?.map((c) => {
                      const cf = c.cell?.conditional;
                      const isFilterHeader = Boolean(
                        autoFilter &&
                        c.row === autoFilter.row &&
                        c.column >= autoFilter.column &&
                        c.column < autoFilter.column + autoFilter.columns,
                      );
                      const isColumnFiltered = Boolean(
                        isFilterHeader &&
                        autoFilter?.filteredColumns.includes(c.column),
                      );
                      const inPainterSource = Boolean(
                        painterSource &&
                        c.row >= painterSource.row &&
                        c.row < painterSource.row + painterSource.rows &&
                        c.column >= painterSource.column &&
                        c.column < painterSource.column + painterSource.columns,
                      );
                      const hasDataBar = cf?.dataBarFraction != null;
                      return (
                        <div
                          key={c.column}
                          id={prefix + addressName(c)}
                          role="gridcell"
                          aria-colindex={c.column + 2}
                          aria-colspan={c.merge?.columns}
                          aria-rowspan={c.merge?.rows}
                          aria-selected={
                            c.row >= selection.row &&
                            c.row < selection.row + selection.rows &&
                            c.column >= selection.column &&
                            c.column < selection.column + selection.columns
                          }
                          data-origin={selected === c}
                          aria-label={
                            addressName(c) + " " + (c.cell?.display ?? "")
                          }
                          data-overflow={!!c.textWidth && !isFilterHeader}
                          data-fill-tone={fillTone(
                            cf?.background ?? c.style?.background ?? undefined,
                          )}
                          data-preserved={c.cell?.preservedOnly}
                          data-filter-header={
                            isFilterHeader ? "true" : undefined
                          }
                          data-painter-source={
                            inPainterSource ? "true" : undefined
                          }
                          data-freeze-row-edge={
                            sheet.frozenRows > 0 &&
                            c.row + (c.merge?.rows ?? 1) === sheet.frozenRows
                              ? "true"
                              : undefined
                          }
                          data-freeze-col-edge={
                            sheet.frozenColumns > 0 &&
                            c.column + (c.merge?.columns ?? 1) ===
                              sheet.frozenColumns
                              ? "true"
                              : undefined
                          }
                          title={
                            c.cell?.preservedOnly
                              ? t["com.myoxus.workbook.preserved"]()
                              : undefined
                          }
                          data-row={c.row}
                          data-column={c.column}
                          style={{
                            ...place({
                              ...c,
                              overflowLeft:
                                !isFilterHeader &&
                                c.textOverflow === "left" &&
                                c.textWidth
                                  ? Math.max(0, c.textWidth - c.width)
                                  : 0,
                              elevateOverflow: Boolean(
                                !isFilterHeader &&
                                c.textWidth &&
                                c.textOverflow === "right",
                              ),
                            }),
                            ...paintCellStyle(
                              c,
                              cellAt,
                              showGridlines,
                              visibleAxes,
                            ),
                            ...rangeStyle(c),
                          }}
                        >
                          {hasDataBar && (
                            <span
                              className="workbook-data-bar"
                              aria-hidden="true"
                              style={{
                                width: `${Math.max(0, Math.min(1, cf!.dataBarFraction!)) * 100}%`,
                                backgroundColor:
                                  cf!.dataBarColor ??
                                  "var(--mantine-primary-color-filled)",
                              }}
                            />
                          )}
                          {!cf?.hideValue &&
                            (c.cell?.thumbnailWebp ? (
                              <img
                                src={
                                  "data:image/webp;base64," +
                                  c.cell.thumbnailWebp
                                }
                                alt={c.cell.display}
                                draggable={false}
                                style={{
                                  width: "100%",
                                  height: "100%",
                                  objectFit: "contain",
                                }}
                              />
                            ) : c.textWidth && !isFilterHeader ? (
                              <span
                                className={
                                  c.textOverflow === "left"
                                    ? "workbook-overflow workbook-overflow-left"
                                    : "workbook-overflow"
                                }
                                style={
                                  c.textOverflow === "left"
                                    ? {
                                        width: `calc(100% + ${c.textWidth - c.width}px)`,
                                        marginInlineStart: -(
                                          c.textWidth - c.width
                                        ),
                                      }
                                    : { width: c.textWidth }
                                }
                              >
                                {c.cell?.display}
                              </span>
                            ) : hasDataBar ? (
                              <span className="workbook-cell-value">
                                {c.cell?.display}
                              </span>
                            ) : (
                              c.cell?.display
                            ))}
                          {isFilterHeader && edit.enabled && (
                            <ColumnFilterButton
                              session={session}
                              column={c.column}
                              active={isColumnFiltered}
                            />
                          )}
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            {sizing && (
              <div
                aria-hidden="true"
                data-size-guide={sizing.axis}
                style={
                  sizing.axis === "ROWS"
                    ? {
                        top:
                          gutterTop +
                          y(sizing.at, view.rows.offset(sizing.at)) +
                          sizing.pixels,
                        width: metrics.planeWidth || grid.current?.clientWidth,
                      }
                    : {
                        left:
                          gutterLeft +
                          x(sizing.at, view.columns.offset(sizing.at)) +
                          sizing.pixels,
                        height:
                          metrics.planeHeight || grid.current?.clientHeight,
                      }
                }
              />
            )}
            {handle &&
              (() => {
                const frozenX = isCellFrozenX(
                  handle.column,
                  sheet.frozenColumns,
                );
                const frozenY = isCellFrozenY(handle.row, sheet.frozenRows);
                const handleX = x(handle.column, handle.left) + handle.width;
                const handleY = y(handle.row, handle.top) + handle.height;
                // [data-workbook-fill] is a 12x12 box centered via translate(-50%, -50%).
                const handleClip = freezeClipPath(
                  12,
                  12,
                  handleX - 6,
                  handleY - 6,
                  freezeBoundaryX(handle.column, frozenX),
                  freezeBoundaryY(handle.row, frozenY),
                );
                if (handleClip === "inset(100%)") return null;
                return (
                  <div
                    data-workbook-fill=""
                    aria-hidden="true"
                    title={t["com.myoxus.workbook.fill"]()}
                    style={{
                      left: gutterLeft + handleX,
                      top: gutterTop + handleY,
                      zIndex:
                        frozenX && frozenY ? 5 : frozenX || frozenY ? 4 : 2,
                      ...(handleClip ? { clipPath: handleClip } : {}),
                    }}
                  />
                );
              })()}
            {viewport.objects.map((object, i) => {
              const left = view.columns.offset(object.column) + object.dx;
              const top = view.rows.offset(object.row) + object.dy;
              if (
                (object.row >= sheet.frozenRows &&
                  top < view.top + frozenTop) ||
                (object.column >= sheet.frozenColumns &&
                  left < view.left + frozenLeft) ||
                left >= view.columns.length ||
                top >= view.rows.length
              )
                return null;
              return (
                <div
                  key={i}
                  className="workbook-object"
                  style={{ ...place({ ...object, left, top }) }}
                >
                  <Badge title={t["com.myoxus.workbook.limited"]()}>
                    {labels[object.kind]} ·{" "}
                    {t["com.myoxus.workbook.preserved"]()}
                  </Badge>
                </div>
              );
            })}
            {inlineEditorActive &&
              selected &&
              edit.draft &&
              (() => {
                const frozenX = isCellFrozenX(
                  selected.column,
                  sheet.frozenColumns,
                  selected.merge,
                );
                const frozenY = isCellFrozenY(
                  selected.row,
                  sheet.frozenRows,
                  selected.merge,
                );
                return (
                  <div
                    className="workbook-cell-entry"
                    onMouseDown={(event) => {
                      if ((event.target as Element).closest("textarea")) return;
                      event.preventDefault();
                      event.stopPropagation();
                      initialKeyGuardRef.current = null;
                      event.currentTarget
                        .querySelector<HTMLTextAreaElement>("textarea")
                        ?.focus({ preventScroll: true });
                    }}
                    style={{
                      ...place(selected),
                      ...cellEntryStyle(
                        selected,
                        cellAt,
                        showGridlines,
                        visibleAxes,
                      ),
                      minHeight: selected.height,
                      zIndex:
                        frozenX && frozenY ? 5 : frozenX || frozenY ? 4 : 3,
                      width:
                        "clamp(" +
                        selected.width +
                        "px, calc(" +
                        Math.min(40, edit.draft.text.length + 1) +
                        "ch + 0.5em), " +
                        Math.max(
                          0,
                          (metrics.planeWidth ||
                            grid.current?.clientWidth ||
                            0) -
                            gutterLeft -
                            x(selected.column, selected.left, selected.merge),
                        ) +
                        "px)",
                    }}
                  >
                    <EntryField
                      session={session}
                      field="cell"
                      initialKeyGuardRef={initialKeyGuardRef}
                    />
                  </div>
                );
              })()}
          </div>
        </div>
      </div>
    </ContextMenu>
  );
}
