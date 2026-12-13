// SPDX-License-Identifier: AGPL-3.0-or-later
import { useI18n } from "@myoxus/i18n";
import { Badge } from "@myoxus/ui-facade";
import {
  addressName,
  columnName,
  type WorkbookSession,
  type PaintedCell,
} from "@virgultum/content/workbook";
import { type CSSProperties, useId, useLayoutEffect, useRef } from "react";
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
function paint({ cell, style: s, width, height }: PaintedCell): CSSProperties {
  const css: CSSProperties = { width, height };
  if (cell?.kind === "NUMBER") css.textAlign = "right";
  if (cell?.kind === "ERROR" || cell?.kind === "BOOLEAN")
    css.textAlign = "center";
  if (cell?.kind === "ERROR") css.color = "var(--mantine-color-error)";
  if (!s) return css;
  if (s.background) {
    css.backgroundColor = s.background;
    css.color =
      s.foreground ??
      (luminance(s.background) > 0.179
        ? "var(--mantine-color-black)"
        : "var(--mantine-color-white)");
  } else if (s.foreground) {
    // Leave the sheet background automatic. Use theme ink on the low-contrast side.
    css.color =
      luminance(s.foreground) > 0.179
        ? "light-dark(var(--mantine-color-text)," + s.foreground + ")"
        : "light-dark(" + s.foreground + ",var(--mantine-color-text))";
  }
  if (s.font) css.fontFamily = JSON.stringify(s.font);
  if (s.fontSize) css.fontSize = s.fontSize + "pt";
  if (s.bold) css.fontWeight = "bold";
  if (s.italic) css.fontStyle = "italic";
  if (s.wrap) css.whiteSpace = "pre-wrap";
  if (s.underline || s.strike)
    css.textDecoration = [
      s.underline && "underline",
      s.strike && "line-through",
    ]
      .filter(Boolean)
      .join(" ");
  if (s.horizontal === "LEFT") css.textAlign = "left";
  if (s.horizontal === "RIGHT") css.textAlign = "right";
  if (s.horizontal === "CENTER" || s.horizontal === "CENTER_ACROSS")
    css.textAlign = "center";
  css.alignContent =
    s.vertical === "CENTER" ? "center" : s.vertical === "TOP" ? "start" : "end";
  for (const b of s.borders) {
    const border =
      b.width + "px " + b.pattern + " " + (b.color ?? "currentColor");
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

export function WorkbookGrid({ session }: { session: WorkbookSession }) {
  const t = useI18n();
  const labels = {
    CHART: t["com.myoxus.workbook.chart"](),
    CONTROL: t["com.myoxus.workbook.control"](),
    IMAGE: t["com.myoxus.workbook.image"](),
    SLICER: t["com.myoxus.workbook.slicer"](),
    SHAPE: t["com.myoxus.workbook.shape"](),
  };
  const { edit, selection } = session;
  const dragging = useRef(false);
  const grid = useRef<HTMLDivElement>(null);
  const corner = useRef<HTMLDivElement>(null);
  const prefix = useId();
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
  }, [session, view]);
  useLayoutEffect(() => {
    if (session.edit.enabled) grid.current?.focus({ preventScroll: true });
  }, [session]);
  const reveal = session.revealVersion;
  const previous = useRef(reveal);
  useLayoutEffect(() => {
    if (previous.current === reveal) return;
    previous.current = reveal;
    const node = grid.current!;
    align(node, corner.current!, session);
    node.focus({ preventScroll: true });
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
  const selected = viewport.cells.find(
    (c) => c.row === active.row && c.column === active.column,
  );
  return (
    <div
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
      data-gridlines={sheet.gridlines}
      onKeyDown={(event) => {
        if (event.currentTarget !== event.target || edit.pending) return;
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
      onMouseMove={(event) => {
        if (!dragging.current || event.buttons !== 1) {
          dragging.current = false;
          return;
        }
        const node = (event.target as Element).closest<HTMLElement>(
          '[role="gridcell"]',
        );
        if (node)
          session.extend({
            row: Number(node.dataset.row),
            column: Number(node.dataset.column),
          });
      }}
      onMouseUp={() => {
        dragging.current = false;
      }}
      onDoubleClick={(event) => {
        if ((event.target as Element).closest('[role="gridcell"]'))
          edit.begin("cell");
      }}
      onMouseDown={(event) => {
        if (event.button !== 0) return;
        const target = (event.target as Element).closest<HTMLElement>(
          '[role="gridcell"]',
        );
        if (!target) return;
        event.preventDefault();
        const at = {
          row: Number(target.dataset.row),
          column: Number(target.dataset.column),
        };
        if (edit.pending) {
          if (edit.draft) edit.commit(at);
          return;
        }
        event.currentTarget.focus({ preventScroll: true });
        dragging.current = true;
        if (event.shiftKey) session.extend(at);
        else session.select(at);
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
            />
            {viewport.columns.map((c) => (
              <div
                role="columnheader"
                aria-colindex={c.index + 2}
                key={c.index}
                data-active={active.column === c.index}
                style={{
                  left: x(c.index, c.offset),
                  zIndex: c.index < sheet.frozenColumns ? 7 : 6,
                  width: c.size,
                }}
              >
                {columnName(c.index)}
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
                  {r && (
                    <div
                      role="rowheader"
                      aria-colindex={1}
                      data-active={active.row === r.index}
                      style={{
                        top: y(r.index, r.offset),
                        zIndex: r.index < sheet.frozenRows ? 7 : 6,
                        height: r.size,
                        fontSize:
                          "min(var(--mantine-font-size-sm), " +
                          r.size * 0.75 +
                          "px)",
                        lineHeight: 1,
                      }}
                    >
                      {r.index + 1}
                    </div>
                  )}
                  {rows.get(index)?.map((c) => (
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
                      data-preserved={c.cell?.preservedOnly}
                      title={
                        c.cell?.preservedOnly
                          ? t["com.myoxus.workbook.preserved"]()
                          : undefined
                      }
                      data-row={c.row}
                      data-column={c.column}
                      style={{ ...place(c), ...paint(c) }}
                    >
                      {c.cell?.thumbnailWebp ? (
                        <img
                          src={"data:image/webp;base64," + c.cell.thumbnailWebp}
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
                          className="workbook-overflow"
                          style={{ width: c.textWidth }}
                        >
                          {c.cell?.display}
                        </span>
                      ) : (
                        c.cell?.display
                      )}
                    </div>
                  ))}
                </div>
              );
            })}
          {edit.draft && selected && (
            <div
              className="workbook-cell-entry"
              style={{
                ...place(selected),
                zIndex: 6,
                width: Math.max(
                  selected.width,
                  Math.min(
                    240,
                    (grid.current?.clientWidth ?? 0) -
                      (corner.current?.offsetWidth ?? 0) -
                      x(selected.column, selected.left),
                  ),
                ),
              }}
            >
              <EntryField session={session} field="cell" />
            </div>
          )}
          {viewport.objects.map((object, i) => {
            const left = view.columns.offset(object.column) + object.dx;
            const top = view.rows.offset(object.row) + object.dy;
            if (
              (object.row >= sheet.frozenRows && top < view.top + frozenTop) ||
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
                  {labels[object.kind]} · {t["com.myoxus.workbook.preserved"]()}
                </Badge>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
