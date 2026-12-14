// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import { Badge, ContextMenu } from "@myoxus/ui-facade";
import {
  addressName,
  columnName,
  type WorkbookSession,
  type SheetAxis,
  type Line,
  type PaintedCell,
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
function paint({ cell, style: s, width, height }: PaintedCell): CSSProperties {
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
  if (!s) return css;
  if (s.font)
    css.fontFamily = JSON.stringify(s.font) + ", var(--mantine-font-family)";
  if (s.fontSize) css.fontSize = s.fontSize + "pt";
  if (s.wrap) css.whiteSpace = "pre-wrap";
  if (s.horizontal === "LEFT") css.textAlign = "left";
  if (s.horizontal === "RIGHT") css.textAlign = "right";
  if (s.horizontal === "CENTER" || s.horizontal === "CENTER_ACROSS")
    css.textAlign = "center";
  css.alignContent =
    s.vertical === "CENTER" ? "center" : s.vertical === "TOP" ? "start" : "end";
  for (const b of s.borders) {
    const color = !b.color
      ? "currentColor"
      : background || !/^#[0-9a-f]{6}$/i.test(b.color)
        ? b.color
        : luminance(b.color) > 0.179
          ? "light-dark(var(--mantine-color-default-border)," + b.color + ")"
          : "light-dark(" + b.color + ",var(--mantine-color-dimmed))";
    const border = b.width + "px " + b.pattern + " " + color;
    if (b.edge === "bottom") css.borderBottom = border;
    if (b.edge === "top") css.borderTop = border;
    if (b.edge === "left") css.borderLeft = border;
    if (b.edge === "right") css.borderRight = border;
  }
  return css;
}

// Keep the scroll spacer below browser layout limits. Painting uses viewport
// coordinates so a one-pixel grid line stays sharp even near row 1,048,576.
const span = (length: number) => Math.min(length, 8_000_000);
const scale = (length: number, space: number) =>
  length > span(length) ? (length - space) / (span(length) - space) : 1;
function align(
  node: HTMLDivElement,
  corner: HTMLDivElement,
  session: WorkbookSession,
) {
  const view = session.view!;
  node.scrollTo(
    view.left /
      scale(view.columns.length, node.clientWidth - corner.offsetWidth),
    view.top / scale(view.rows.length, node.clientHeight - corner.offsetHeight),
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
  const corner = useRef<HTMLDivElement>(null);
  const prefix = useId();
  const menuId = useId();
  const view = session.view!;
  const viewport = session.viewport!;
  const { active, sheet } = view;
  useLayoutEffect(() => {
    const node = grid.current!,
      origin = corner.current!;
    align(node, corner.current!, session);
    const update = () => {
      const width = node.clientWidth - origin.offsetWidth,
        height = node.clientHeight - origin.offsetHeight;
      session.layout(
        Math.round(node.scrollLeft * scale(view.columns.length, width)),
        Math.round(node.scrollTop * scale(view.rows.length, height)),
        width,
        height,
      );
    };
    const observer = new ResizeObserver(update);
    observer.observe(node);
    observer.observe(origin);
    node.addEventListener("scroll", update);
    update();
    return () => {
      observer.disconnect();
      node.removeEventListener("scroll", update);
    };
  }, [session, view, showHeaders]);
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
    align(node, corner.current!, session);
    if (!session.edit.draft) node.focus({ preventScroll: true });
  }, [reveal, view, session]);
  const frozenTop = view.rows.offset(sheet.frozenRows);
  const frozenLeft = view.columns.offset(sheet.frozenColumns);
  const x = (column: number, left: number) =>
    left - (column < sheet.frozenColumns ? 0 : view.left);
  const y = (row: number, top: number) =>
    top - (row < sheet.frozenRows ? 0 : view.top);
  const place = ({
    row,
    column,
    left,
    top,
  }: {
    row: number;
    column: number;
    left: number;
    top: number;
  }) => {
    const frozenX = column < sheet.frozenColumns,
      frozenY = row < sheet.frozenRows;
    return {
      left: x(column, left),
      top: y(row, top),
      ...(frozenX || frozenY
        ? {
            zIndex: frozenX && frozenY ? 5 : 4,
            backgroundColor: "var(--mantine-color-body)",
          }
        : {}),
    };
  };
  const rows = new Map<number, PaintedCell[]>();
  for (const c of viewport.cells) {
    if (!rows.has(c.row)) rows.set(c.row, []);
    rows.get(c.row)!.push(c);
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
  const maxVisibleRow =
    (viewport.rows.at(-1)?.index ?? Math.max(active.row, view.rows.first)) + 1;
  const rowGutter = !showHeaders
    ? undefined
    : maxVisibleRow >= 10_000
      ? "4.5rem"
      : maxVisibleRow >= 1_000
        ? "3.5rem"
        : "2.75rem";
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
          rowGutter
            ? ({ "--row-gutter": rowGutter } as CSSProperties)
            : undefined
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
              edit.begin("cell");
              return;
            }
            if (event.key === "Process" || event.keyCode === 229) {
              edit.begin("cell", "");
              return;
            }
            if ([...event.key].length === 1) {
              event.preventDefault();
              edit.begin("cell", event.key);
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
          )
            edit.begin("cell");
        }}
      >
        <div
          style={{
            width: span(view.columns.length),
            height: span(view.rows.length),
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
                viewport.columns.map((c) => (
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
                        structure.header("COLUMNS", c.index, false, e.shiftKey);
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
                      left: x(c.index, c.offset),
                      zIndex: c.index < sheet.frozenColumns ? 7 : 6,
                      width: c.size,
                    }}
                  >
                    {columnName(c.index)}
                    {grip("COLUMNS", c)}
                  </div>
                ))}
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
                          top: y(r.index, r.offset),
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
                          data-overflow={!!c.textWidth}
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
                            c.row === sheet.frozenRows - 1
                              ? "true"
                              : undefined
                          }
                          data-freeze-col-edge={
                            sheet.frozenColumns > 0 &&
                            c.column === sheet.frozenColumns - 1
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
                            ...place(c),
                            ...paint(c),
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
                            ) : c.textWidth ? (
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
                          y(sizing.at, view.rows.offset(sizing.at)) +
                          sizing.pixels,
                        width: grid.current?.clientWidth,
                      }
                    : {
                        left:
                          x(sizing.at, view.columns.offset(sizing.at)) +
                          sizing.pixels,
                        height: grid.current?.clientHeight,
                      }
                }
              />
            )}
            {handle && (
              <div
                data-workbook-fill=""
                aria-hidden="true"
                title={t["com.myoxus.workbook.fill"]()}
                style={{
                  ...place(handle),
                  left: x(handle.column, handle.left) + handle.width,
                  top: y(handle.row, handle.top) + handle.height,
                  zIndex: 5,
                }}
              />
            )}
            {edit.draft &&
              selected &&
              (!edit.formula.active ||
                (edit.draft.field === "cell" &&
                  edit.draft.origin.sheetId === sheet.id)) && (
                <div
                  className="workbook-cell-entry"
                  style={{
                    ...place(selected),
                    zIndex: 6,
                    width:
                      "clamp(" +
                      selected.width +
                      "px, calc(" +
                      Math.min(40, edit.draft.text.length + 1) +
                      "ch + 0.5em), " +
                      Math.max(
                        0,
                        (grid.current?.clientWidth ?? 0) -
                          (corner.current?.offsetWidth ?? 0) -
                          x(selected.column, selected.left),
                      ) +
                      "px)",
                  }}
                >
                  <EntryField
                    session={session}
                    field="cell"
                    height={selected.height}
                  />
                </div>
              )}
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
          </div>
        </div>
      </div>
    </ContextMenu>
  );
}
