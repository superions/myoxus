// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import * as Content from "@virgultum/content/blocks";
import * as C from "@virgultum/core/consts";
import * as M from "@virgultum/core/models";
import * as G from "@virgultum/core/primitives/gfx";
import type * as Rt from "@virgultum/core/runtime";
import * as Gfx from "@virgultum/core/runtime/gfx";
import * as Svc from "@virgultum/core/services";
import * as St from "@virgultum/core/store";
import * as U from "@virgultum/core/utils";
import * as E from "@virgultum/embeds/blocks";

export type HoverBounds = Pick<DOMRect, "left" | "top" | "width" | "height">;
export const HANDLE_W = 16;
export const GRABBER_H = 12;

type Blk = Rt.BlockComponent;
type Std = Rt.BlockStdScope;
type Snap = St.BlockSnapshot;
type SS = St.SliceSnapshot;
export type RawEl = Record<string, unknown> & {
  id?: string;
  type: string;
  xywh?: G.SerializedXYWH;
  children?: { json: Record<string, unknown> };
  source?: { position: G.IVec; id?: string };
  target?: { position: G.IVec; id?: string };
};
export interface DropCtx {
  std: Std;
  blk: Blk;
  snap?: SS;
  fromId?: string;
  fromMode?: "block" | "gfx";
  drop: Rt.DropPayload;
  s: number;
  pt?: G.Point;
}

const LH =
  " text:23 h1:40 h2:36 h3:32 h4:32 h5:28 h6:26 quote:46 list:24 database:28 image:28 divider:36 ";
const CARD_RE = /^myoxus:(attachment|bookmark|embed-)/;
const NOTE_SEL =
  ".myoxus-note-block-container > .myoxus-block-children-container > [data-block-id]";

export const isEdgeless = (std: Std) =>
  std.get(Svc.DocModeProvider).getEditorMode() === "edgeless";

export function lineHeightFor(m: St.BlockModel): number {
  const s = m.flavour.slice(m.flavour.indexOf(":") + 1);
  const k =
    s === "paragraph" ? (m as M.ParagraphBlockModel).props.type || s : s;
  return Number(LH.match(new RegExp(` ${k}:(\\d+) `))?.[1]) || 24;
}

/** Walks non-surface blocks and raw surface elements inside a snapshot. */
export function walkSnap(
  snap: SS,
  onBlk?: (b: Snap) => void,
  onEl?: (id: string, el: RawEl) => void,
): void {
  const go = (b: Snap) => {
    if (b.flavour !== "myoxus:surface") return onBlk?.(b);
    const els = (b.props.elements ?? {}) as Record<string, RawEl>;
    if (onEl) for (const [id, el] of Object.entries(els)) onEl(id, el);
    b.children?.forEach(go);
  };
  snap.content.forEach(go);
}

export function isOutsideNote(std: Std, el: Element, pt: G.Point, s: number) {
  const r = el.getBoundingClientRect();
  const edge = isEdgeless(std);
  const p = (edge ? 44 : 24) * s;
  if (pt.y < r.top || pt.y > r.bottom || pt.x > r.right + p) return true;
  return edge && pt.x < r.left - p;
}

export function resolveHoverTarget(
  std: Std,
  root: Blk,
  pt: G.Point,
  zoom: number,
) {
  const edge = isEdgeless(std);
  let note: E.NoteBlockComponent | E.EdgelessNoteBlockComponent | null = null;
  if (!edge)
    note = U.findClosestBlockComponent(
      root,
      pt,
      "myoxus-note",
    ) as E.NoteBlockComponent | null;
  else
    for (const el of document.elementsFromPoint(pt.x, pt.y)) {
      if (el instanceof E.EdgelessNoteBlockComponent) {
        note = el;
        break;
      }
      if (el instanceof E.EdgelessNoteBackground) {
        note = el.closest(E.MYOXUS_EDGELESS_NOTE);
        break;
      }
    }
  const scale = edge ? (note?.model.props.edgeless.scale ?? 1) : 1;
  const sel = edge ? std.get(Gfx.GfxControllerIdentifier).selection : null;
  const ok =
    note?.store.id === std.store.id &&
    (!edge || (sel?.editing && sel.selectedIds[0] === note.model.id));
  if (
    !note ||
    !ok ||
    note.closest(".myoxus-surface-ref") ||
    isOutsideNote(std, note, pt, zoom * scale)
  )
    return null;
  const dir = U.getClosestBlockComponentByPoint(pt, {
    container: note,
    rect: G.Rect.fromDOM(note),
  }) as Blk | null;
  let c: St.BlockModel | null = dir?.model ?? null;
  while (c && c.id !== note.model.id) c = note.store.getParent(c.id);
  const hit = (
    c ? dir : U.findClosestBlockComponent(note, pt.clone(), NOTE_SEL)
  ) as Blk | null;
  if (!hit || hit.closest(".surface-ref-note-portal")) return null;
  const blk = U.matchModels(hit.model, [M.ParagraphBlockModel])
    ? (hit.closest<Content.CalloutBlockComponent>("myoxus-callout") ?? hit)
    : hit;
  return { blk, scale };
}

export function measureOverlay(a: Blk, list: Blk[], par: Element, s: number) {
  let { left: l, top: t, right: ri, bottom: bo } = a.getBoundingClientRect();
  let tog = false;
  for (const b of list) {
    const r = b.getBoundingClientRect();
    l = Math.min(l, r.left);
    t = Math.min(t, r.top);
    ri = Math.max(ri, r.right);
    bo = Math.max(bo, r.bottom);
    if (U.matchModels(b.model, [M.ListBlockModel]) && b.model.children.length)
      tog = true;
    else if (
      b instanceof Content.ParagraphBlockComponent &&
      b.collapsedSiblings.length
    )
      tog ||= b.model.props.type.startsWith("h");
  }
  const pr = par.getBoundingClientRect();
  const ins = (HANDLE_W + (tog ? 18 : 2)) * s;
  const p = 4 * s;
  const x = l - pr.left - ins;
  const y = t - pr.top - p;
  return new G.Rect(x, y, ri - pr.left + p, bo - pr.top + p);
}

export function snapshotIds(snap: SS): string[] {
  const out: string[] = [];
  const go = (b: Snap) => (out.push(b.id), b.children?.forEach(go));
  snap.content.forEach(go);
  return out;
}

export function translateSnapshot(
  std: Std,
  snap: SS,
  pt: G.Point,
  reset = false,
) {
  let org: G.Bound | null = null;
  const add = (v?: unknown) => {
    if (typeof v !== "string") return;
    const b = G.Bound.deserialize(v as G.SerializedXYWH);
    org = org ? org.unite(b) : b;
  };
  walkSnap(
    snap,
    (b) => add(b.props.xywh),
    (_, e) => add(e.xywh),
  );
  const b0 = org as G.Bound | null;
  const dx = pt.x - (b0?.x ?? 0);
  const dy = pt.y - (b0?.y ?? 0);
  const put = (b: G.Bound) => {
    if (reset) {
      b.x = pt.x;
      b.y = pt.y;
    } else b.moveDelta(dx, dy);
    return b.serialize();
  };
  const onBlk = (b: Snap) => {
    const sc = std.store.schema.get(b.flavour);
    if (!(sc?.model.toModel?.() instanceof Gfx.GfxBlockElementModel)) return;
    const def = sc.model.props?.(St.internalPrimitives).xywh ?? "[0,0,100,100]";
    const raw = (b.props.xywh ??= def) as G.SerializedXYWH;
    const bd = G.Bound.deserialize(raw) ?? new G.Bound(0, 0, 0, 0);
    if (b.flavour === "myoxus:embed-iframe") {
      const u = typeof b.props.url === "string" ? b.props.url : "";
      const o = u
        ? std.getOptional(Svc.EmbedIframeService)?.getConfig(u)?.options
        : null;
      bd.w = o?.widthInSurface ?? E.EMBED_IFRAME_DEFAULT_WIDTH_IN_SURFACE;
      bd.h = o?.heightInSurface ?? E.EMBED_IFRAME_DEFAULT_HEIGHT_IN_SURFACE;
    } else if (CARD_RE.test(b.flavour)) {
      const st = (b.props.style ?? "vertical") as M.EmbedCardStyle;
      b.props.style = st;
      bd.w = C.EMBED_CARD_WIDTH[st];
      bd.h = C.EMBED_CARD_HEIGHT[st];
    } else if (b.flavour === "myoxus:image") {
      bd.w ||= Number(b.props.width) || 100;
      bd.h ||= Number(b.props.height) || 100;
    }
    b.props.xywh = put(bd);
  };
  const onEl = (_: string, el: RawEl) => {
    if (el.type === "connector") {
      const cb = el.xywh
        ? G.Bound.deserialize(el.xywh)
        : new G.Bound(0, 0, 0, 0);
      delete el.xywh;
      for (const k of ["source", "target"] as const) {
        const ep = el[k];
        if (!ep || ep.id) continue;
        const [x, y] = ep.position;
        const pos: G.IVec = reset
          ? [x - cb.x + pt.x, y - cb.y + pt.y]
          : [x + dx, y + dy];
        el[k] = { position: pos };
      }
    }
    if (el.xywh) el.xywh = put(G.Bound.deserialize(el.xywh));
  };
  walkSnap(snap, onBlk, onEl);
}

export function resolveDropPlacement(ctx: DropCtx): U.DropTarget | null {
  const { std, blk, snap, fromId, drop, s } = ctx;
  let el = blk;
  let m = blk.model;
  const bad =
    !snap?.content.length ||
    !fromId ||
    U.matchModels(m, [M.DatabaseBlockModel]);
  if (bad) return null;
  const sc = std.store.schema;
  const h = 3 * s;
  let r = U.getRectByBlockComponent(blk);
  let pl: "before" | "after" | "in";
  let padL = 0;
  if (drop.edge === "right" && U.matchModels(m, [M.ListBlockModel])) {
    if (snap.content.every((b) => sc.safeValidate(b.flavour, "myoxus:list"))) {
      pl = "in";
      padL = C.BLOCK_CHILDREN_CONTAINER_PADDING_LEFT;
    } else {
      let c: St.BlockModel | null = m;
      while (c && !U.matchModels(std.store.getParent(c), [M.NoteBlockModel]))
        c = std.store.getParent(c);
      const v = c ? std.view.getBlock(c.id) : null;
      if (!c || !v) return null;
      el = v;
      m = c;
      r = v.getBoundingClientRect();
      pl = "after";
    }
  } else {
    const inN =
      U.matchModels(m, [M.NoteBlockModel]) &&
      sc.safeValidate(snap.content[0].flavour, "myoxus:note");
    pl = inN ? "in" : drop.edge === "top" ? "before" : "after";
  }
  const y =
    pl === "before" || (pl === "in" && !padL) ? r.top - h : r.top + r.height;
  const rect = G.Rect.fromLWTH(r.left + padL, r.width - padL, y, h);
  const modelState = { model: m, rect: r, element: el };
  return { placement: pl, rect, modelState };
}
