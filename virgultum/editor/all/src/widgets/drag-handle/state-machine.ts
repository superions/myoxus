// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import * as M from "@virgultum/core/models";
import { Point, Rect } from "@virgultum/core/primitives/gfx";
import type * as Rt from "@virgultum/core/runtime";
import * as Gfx from "@virgultum/core/runtime/gfx";
import * as U from "@virgultum/core/utils";
import { DropIndicator } from "@virgultum/core/view/drop-indicator";

import * as Commit from "./drop-commit.js";
import * as Hit from "./hit-test.js";

type Blk = Rt.BlockComponent;
type Std = Rt.BlockStdScope;

/** Explicit 5-state FSM for drag-handle hover, block/Gfx drag, and canvas extraction. */
export type DragHandleState =
  | { readonly kind: "idle" }
  | {
      readonly kind: "hovering";
      readonly mode: "block" | "gfx";
      readonly id: string;
    }
  | { readonly kind: "dragging-block"; readonly id: string }
  | { readonly kind: "dragging-gfx"; readonly id: string }
  | { readonly kind: "extracting-to-canvas"; readonly id: string };

export type DragHandleEvent =
  | { type: "reset" | "start" | "canvas" | "note" | "end" }
  | { type: "hover-block" | "hover-gfx"; id: string };

export const IDLE_STATE: DragHandleState = { kind: "idle" };
export const isDragging = (s: DragHandleState) =>
  s.kind !== "idle" && s.kind !== "hovering";
export function stateMode(s: DragHandleState): Commit.DragHandleMode {
  if (s.kind === "hovering") return s.mode;
  return s.kind === "idle" ? null : s.kind === "dragging-gfx" ? "gfx" : "block";
}

export function transitionDragState(
  s: DragHandleState,
  ev: DragHandleEvent,
): DragHandleState {
  if (ev.type === "reset" || ev.type === "end") return IDLE_STATE;
  if (ev.type === "hover-block" || ev.type === "hover-gfx") {
    const mode = ev.type === "hover-gfx" ? "gfx" : "block";
    return isDragging(s) ? s : { kind: "hovering", mode, id: ev.id };
  }
  if (ev.type === "start") {
    if (s.kind !== "hovering") return s;
    const kind = s.mode === "gfx" ? "dragging-gfx" : "dragging-block";
    return { kind, id: s.id };
  }
  if (ev.type === "canvas")
    return s.kind === "dragging-block"
      ? { kind: "extracting-to-canvas", id: s.id }
      : s;
  return s.kind === "extracting-to-canvas"
    ? { kind: "dragging-block", id: s.id }
    : s;
}

export interface DragHost extends HTMLElement {
  readonly std: Std;
  readonly dragState: DragHandleState;
  dispatchDrag(ev: DragHandleEvent): void;
  dragBlocks(): Blk[];
  hide(force?: boolean): void;
}

function computeIndicatorZIndex(host: HTMLElement): number {
  let maxZ = 2;
  let cursor: HTMLElement | null = host;
  while (cursor) {
    const raw =
      cursor.ownerDocument.defaultView?.getComputedStyle(cursor).zIndex;
    const parsed =
      raw && raw !== "auto" ? Number.parseInt(raw, 10) : Number.NaN;
    if (Number.isFinite(parsed) && parsed >= maxZ) {
      maxZ = parsed + 1;
    }
    if (
      cursor.matches?.('[role="dialog"], [data-peek-view-wrapper]') &&
      maxZ < 10001
    ) {
      maxZ = 10001;
    }
    cursor = cursor.parentElement;
  }
  return maxZ;
}

export function attachDragDnd(h: DragHost): () => void {
  const { std } = h;
  const targets = new Map<string, Array<() => void>>();
  let ind: DropIndicator | null = null;
  let dimmedBlocks: Array<{ el: HTMLElement; prevOpacity: string }> = [];
  const edge = () => Hit.isEdgeless(std);
  const scale = () =>
    edge()
      ? (std.getOptional(Gfx.GfxControllerIdentifier)?.viewport.zoom ?? 1)
      : 1;
  const clearInd = () => (ind?.remove(), (ind = null));
  const restoreDimmed = () => {
    for (const { el, prevOpacity } of dimmedBlocks) {
      el.style.opacity = prevOpacity;
    }
    dimmedBlocks = [];
  };
  const dimDraggedBlocks = () => {
    restoreDimmed();
    if (stateMode(h.dragState) !== "block") return;
    for (const blk of h.dragBlocks()) {
      dimmedBlocks.push({ el: blk, prevOpacity: blk.style.opacity });
      blk.style.opacity = "0.7";
    }
  };
  const finish = () => (
    clearInd(),
    restoreDimmed(),
    h.dispatchDrag({ type: "end" }),
    h.hide(true),
    std.selection.setGroup("gfx", [])
  );
  const bindDrag = (el: HTMLElement) =>
    std.dnd.draggable<Commit.DragBlockEntity>({
      element: el,
      canDrag: () => h.dragState.kind !== "idle",
      onDragStart: () => {
        dimDraggedBlocks();
        h.dispatchDrag({ type: "start" });
      },
      onDrop: finish,
      setDragPreview: ({ source, container, setOffset }) => {
        const e = source.data?.bsEntity;
        if (e?.modelIds.length && e.snapshot)
          setOffset(
            Commit.mountDragPreviewBadge(
              std,
              e.snapshot,
              container,
              e.fromMode ?? "block",
            ),
          );
      },
      setDragData: () => {
        const s = h.dragState;
        const mode = stateMode(s);
        const snap =
          mode === "gfx" && s.kind !== "idle"
            ? Commit.captureGfxSnapshot(std, s.id)
            : Commit.captureBlockSnapshot(std, h.dragBlocks());
        return {
          type: "blocks",
          fromMode: mode === "gfx" ? "gfx" : "block",
          modelIds: snap ? Hit.snapshotIds(snap) : [],
          snapshot: snap,
        };
      },
    });
  const unbind = (id: string) => (
    targets.get(id)?.forEach((f) => f()),
    targets.delete(id)
  );
  const bindTgt = (view: Blk) => {
    const m = view.model;
    if (U.matchModels(m, [Gfx.SurfaceBlockModel])) return;
    const isNote = U.matchModels(m, [M.NoteBlockModel]);
    const inNote = !isNote && Boolean(U.findNoteBlockModel(m));
    if (edge() ? !isNote && m.role !== "root" && !inNote : m.role === "root")
      return;
    unbind(m.id);
    const mask = (v: boolean) => {
      if (isNote && "hideMask" in view)
        (view as Blk & { hideMask: boolean }).hideMask = v;
    };
    const dt = std.dnd.dropTarget<Commit.DragBlockEntity, { modelId: string }>({
      element: view,
      getIsSticky: () => !edge() || inNote,
      canDrop: ({ source: { data: d } }) =>
        d.bsEntity?.type === "blocks" &&
        (d.from?.docId !== std.store.id || !d.bsEntity.modelIds.includes(m.id)),
      onDragEnter: () => mask(true),
      onDragLeave: () => mask(false),
      onDrop: () => mask(false),
      setDropData: () => ({ modelId: m.id }),
    });
    const isCard = U.matchModels(m, [
      M.AttachmentBlockModel,
      M.BookmarkBlockModel,
    ]);
    targets.set(m.id, isCard ? [dt, bindDrag(view)] : [dt]);
  };
  const absorb: Rt.UIEventHandler = (c) => {
    const t = U.captureEventTarget(c.get("pointerState").raw.target);
    return t?.closest(Commit.MYOXUS_DRAG_HANDLE_WIDGET) === h
      ? true
      : undefined;
  };
  const sub = std.view.viewUpdated.subscribe((p) => {
    if (p.type === "block")
      p.method === "add"
        ? bindTgt(p.view)
        : p.method === "delete" && unbind(p.id);
  });
  const mk = (
    el: Element | undefined,
    drop: unknown,
    x: number,
    y: number,
    d: Commit.DragBlockPayload,
  ): Hit.DropCtx | null => {
    const blk = el as Blk | undefined;
    const e = d.bsEntity;
    if (!blk || blk.std !== std) return null;
    return {
      std,
      blk,
      snap: e?.snapshot,
      fromId: d.from?.docId,
      fromMode: e?.fromMode,
      drop: drop as Rt.DropPayload,
      s: scale(),
      pt: new Point(x, y),
    };
  };
  const mon = std.dnd.monitor<Commit.DragBlockEntity>({
    canMonitor: ({ source: { data: d } }) =>
      Boolean(d?.bsEntity?.type === "blocks" && d.bsEntity.snapshot),
    onDropTargetChange: clearInd,
    onDrag: ({ location: { current: c }, source: { data } }) => {
      const t = c.dropTargets[0];
      const ctx = mk(
        t?.element,
        t?.data,
        c.input.clientX,
        c.input.clientY,
        data as Commit.DragBlockPayload,
      );
      if (!ctx) return;
      const toC = edge() && U.matchModels(ctx.blk.model, [M.RootBlockModel]);
      h.dispatchDrag({ type: toC ? "canvas" : "note" });
      if (!ind) {
        ind = Object.assign(new DropIndicator(), {
          zIndex: computeIndicatorZIndex(h),
        });
        h.ownerDocument.body.append(ind);
      }
      const noteEl = ctx.blk.closest("myoxus-note, myoxus-edgeless-note");
      if (!noteEl || Hit.isOutsideNote(std, noteEl, ctx.pt!, ctx.s))
        return void (ind.rect = null);
      const r = Hit.resolveDropPlacement(ctx)?.rect;
      ind.rect = r ? Rect.fromLWTH(r.left, r.width, r.top, r.height) : null;
    },
    onDrop: ({ location: { current: c }, source: { data } }) => {
      clearInd();
      const t = c.dropTargets[0];
      const ctx = mk(
        t?.element,
        t?.data,
        c.input.clientX,
        c.input.clientY,
        data as Commit.DragBlockPayload,
      );
      if (!ctx) return;
      std.store.captureSync();
      edge() ? Commit.commitEdgelessDrop(ctx) : Commit.commitNoteDrop(ctx);
    },
  });
  const scr = U.getScrollContainer(std.host);
  const cleanups = [
    std.event.add("pointerDown", absorb),
    std.event.add("dragStart", absorb),
    () => sub.unsubscribe(),
    bindDrag(h),
    mon,
  ];
  if (scr && !edge())
    cleanups.push(
      std.dnd.autoScroll<Commit.DragBlockEntity>({
        element: scr,
        canScroll: ({ source }) => source.data?.bsEntity?.type === "blocks",
      }),
    );
  std.view.views.forEach(bindTgt);
  return () => {
    finish();
    cleanups.forEach((f) => f());
    targets.forEach((l) => l.forEach((f) => f()));
    targets.clear();
  };
}
