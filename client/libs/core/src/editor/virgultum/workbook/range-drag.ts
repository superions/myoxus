// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type { WorkbookSession } from "@virgultum/content/workbook";
import { useCallback, useLayoutEffect, useRef, type PointerEvent } from "react";

/** Hold capture on the stable grid. The cell or fill handle that started
 * the drag may be virtualized away before the pointer is released. */
export function useRangeDrag(session: WorkbookSession) {
  const current = useRef<
    | {
        id: number;
        node: HTMLElement;
        x: number;
        y: number;
        frame?: number;
        mode: "extend" | "fill" | "reference";
      }
    | undefined
  >(undefined);
  const { edit, view } = session;
  const end = useCallback(
    (commit: boolean) => {
      const drag = current.current;
      if (!drag) return;
      current.current = undefined;
      if (drag.frame !== undefined) cancelAnimationFrame(drag.frame);
      if (drag.node.hasPointerCapture(drag.id))
        drag.node.releasePointerCapture(drag.id);
      if (drag.mode === "fill") edit.fill.end(commit);
      else if (commit && drag.mode === "extend" && edit.formatPainter) {
        edit.applyFormatPainter(session.selection);
      }
    },
    [edit, session],
  );
  useLayoutEffect(() => {
    const cancel = () => end(false);
    window.addEventListener("blur", cancel);
    return () => {
      window.removeEventListener("blur", cancel);
      cancel();
    };
  }, [view, end]);
  function update() {
    const drag = current.current;
    if (!drag || session.view !== view) return;
    const { node, x, y } = drag;
    const rect = node.getBoundingClientRect();
    const origin = node
      .querySelector(".workbook-corner")!
      .getBoundingClientRect();
    const right = rect.left + node.clientWidth,
      bottom = rect.top + node.clientHeight;
    const velocity = (pos: number, min: number, max: number) =>
      pos < min + 14
        ? -Math.min(32, Math.ceil((min + 14 - pos) / 2))
        : pos > max - 14
          ? Math.min(32, Math.ceil((pos + 14 - max) / 2))
          : 0;
    const dx = velocity(x, origin.right, right),
      dy = velocity(y, origin.bottom, bottom);
    if (drag.frame === undefined && (dx || dy)) {
      drag.frame = requestAnimationFrame(() => {
        drag.frame = undefined;
        if (current.current !== drag) return;
        const right =
          dx > 0 && node.scrollLeft + node.clientWidth >= node.scrollWidth - 1;
        const down =
          dy > 0 && node.scrollTop + node.clientHeight >= node.scrollHeight - 1;
        if (right || down) session.extendViewport(right, down);
        node.scrollBy(dx, dy);
        update();
      });
    }
    const hit = node.ownerDocument
      .elementFromPoint(
        Math.max(origin.right + 1, Math.min(x, right - 2)),
        Math.max(origin.bottom + 1, Math.min(y, bottom - 2)),
      )
      ?.closest<HTMLElement>('[role="gridcell"]');
    if (!hit || !node.contains(hit)) return;
    const at = {
      row: Number(hit.dataset.row),
      column: Number(hit.dataset.column),
    };
    if (drag.mode === "fill") edit.fill.point(at);
    else if (drag.mode === "reference") edit.formula.pick(at, true);
    else session.extend(at);
  }
  function begin(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || current.current) return;
    const node = event.currentTarget;
    const target = event.target as Element;
    if (
      target.closest("textarea, input, button") ||
      target.closest("[contenteditable]")?.getAttribute("contenteditable") ===
        "true"
    )
      return;
    const fill = !!target.closest("[data-workbook-fill]");
    const cell = target.closest<HTMLElement>('[role="gridcell"]');
    if (!cell && !fill) return;
    event.preventDefault();
    event.stopPropagation();
    if (fill) {
      node.focus({ preventScroll: true });
      edit.fill.begin();
      if (!edit.fill.active) return;
    } else if (cell) {
      const at = {
        row: Number(cell.dataset.row),
        column: Number(cell.dataset.column),
      };
      if (edit.pending) {
        if (edit.formula.active) edit.formula.pick(at);
        else {
          if (edit.draft) edit.commit(at);
          return;
        }
      } else {
        node.focus({ preventScroll: true });
        if (event.shiftKey) session.extend(at);
        else {
          session.select(at);
          edit.chooseTarget();
        }
      }
    }
    current.current = {
      id: event.pointerId,
      node,
      x: event.clientX,
      y: event.clientY,
      mode: fill ? "fill" : edit.formula.active ? "reference" : "extend",
    };
    node.setPointerCapture(event.pointerId);
  }
  function move(event: PointerEvent<HTMLDivElement>) {
    const drag = current.current;
    if (!drag || drag.id !== event.pointerId) return;
    if (!(event.buttons & 1)) {
      end(false);
      return;
    }
    drag.x = event.clientX;
    drag.y = event.clientY;
    update();
  }
  return {
    cancel() {
      end(false);
    },
    handlers: {
      onPointerDown: begin,
      onPointerMove: move,
      onPointerUp: (e: PointerEvent<HTMLDivElement>) => {
        if (e.pointerId === current.current?.id) end(true);
      },
      onPointerCancel: () => end(false),
      onLostPointerCapture: () => end(false),
    },
  };
}
