// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import * as Content from "@virgultum/content/blocks";
import { surfaceRefToEmbed } from "@virgultum/core/adapters";
import * as C from "@virgultum/core/consts";
import * as M from "@virgultum/core/models";
import * as G from "@virgultum/core/primitives/gfx";
import * as Rt from "@virgultum/core/runtime";
import * as Gfx from "@virgultum/core/runtime/gfx";
import * as Svc from "@virgultum/core/services";
import * as St from "@virgultum/core/store";
import * as U from "@virgultum/core/utils";

import * as Hit from "./hit-test.js";

type Blk = Rt.BlockComponent;
type Std = Rt.BlockStdScope;
type Snap = St.BlockSnapshot;
type SS = St.SliceSnapshot;

export const MYOXUS_DRAG_HANDLE_WIDGET = "myoxus-drag-handle-widget";
export type DragHandleMode = "block" | "gfx" | null;
/** Serializable DnD payload carried across same-doc and cross-doc drops. */
export interface DragBlockEntity {
  modelIds: string[];
  type: "blocks";
  snapshot?: SS;
  fromMode?: "block" | "gfx";
}
export type DragBlockPayload = Rt.DragPayload<
  DragBlockEntity,
  Rt.DragFromVirgultum
>;
declare module "@virgultum/core/runtime" {
  interface DNDEntity {
    blocks: DragBlockPayload;
  }
}

const CARD_RE = /^myoxus:(attachment|embed-)/;
const SURF_RE = /^myoxus:(attachment|bookmark|image|embed-)/;
const CARDS = [M.BookmarkBlockModel, M.EmbedGithubModel, M.EmbedLinkedDocModel];
const PREVIEW_LABELS: Readonly<Record<string, readonly [string, string]>> = {
  "myoxus:surface": ["surface-ref.content", "Edgeless content"],
  "myoxus:note": ["drag-preview.note", "Note block"],
  "myoxus:frame": ["drag-preview.frame", "Frame block"],
  "myoxus:image": ["drag-preview.image", "Image block"],
  "myoxus:paragraph": ["drag-preview.paragraph", "Text block"],
  "myoxus:list": ["drag-preview.list", "List item"],
  "myoxus:code": ["drag-preview.code", "Code block"],
  "myoxus:callout": ["drag-preview.callout", "Callout"],
  "myoxus:attachment": ["drag-preview.attachment", "Attachment"],
  "myoxus:bookmark": ["drag-preview.bookmark", "Bookmark"],
  "myoxus:divider": ["drag-preview.divider", "Divider"],
  "myoxus:table": ["drag-preview.table", "Table"],
  "myoxus:latex": ["drag-preview.equation", "Equation"],
};
const BADGE_CSS =
  "position:relative;display:inline-flex;align-items:center;gap:8px;max-width:260px;padding:6px 12px;border-radius:8px;background:var(--myoxus-background-overlay-panel-color);color:var(--myoxus-text-primary-color);border:1px solid var(--myoxus-border-color);font-family:var(--myoxus-font-family);font-size:13px;line-height:20px;box-shadow:var(--myoxus-shadow-1);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;";
const STACK_BACKING_CSS =
  "position:absolute;inset:4px -4px -4px 4px;border-radius:8px;background:var(--myoxus-background-secondary-color);border:1px solid var(--myoxus-border-color);z-index:-1;pointer-events:none;";
const COUNT_PILL_CSS =
  "display:inline-flex;align-items:center;justify-content:center;min-width:20px;height:20px;padding:0 6px;border-radius:999px;background:var(--myoxus-primary-color);color:var(--myoxus-white);font-size:11px;font-weight:600;flex-shrink:0;";

function extractSnapshotPreviewText(snap: SS): string {
  const first = snap.content[0];
  if (!first) return "";
  const props = first.props as Record<string, unknown> | undefined;
  const textProp = props?.text as
    { delta?: Array<{ insert?: unknown }> } | string | undefined;
  if (typeof textProp === "string" && textProp.trim()) {
    return textProp.trim().slice(0, 48);
  }
  if (
    textProp &&
    typeof textProp === "object" &&
    Array.isArray(textProp.delta)
  ) {
    const joined = textProp.delta
      .map((op) => (typeof op.insert === "string" ? op.insert : ""))
      .join("")
      .trim();
    if (joined) return joined.slice(0, 48);
  }
  const titleProp = props?.title ?? props?.name ?? props?.caption;
  if (typeof titleProp === "string" && titleProp.trim()) {
    return titleProp.trim().slice(0, 48);
  }
  return "";
}

function isInsideNoteSubtree(store: St.Store, model: St.BlockModel): boolean {
  let cursor = store.getParent(model);
  while (cursor) {
    if (U.matchModels(cursor, [M.NoteBlockModel])) return true;
    cursor = store.getParent(cursor);
  }
  return false;
}

function buildTransformer(std: Std, keep?: Set<string>) {
  const st = std.store;
  const mws: St.TransformerMiddleware[] = [
    ({ slots }) => {
      let same = false;
      const a = slots.beforeImport.subscribe((p) => {
        if (p.type === "slice") same = p.snapshot.pageId === st.id;
        else if (p.type === "block" && !same)
          p.snapshot.id = std.workspace.idGenerator();
      });
      const visitImported = (node: { id: string }) => {
        const m = st.getModelById(node.id);
        if (!m) return;
        if (isInsideNoteSubtree(st, m)) {
          const att = m instanceof M.AttachmentBlockModel;
          if (att || U.matchModels(m, CARDS))
            st.updateBlock(m, {
              style: att ? "horizontalThin" : "horizontal",
            });
        }
        if (
          U.matchModels(m, [M.ListBlockModel]) &&
          m.props.type === "numbered"
        ) {
          const nx = st.getNext(m);
          Content.correctNumberedListsOrderToPrev(st, m);
          if (nx) Content.correctNumberedListsOrderToPrev(st, nx);
        }
        for (const child of m.children) {
          visitImported(child);
        }
      };
      const b = slots.afterImport.subscribe((p) => {
        if (p.type !== "slice") return;
        for (const c of p.slice.content) {
          visitImported(c);
        }
      });
      return () => (a.unsubscribe(), b.unsubscribe());
    },
    surfaceRefToEmbed(std),
  ];
  if (keep) {
    const gfx = std.getOptional(Gfx.GfxControllerIdentifier);
    if (gfx) {
      mws.push(({ slots, transformerConfigs }) => {
        const a = slots.beforeExport.subscribe((p) => {
          if (p.type !== "block" || p.model.flavour !== "myoxus:surface")
            return;
          transformerConfigs.set("selectedElements", keep);
          p.model.children = p.model.children.filter((c) => keep.has(c.id));
        });
        const b = slots.afterExport.subscribe((p) => {
          if (p.type !== "block" || p.model.flavour !== "myoxus:surface")
            return;
          const els = (p.snapshot.props.elements ?? {}) as Record<
            string,
            Hit.RawEl
          >;
          for (const [eid, e] of Object.entries(els)) {
            if (e.type !== "connector") continue;
            const cn = gfx.getElementById(
              eid,
            ) as M.ConnectorElementModel | null;
            if (!cn) {
              delete els[eid];
              continue;
            }
            e.xywh = cn.xywh;
            for (const k of ["source", "target"] as const) {
              const ep = e[k];
              if (!ep?.id || keep.has(ep.id)) continue;
              const t = gfx.getElementById(ep.id) as Gfx.GfxModel | null;
              if (!t) {
                delete els[eid];
                break;
              }
              const pos = t.elementBound.getRelativePoint(
                ep.position ?? [0.5, 0.5],
              );
              e[k] = { position: pos };
            }
          }
        });
        return () => (a.unsubscribe(), b.unsubscribe());
      });
    }
  }
  return st.getTransformer(mws);
}

const exportSlice = (
  std: Std,
  blks: Array<Blk | St.BlockModel>,
  keep?: Set<string>,
) =>
  buildTransformer(std, keep).sliceToSnapshot(
    St.Slice.fromModels(
      std.store,
      blks.map((b) => St.toDraftModel(Rt.isBlockComponent(b) ? b.model : b)),
    ),
  );
const importSlice = (std: Std, snap: SS, pid?: string, idx?: number) =>
  buildTransformer(std)
    .snapshotToSlice(snap, std.store, pid, idx)
    .catch(() => null);

export function captureGfxSnapshot(std: Std, aid: string) {
  const gfx = std.getOptional(Gfx.GfxControllerIdentifier);
  const root = gfx?.getElementById(aid);
  if (!gfx || !root) return undefined;
  let withSurf = false;
  const keep = new Set<string>();
  const top: St.BlockModel[] = [];
  const kids: St.BlockModel[] = [];
  const go = (el: Gfx.GfxModel) => {
    if (keep.has(el.id)) return;
    keep.add(el.id);
    if (el instanceof Gfx.GfxPrimitiveElementModel) {
      if (!withSurf && gfx.surface) {
        withSurf = true;
        top.push(gfx.surface);
      }
    } else
      (U.matchModels(std.store.getParent(el), [Gfx.SurfaceBlockModel])
        ? kids
        : top
      ).push(el);
    if (Gfx.isGfxGroupCompatibleModel(el)) el.childElements.forEach(go);
  };
  go(root as Gfx.GfxModel);
  return exportSlice(std, withSurf ? top : top.concat(kids), keep);
}

export function captureBlockSnapshot(std: Std, selected: Blk[]) {
  const out = new Set<Blk>();
  for (const b of selected) {
    out.add(b);
    const hdr =
      b instanceof Content.ParagraphBlockComponent &&
      b.model.props.type.startsWith("h");
    if (hdr && b.model.props.collapsed)
      for (const s of b.collapsedSiblings) {
        const v = std.host.view.getBlock(s.id);
        if (v) out.add(v);
      }
  }
  const blks = U.getBlockComponentsExcludeSubtrees([...out]) as Blk[];
  return exportSlice(std, blks);
}

export function mountDragPreviewBadge(
  std: Std,
  snap: SS,
  box: HTMLElement,
  fromMode: "block" | "gfx" = "block",
) {
  const f = snap.content[0]?.flavour ?? "";
  const matched = PREVIEW_LABELS[f];
  const fallbackEntry: readonly [string, string] = f.startsWith("myoxus:embed-")
    ? ["drag-preview.embed", "Embed block"]
    : fromMode === "gfx"
      ? ["drag-preview.shape", "Edgeless shape"]
      : ["drag-preview.block", "Block"];
  const [key, fallbackLabel] = matched ?? fallbackEntry;
  const i18n = std.getOptional(Svc.EditorI18nProvider) ?? undefined;
  const label = Svc.resolveEditorMessage(
    Svc.editorMessage(`com.myoxus.editor.${key}`, fallbackLabel),
    i18n,
  );
  const snippet = fromMode === "block" ? extractSnapshotPreviewText(snap) : "";
  const doc = box.ownerDocument;
  const card = doc.createElement("div");
  card.style.cssText = BADGE_CSS;

  if (snap.content.length > 1) {
    const backing = doc.createElement("div");
    backing.style.cssText = STACK_BACKING_CSS;
    card.append(backing);
  }

  const textSpan = doc.createElement("span");
  textSpan.style.cssText =
    "overflow:hidden;text-overflow:ellipsis;white-space:nowrap;";
  textSpan.textContent = snippet || label;
  card.append(textSpan);

  if (snap.content.length > 1) {
    const countPill = doc.createElement("span");
    countPill.style.cssText = COUNT_PILL_CSS;
    countPill.textContent = String(snap.content.length);
    card.append(countPill);
  }

  box.style.position = "absolute";
  box.append(card);
  return { x: 12, y: 12 };
}

function remapKeys(
  o: Record<string, unknown>,
  map: Map<string, string>,
  cl = false,
) {
  for (const k of Object.keys(o)) {
    const n = map.get(k);
    if (n) o[n] = cl ? structuredClone(o[k]) : o[k];
    delete o[k];
  }
}

export async function mergeCrossDocGfx(std: Std, snap: SS, pt0?: G.Point) {
  const gfx = std.get(Gfx.GfxControllerIdentifier);
  const eb = gfx.elementsBound;
  const mc = pt0
    ? gfx.viewport.toModelCoordFromClientCoord([pt0.x, pt0.y])
    : null;
  const pt = mc ? G.Point.from(mc) : new G.Point(eb.x + eb.w, eb.y + eb.h / 2);
  Hit.translateSnapshot(std, snap, pt);
  const surf = gfx.surface!;
  const sc = std.store.schema;
  const map = new Map<string, string>();
  const items = new Map<string, Snap | Hit.RawEl>();
  Hit.walkSnap(
    snap,
    (b) => items.set(b.id, b),
    (id, e) => items.set(id, e),
  );
  const done = new Set<string>();
  const grpProto = Gfx.GfxGroupLikeElementModel.prototype;
  const put = async (id: string) => {
    if (done.has(id)) return;
    done.add(id);
    const it = items.get(id);
    if (!it) return;
    if (it.type === "block" && typeof it.flavour === "string") {
      const blk = it as Snap;
      const m = sc.get(blk.flavour)?.model.toModel?.();
      const ch =
        m && Gfx.isGfxGroupCompatibleModel(m)
          ? (blk.props.childElementIds as Record<string, unknown>)
          : null;
      for (const d of Object.keys(ch ?? {})) await put(d);
      if (ch) remapKeys(ch, map);
      const pid = sc.safeValidate(blk.flavour, "myoxus:surface")
        ? surf.id
        : std.store.root!.id;
      const res = await importSlice(std, { ...snap, content: [blk] }, pid);
      if (res?.content[0]) map.set(id, res.content[0].id);
      return;
    }
    const raw = it as Hit.RawEl;
    const isGrp = Object.isPrototypeOf.call(
      grpProto,
      surf.getConstructor(raw.type).prototype,
    );
    const deps = isGrp
      ? Object.keys(raw.children?.json ?? {})
      : raw.type === "connector"
        ? [raw.source?.id, raw.target?.id]
        : [];
    for (const d of deps) if (d) await put(d);
    for (const v of Object.values(raw))
      if (v instanceof Object && Gfx.hasSurfaceYmapId(v))
        remapKeys(Reflect.get(v, "json") as Record<string, unknown>, map, true);
    if (raw.type === "connector")
      for (const k of ["source", "target"] as const) {
        const ep = raw[k];
        if (!ep?.id) continue;
        const n = map.get(ep.id);
        if (n) ep.id = n;
        else delete ep.id;
      }
    const nid = surf.addElement(raw);
    const cur = surf.getElementById(nid);
    if (cur)
      for (const [k, v] of Object.entries(raw))
        if (k.startsWith("mermaid")) cur.yMap.set(k, v);
    map.set(id, nid);
  };
  for (const id of items.keys()) await put(id);
  return map;
}

async function commitGfxIntoNote(ctx: Hit.DropCtx, pid: string, idx: number) {
  const { std, snap } = ctx;
  const st = std.store;
  const gfx = std.getOptional(Gfx.GfxControllerIdentifier);
  if (!gfx) {
    // Page-mode targets do not provide GfxController; fall back to a linked-doc embed.
    st.addBlock(
      "myoxus:embed-linked-doc",
      { pageId: ctx.fromId ?? st.doc.id },
      pid,
      idx,
    );
    return;
  }
  const ids: string[] = [];
  if (ctx.fromId === st.id)
    Hit.walkSnap(
      snap!,
      (b) => ids.push(b.id),
      (id, e) => ids.push(e.id ?? id),
    );
  else ids.push(...(await mergeCrossDocGfx(std, snap!)).values());
  let best: { a: number; id: string; fl: string } | null = null;
  for (const id of ids) {
    const el = gfx.getElementById(id) as Gfx.GfxModel | null;
    const eb = el?.elementBound;
    if (!el || !eb) continue;
    const fl = Gfx.isPrimitiveModel(el) ? el.type : el.flavour;
    if (!best || eb.w * eb.h > best.a) best = { a: eb.w * eb.h, id, fl };
  }
  const fl = best ? "myoxus:surface-ref" : "myoxus:embed-linked-doc";
  const p = best
    ? {
        reference: best.id,
        pageId: st.id,
        workspaceId: st.workspace.id,
        refFlavour: best.fl,
      }
    : { pageId: st.doc.id };
  st.addBlock(fl, p, pid, idx);
}

export function commitNoteDrop(ctx: Hit.DropCtx) {
  const { std, snap, fromId, fromMode } = ctx;
  const res = Hit.resolveDropPlacement(ctx);
  if (!res || !snap?.content.length) return;
  const st = std.store;
  const tgt = res.modelState.model;
  const pl = res.placement;
  const par = pl === "in" ? tgt : st.getParent(tgt);
  if (!par) return;
  const idx =
    pl === "in" ? 0 : par.children.indexOf(tgt) + (pl === "before" ? 0 : 1);
  const same = fromId === st.id;
  const noop =
    same &&
    (pl === "after"
      ? par.children[idx]?.id === snap.content[0].id
      : pl === "before" &&
        par.children[idx - 1]?.id === snap.content.at(-1)?.id);
  if (noop) return;
  const isNote = U.matchModels(par, [M.NoteBlockModel]);
  if (isNote && snap.content.every((b) => b.flavour === "myoxus:note")) {
    const [first] = snap.content.filter((b) => !same || b.id !== par.id);
    if (!first || st.readonly || st.hasFixedText(first.id)) return;
    const sub = { ...snap, content: first.children };
    void importSlice(std, sub, par.id, idx).then(() => {
      const o = st.getBlock(first.id)?.model;
      if (o) st.deleteBlock(o);
    });
    return;
  }
  if (snap.content.every((b) => st.schema.safeValidate(b.flavour, par.flavour)))
    void importSlice(std, snap, par.id, idx);
  else if (fromMode === "gfx" && isNote)
    void commitGfxIntoNote(ctx, par.id, idx);
}

export function commitEdgelessDrop(ctx: Hit.DropCtx) {
  const { std, blk, snap, fromId, fromMode, pt } = ctx;
  if (!U.matchModels(blk.model, [M.RootBlockModel])) return commitNoteDrop(ctx);
  const gfx = std.get(Gfx.GfxControllerIdentifier);
  if (!snap || !gfx.surface || !pt) return;
  if (fromMode === "gfx") {
    if (fromId !== std.store.id) void mergeCrossDocGfx(std, snap, pt);
    return;
  }
  const st = std.store;
  const sc = st.schema;
  const mc = gfx.viewport.toModelCoordFromClientCoord([pt.x, pt.y]);
  const mPt = G.Point.from(mc);
  const xy = (w: number, h: number) =>
    new G.Bound(mPt.x, mPt.y, w, h).serialize();
  const surf = snap.content.filter((b) =>
    sc.safeValidate(b.flavour, "myoxus:surface"),
  );
  const page = snap.content.filter(
    (b) => !surf.includes(b) && sc.safeValidate(b.flavour, "myoxus:page"),
  );
  if (surf.length + page.length === snap.content.length) {
    const pairs = [
      [surf, gfx.surface.id, true],
      [page, st.root?.id, false],
    ] as const;
    for (const [list, pid, onS] of pairs) {
      if (!list.length || !pid) continue;
      const sub = { ...snap, content: [...list] };
      Hit.translateSnapshot(std, sub, mPt, true);
      void importSlice(std, sub, pid).then((sl) =>
        sl?.content.forEach((b, i) => {
          const src = list[i];
          if (!src || (onS && b.id !== src.id)) return;
          if (b.flavour === "myoxus:embed-iframe")
            st.updateBlock(b.id, { xywh: src.props.xywh });
          else if ((onS ? SURF_RE : CARD_RE).test(b.flavour))
            st.updateBlock(b.id, {
              xywh: src.props.xywh,
              style: src.props.style,
            });
        }),
      );
    }
    return void std.selection.clear(["block"]);
  }
  const noteBlks = snap.content.filter((b) =>
    sc.safeValidate(b.flavour, "myoxus:note"),
  );
  const dndApi = std.getOptional(Svc.DndApiExtensionIdentifier);
  if (
    dndApi &&
    snap.pageId !== st.doc.id &&
    st.workspace.docs.has(snap.pageId)
  ) {
    const xywh = xy(C.EMBED_CARD_WIDTH.vertical, C.EMBED_CARD_HEIGHT.vertical);
    const props = {
      blockIds: noteBlks.map((b) => b.id),
      style: "vertical" as const,
      xywh,
    };
    const linked = dndApi.fromEntity({ docId: snap.pageId, props });
    if (linked) void importSlice(std, linked, gfx.surface.id);
    return void std.selection.clear(["block"]);
  }
  const firstId = snap.content[0]?.id;
  const firstModel = firstId ? st.getModelById(firstId) : null;
  const srcNote = firstModel ? U.findNoteBlockModel(firstModel) : null;
  const xywh = xy(M.DEFAULT_NOTE_WIDTH, M.DEFAULT_NOTE_HEIGHT);
  const pos = srcNote?.children[0]?.id === firstId ? "before" : "after";
  const nid = srcNote
    ? st.addSiblingBlocks(srcNote, [{ flavour: "myoxus:note", xywh }], pos)[0]
    : st.addBlock("myoxus:note", { xywh }, st.root!);
  void importSlice(std, { ...snap, content: noteBlks }, nid);
  std.selection.clear(["block"]);
}
