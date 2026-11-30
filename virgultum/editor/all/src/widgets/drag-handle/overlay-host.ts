// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { effect } from "@preact/signals-core";
import * as Surf from "@virgultum/canvas-runtime/surface";
import type { RootBlockModel } from "@virgultum/core/models";
import { Point } from "@virgultum/core/primitives/gfx";
import * as Rt from "@virgultum/core/runtime";
import { GfxControllerIdentifier } from "@virgultum/core/runtime/gfx";
import * as Svc from "@virgultum/core/services";
import * as U from "@virgultum/core/utils";

import * as Commit from "./drop-commit.js";
import * as Hit from "./hit-test.js";
import * as Fsm from "./state-machine.js";

const TAG = Commit.MYOXUS_DRAG_HANDLE_WIDGET;
type Blk = Rt.BlockComponent;

const SHADOW_HTML = `<style>.myoxus-drag-handle-widget{display:flex;position:absolute;inset:0 auto auto 0;contain:size layout}.myoxus-drag-handle-container{position:absolute;inset:0 auto auto 0;display:flex;justify-content:center;width:${Hit.HANDLE_W}px;min-height:12px;pointer-events:auto;user-select:none;box-sizing:border-box}.myoxus-drag-handle-container:not(.gfx):hover{cursor:grab;padding:calc(8px * var(--z,1)) 0!important;transition:padding .25s ease}.myoxus-drag-handle-container.gfx:hover{cursor:grab}.myoxus-drag-handle-grabber{width:calc(4px * var(--s,1));height:100%;border-radius:calc(4px * var(--s,1));background:var(--myoxus-placeholder-color);transition:width .25s ease}.myoxus-drag-handle-container:not(.gfx):hover .myoxus-drag-handle-grabber:not(.dots){width:calc(2px * var(--s,1))}.myoxus-drag-handle-grabber.dots{width:14px;height:26px;box-sizing:border-box;padding:5px 2px;border-radius:4px;gap:2px;display:flex;flex-wrap:wrap;background:transparent;transform:translateX(-100%);transition:unset}.myoxus-drag-handle-grabber.dots:hover{background:var(--myoxus-hover-color)}.myoxus-drag-handle-grabber.dots>.dot{width:4px;height:4px;border-radius:50%;flex:0 0 4px;background:var(--myoxus-icon-secondary)}.myoxus-drag-hover-rect{position:absolute;inset:0 auto auto 0;border-radius:6px;background:var(--myoxus-hover-color);pointer-events:none;z-index:2}@media print{.myoxus-drag-handle-widget{display:none}}</style><div class="myoxus-drag-handle-widget"><div class="myoxus-drag-handle-container"><div class="myoxus-drag-handle-grabber"></div></div><div class="myoxus-drag-hover-rect" style="display:none"></div></div>`;

/** Checks whether an event originated inside this widget's open shadow DOM. */
export function isEventInsideDragHandle(
  rawEvent: Event,
  widget: HTMLElement,
  container: HTMLElement,
): boolean {
  const path =
    typeof rawEvent.composedPath === "function" ? rawEvent.composedPath() : [];
  for (const node of path) {
    if (node === container || node === widget) return true;
    if (
      node instanceof Element &&
      node.classList.contains("myoxus-drag-handle-container")
    ) {
      return true;
    }
  }
  const fallback = U.captureEventTarget(rawEvent.target);
  return Boolean(
    fallback === widget ||
    fallback?.closest(".myoxus-drag-handle-container") ||
    fallback?.closest(TAG) === widget,
  );
}

/** Open-Shadow-DOM drag-handle overlay driven by the explicit FSM in `state-machine.ts`. */
export class MyoxusDragHandleWidget extends Rt.NativeEditorWidget<RootBlockModel> {
  readonly dragHandleContainer: HTMLDivElement;
  readonly dragHandleGrabber: HTMLDivElement;
  dragState: Fsm.DragHandleState = Fsm.IDLE_STATE;
  isDragHandleHovered = false;
  private readonly _hoverEl: HTMLDivElement;
  private _noteScale = 1;
  private _marked: Blk | null = null;
  private _moveRaf: number | null = null;
  private _pendingMoveState: Rt.PointerEventState | null = null;

  constructor() {
    super();
    const sr = this.attachShadow({ mode: "open" });
    sr.innerHTML = SHADOW_HTML;
    const [box, hover] = sr.children[1].children as unknown as HTMLDivElement[];
    this.dragHandleContainer = box;
    this.dragHandleGrabber = box.firstElementChild as HTMLDivElement;
    this._hoverEl = hover;
  }

  get dragging() {
    return Fsm.isDragging(this.dragState);
  }
  get activeDragHandle(): Commit.DragHandleMode {
    return Fsm.stateMode(this.dragState);
  }
  private _scale() {
    if (!Hit.isEdgeless(this.std)) return 1;
    return this.std.getOptional(GfxControllerIdentifier)?.viewport.zoom ?? 1;
  }
  private _id() {
    return this.dragState.kind === "idle" ? null : this.dragState.id;
  }
  private _setHoverRect(r: Hit.HoverBounds | null) {
    const css =
      !r || this.activeDragHandle !== "block"
        ? "display:none"
        : `left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px`;
    this._hoverEl.style.cssText = css;
  }

  dispatchDrag(ev: Fsm.DragHandleEvent) {
    const next = (this.dragState = Fsm.transitionDragState(this.dragState, ev));
    const mode = Fsm.stateMode(next);
    const g = this.dragHandleGrabber;
    this.dragHandleContainer.classList.toggle("gfx", mode === "gfx");
    if (g.classList.contains("dots") !== (mode === "gfx")) {
      g.classList.toggle("dots", mode === "gfx");
      g.innerHTML = mode === "gfx" ? '<div class="dot"></div>'.repeat(6) : "";
    }
    if (mode !== "block") this._setHoverRect(null);
  }

  override connectedCallback() {
    super.connectedCallback();
    this.hide(true);
    const on = this.handleEvent.bind(this);
    on("pointerMove", (c) => this._scheduleMove(c.get("pointerState")));
    on("beforeInput", () => this.hide());
    on("click", (c) => this._onClick(c.get("pointerState")));
    const swallow: Rt.UIEventHandler = (c) => {
      if (!this.dragging) return;
      const e = c.get("defaultState").event;
      e.preventDefault();
      e.stopPropagation();
    };
    on("keyDown", swallow, { global: true });
    on("keyUp", swallow, { global: true });
    const d = this.disposables;
    const box = this.dragHandleContainer;
    d.addFromEvent(box, "pointerenter", () => {
      this.isDragHandleHovered = true;
    });
    d.addFromEvent(box, "pointerdown", () => this._setHoverRect(this._area()));
    d.addFromEvent(box, "pointerup", () => this._setHoverRect(null));
    d.addFromEvent(box, "pointerleave", () => {
      this.isDragHandleHovered = false;
      this._setHoverRect(null);
    });
    d.add(Fsm.attachDragDnd(this));
    d.add(
      this.std.store.slots.blockUpdated.subscribe((p) => {
        if (p.id !== this._id()) return;
        if (p.type === "delete") this.hide();
        else if (p.type === "update" && this.activeDragHandle === "gfx")
          this._positionGfx();
      }),
    );
    d.addFromEvent(this.host, "pointerleave", () => this.hide());
    d.addFromEvent(this.ownerDocument, "pointerout", (event: PointerEvent) => {
      if (!event.relatedTarget) this.hide();
    });
    if (U.isInsidePageEditor(this.host))
      d.add(this.std.get(Svc.PageViewportService).subscribe(() => this.hide()));
    else if (U.isInsideEdgelessEditor(this.host)) this._bindEdgeless();
  }

  override disconnectedCallback() {
    this._cancelPendingMove();
    this.hide(true);
    super.disconnectedCallback();
  }

  private _cancelPendingMove() {
    if (this._moveRaf !== null) {
      cancelAnimationFrame(this._moveRaf);
      this._moveRaf = null;
    }
    this._pendingMoveState = null;
  }

  private _scheduleMove(st: Rt.PointerEventState) {
    this._pendingMoveState = st;
    if (this._moveRaf !== null) return;
    this._moveRaf = requestAnimationFrame(() => {
      this._moveRaf = null;
      const latest = this._pendingMoveState;
      this._pendingMoveState = null;
      if (latest) this._onMove(latest);
    });
  }

  hide = (force = false) => {
    if (this.dragging && !force) return;
    this._cancelPendingMove();
    this.isDragHandleHovered = false;
    this._marked?.classList.remove("with-drag-handle");
    this._marked = null;
    this.dispatchDrag({ type: "reset" });
    this._setHoverRect(null);
    this.dragHandleContainer.style.cssText = "display:none";
  };

  private _select(blocks: Blk[]) {
    if (!blocks.length) return;
    const s = this.std.selection;
    const next = blocks.map((b) =>
      s.create(Rt.BlockSelection, { blockId: b.blockId }),
    );
    if (Hit.isEdgeless(this.std)) {
      const nid = U.findNoteBlockModel(blocks[0].model)?.id;
      if (!nid) return;
      next.push(s.create(Rt.SurfaceSelection, blocks[0].blockId, [nid], true));
    }
    s.set(next);
  }

  dragBlocks = () => this._coveredBlocks(true);

  private _coveredBlocks(commit: boolean): Blk[] {
    const id = this._id();
    const a = id ? this.std.view.getBlock(id) : null;
    if (!a) return [];
    const s = this.std.selection;
    const isTxt = Boolean(s.find(Rt.TextSelection));
    let cov: Blk[] = [];
    if (isTxt) {
      const rng = U.getCurrentNativeRange();
      const opts = {
        match: (e: Blk) => e.model.role === "content",
        mode: "highest" as const,
      };
      if (rng && this.std.range)
        cov = this.std.range.getSelectedBlockComponentsByRange(rng, opts);
    } else {
      for (const r of s.filter(Rt.BlockSelection)) {
        const v = this.std.view.getBlock(r.blockId);
        if (v) cov.push(v);
      }
    }
    const hasA = cov.some((b) => b.blockId === a.blockId);
    const res = hasA ? cov : [a];
    if (commit && (isTxt || !hasA)) this._select(res);
    return res;
  }

  private _area() {
    const id = this._id();
    const a = id ? this.std.view.getBlock(id) : null;
    const par = this.dragHandleContainer.parentElement;
    if (!a || !par || this.activeDragHandle !== "block") return null;
    const sn = this._scale() * this._noteScale;
    return Hit.measureOverlay(a, this._coveredBlocks(false), par, sn);
  }

  private _renderBlockHandle() {
    const id = this._id();
    const blk = id ? this.std.view.getBlock(id) : null;
    const area = blk ? this._area() : null;
    if (!blk || !area) return;
    this._marked?.classList.remove("with-drag-handle");
    this._marked = blk;
    blk.classList.add("with-drag-handle");
    const sc = this._scale();
    const sn = sc * this._noteScale;
    const c = this.dragHandleContainer;
    const pTop = c.parentElement!.getBoundingClientRect().top;
    const bTop =
      blk.getBoundingClientRect().top +
      Number.parseInt(getComputedStyle(blk).paddingTop, 10) * sc;
    const padTop =
      ((Hit.lineHeightFor(blk.model) - Hit.GRABBER_H) / 2 + 2) * sn +
      bTop -
      pTop -
      area.top;
    const padBot = area.height - padTop - Hit.GRABBER_H * sn;
    c.style.cssText = `--s:${sn};--z:${sc};display:flex;padding-top:${padTop}px;padding-bottom:${padBot}px;width:${Hit.HANDLE_W * sn}px;left:${area.left}px;top:${area.top}px;height:${area.height}px`;
  }

  private _onMove(st: Rt.PointerEventState) {
    if (st.raw.buttons || this.activeDragHandle === "gfx") return;
    if (this.store.readonly || this.dragging || !this.isConnected)
      return this.hide();
    if (
      this.isDragHandleHovered ||
      isEventInsideDragHandle(st.raw, this, this.dragHandleContainer)
    ) {
      return;
    }
    if (!this.block) return;
    const pt = new Point(st.raw.x, st.raw.y);
    const hit = Hit.resolveHoverTarget(this.std, this.block, pt, this._scale());
    if (!hit) return void (this.activeDragHandle && this.hide());
    this._noteScale = hit.scale;
    const id = hit.blk.getAttribute(Rt.BLOCK_ID_ATTR);
    if (!id || hit.blk.closest(".myoxus-database-block-table"))
      return this.hide();
    const prev = this._id();
    this.dispatchDrag({ type: "hover-block", id });
    if (this.activeDragHandle !== "block" || prev !== id)
      this._renderBlockHandle();
  }

  private _onClick(st: Rt.PointerEventState) {
    const id = this.activeDragHandle === "block" ? this._id() : null;
    if (
      !id ||
      !isEventInsideDragHandle(st.raw, this, this.dragHandleContainer)
    ) {
      return;
    }
    const s = this.std.selection;
    const txt = s.find(Rt.TextSelection);
    const blks = s.filter(Rt.BlockSelection);
    if (!txt && blks.length === 1 && blks[0]?.blockId === id) {
      s.clear(["block"]);
      this._setHoverRect(null);
      return this._renderBlockHandle();
    }
    const blk = this.std.view.getBlock(id);
    if (blk) {
      this._select([blk]);
      if (blks.length > 1) this._renderBlockHandle();
    }
  }

  private _positionGfx() {
    const id = this._id();
    const crud = this.std.get(Surf.EdgelessCRUDIdentifier);
    const el = id && Hit.isEdgeless(this.std) ? crud.getElementById(id) : null;
    if (!el) return;
    const mr = U.getSelectedRect([el]);
    const vp = this.std.get(GfxControllerIdentifier).viewport;
    const [vx, top] = vp.toViewCoord(mr.left, mr.top);
    this.dragHandleContainer.style.cssText = `display:flex;padding:0;left:${vx - 8 * this._scale() - 5}px;top:${top}px`;
  }

  private _syncGfx = () => {
    if (!this.isConnected) return;
    if (this.store.readonly || !Hit.isEdgeless(this.std)) return this.hide();
    const { selection: s } = this.std.get(GfxControllerIdentifier);
    if (s.editing || s.selectedElements.length !== 1) return this.hide();
    this.dispatchDrag({ type: "hover-gfx", id: s.selectedElements[0].id });
    this._positionGfx();
  };

  private _bindEdgeless() {
    const gfx = this.std.get(GfxControllerIdentifier);
    const slots = this.std.get(Surf.EdgelessLegacySlotIdentifier);
    const d = this.disposables;
    const onVp = () =>
      this.activeDragHandle === "gfx"
        ? this._positionGfx()
        : this.activeDragHandle && this.hide();
    const onTool = effect(() => {
      const o = gfx.tool.currentToolOption$.value;
      if (o) o.toolType?.toolName === "default" ? this._syncGfx() : this.hide();
    });
    const list = [
      gfx.selection.slots.updated.subscribe(this._syncGfx),
      slots.readonlyUpdated.subscribe(this._syncGfx),
      slots.elementResizeEnd.subscribe(this._syncGfx),
      gfx.viewport.viewportUpdated.subscribe(onVp),
      slots.elementResizeStart.subscribe(() => this.hide()),
      onTool,
    ];
    list.forEach((x) => d.add(x));
    if (gfx.surface)
      d.add(
        gfx.surface.elementUpdated.subscribe(
          ({ id }) =>
            this.activeDragHandle === "gfx" &&
            id === this._id() &&
            this._positionGfx(),
        ),
      );
  }
}

export const dragHandleWidget = Rt.WidgetViewExtension("myoxus:page", TAG, TAG);
export function registerDragHandleWidget(): void {
  if (!customElements.get(TAG))
    customElements.define(TAG, MyoxusDragHandleWidget);
}
declare global {
  interface HTMLElementTagNameMap {
    [TAG]: MyoxusDragHandleWidget;
  }
}
