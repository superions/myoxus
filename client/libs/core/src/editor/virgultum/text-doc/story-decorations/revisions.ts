// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { TextDocMarkupViewMode } from "@myoxus/core/modules/text-doc/api";
import {
  getParagraphYText,
  listOrderedStoryBlocks,
  type TextDocRevisionMeta,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import {
  getRevisionMeta,
  listRevisionOccurrences,
  listRevisions,
  type TextDocMarkupViewMode as VirgultumMarkupViewMode,
  type TextDocRevisionEntry,
  type TextDocRevisionOccurrence,
} from "@virgultum/content/text-doc/track-changes";

export interface TextDocRevisionDecorationContext {
  readonly storyId: string;
  readonly rootElement: HTMLElement;
  readonly session: TextDocSession;
  readonly markupMode?: TextDocMarkupViewMode;
  readonly resolveTextRange: (
    blockId: string,
    startOffset: number,
    endOffset: number,
  ) => Range | null;
}

/** Map API/UI `TextDocMarkupViewMode` to `@virgultum/content` track-changes mode. */
export function toVirgultumMarkupMode(
  mode: TextDocMarkupViewMode | undefined,
): VirgultumMarkupViewMode {
  switch (mode) {
    case "all_markup":
      return "all";
    case "simple_markup":
      return "simple";
    case "original":
      return "original";
    case "no_markup":
    default:
      return "none";
  }
}

/** Format an ISO revision timestamp using the active UI locale (never hardcoded). */
export function formatRevisionTimestamp(
  dateIso: string | undefined,
  locale?: string,
): string {
  if (!dateIso) return "";
  const parsed = Date.parse(dateIso);
  if (Number.isNaN(parsed)) return dateIso;
  try {
    return new Intl.DateTimeFormat(locale || undefined, {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(new Date(parsed));
  } catch {
    return dateIso;
  }
}

/** Enriched document revision item combining metadata, occurrences, and excerpt. */
export interface TextDocRevisionSummaryItem {
  readonly revId: string;
  readonly meta: TextDocRevisionMeta;
  readonly occurrences: readonly TextDocRevisionOccurrence[];
  readonly primaryOccurrence: TextDocRevisionOccurrence | null;
  readonly excerpt: string;
}

function readOccurrenceExcerpt(
  session: TextDocSession,
  occ: TextDocRevisionOccurrence,
): string {
  if (
    occ.targetKind !== "run" ||
    !occ.storyId ||
    !occ.blockId ||
    occ.utf16Offset === undefined ||
    occ.length === undefined ||
    occ.length <= 0
  ) {
    return "";
  }
  const ytext = getParagraphYText(session.ydoc, occ.storyId, occ.blockId);
  if (!ytext) return "";
  let cursor = 0;
  const targetStart = occ.utf16Offset;
  const targetEnd = occ.utf16Offset + occ.length;
  let out = "";
  for (const op of ytext.toDelta() as Array<{ insert?: unknown }>) {
    const len = typeof op.insert === "string" ? op.insert.length : 1;
    const end = cursor + len;
    if (end > targetStart && cursor < targetEnd) {
      if (typeof op.insert === "string") {
        const s = Math.max(targetStart, cursor) - cursor;
        const e = Math.min(targetEnd, end) - cursor;
        out += op.insert.slice(s, e);
      } else {
        out += " ";
      }
    }
    cursor = end;
  }
  const trimmed = out.replace(/\s+/g, " ").trim();
  return trimmed.length > 140 ? `${trimmed.slice(0, 139)}…` : trimmed;
}

/**
 * List all active revisions in document order (falling back to registry order
 * for revisions without story occurrences), enriched with their occurrences
 * and a concise text excerpt for the Reviewing pane & Previous/Next navigation.
 */
export function listOrderedRevisionItems(
  session: TextDocSession,
): TextDocRevisionSummaryItem[] {
  const registry: TextDocRevisionEntry[] = listRevisions(session.ydoc);
  const metaById = new Map<string, TextDocRevisionMeta>();
  for (const entry of registry) {
    metaById.set(entry.revId, entry.meta);
  }

  const occurrences = listRevisionOccurrences(session.ydoc);
  const occsByRev = new Map<string, TextDocRevisionOccurrence[]>();
  const orderedIds: string[] = [];
  const seen = new Set<string>();

  for (const occ of occurrences) {
    let list = occsByRev.get(occ.revId);
    if (!list) {
      list = [];
      occsByRev.set(occ.revId, list);
    }
    list.push(occ);
    if (!seen.has(occ.revId)) {
      seen.add(occ.revId);
      orderedIds.push(occ.revId);
    }
  }

  for (const entry of registry) {
    if (!seen.has(entry.revId)) {
      seen.add(entry.revId);
      orderedIds.push(entry.revId);
    }
  }

  const items: TextDocRevisionSummaryItem[] = [];
  for (const revId of orderedIds) {
    const occList = occsByRev.get(revId) ?? [];
    if (occList.length === 0) {
      // Skip orphan registry entries with zero active targets in the document.
      continue;
    }
    const meta: TextDocRevisionMeta = metaById.get(revId) ??
      getRevisionMeta(session.ydoc, revId) ?? {
        kind: occList[0]!.kind,
        author: "",
        date: "",
      };
    const excerpts: string[] = [];
    for (const occ of occList) {
      const snippet = readOccurrenceExcerpt(session, occ);
      if (snippet) excerpts.push(snippet);
      if (excerpts.join(" ").length >= 140) break;
    }
    const combined = excerpts.join(" ").trim();
    items.push({
      revId,
      meta,
      occurrences: occList,
      primaryOccurrence: occList[0] ?? null,
      excerpt: combined.length > 140 ? `${combined.slice(0, 139)}…` : combined,
    });
  }

  return items;
}

// ---------------------------------------------------------------------------
// Per-session Focused Revision State (shared by Review ribbon, sidecard & canvas)
// ---------------------------------------------------------------------------

interface RevisionFocusStore {
  selectedRevId: string | null;
  readonly listeners: Set<() => void>;
}

const focusStoreBySession = new WeakMap<TextDocSession, RevisionFocusStore>();

function getOrCreateFocusStore(session: TextDocSession): RevisionFocusStore {
  let store = focusStoreBySession.get(session);
  if (!store) {
    store = {
      selectedRevId: null,
      listeners: new Set(),
    };
    focusStoreBySession.set(session, store);
  }
  return store;
}

export function getSelectedRevisionId(session: TextDocSession): string | null {
  return focusStoreBySession.get(session)?.selectedRevId ?? null;
}

export function setSelectedRevisionId(
  session: TextDocSession,
  revId: string | null,
): void {
  const store = getOrCreateFocusStore(session);
  if (store.selectedRevId === revId) return;
  store.selectedRevId = revId;
  for (const listener of store.listeners) {
    listener();
  }
}

export function subscribeSelectedRevisionId(
  session: TextDocSession,
  listener: () => void,
): () => void {
  const store = getOrCreateFocusStore(session);
  store.listeners.add(listener);
  return () => {
    store.listeners.delete(listener);
  };
}

/**
 * Scroll the Word canvas smoothly to the first rendered element belonging to
 * `revId` (falling back to the paragraph element when only a non-run target
 * or hidden run exists).
 */
export function scrollToRevisionInContainer(
  container: HTMLElement | null,
  session: TextDocSession,
  revId: string,
): boolean {
  if (!container || !revId) return false;
  const escaped =
    typeof CSS !== "undefined" && typeof CSS.escape === "function"
      ? CSS.escape(revId)
      : revId.replaceAll('"', '\\"');
  const direct = container.querySelector<HTMLElement>(
    `[data-word-rev-ins="${escaped}"], [data-word-rev-del="${escaped}"], [data-word-rev-fmt="${escaped}"], [data-word-para-mark-del-rev="${escaped}"], [data-word-para-mark-ins-rev="${escaped}"]`,
  );
  if (direct) {
    direct.scrollIntoView({ behavior: "smooth", block: "center" });
    return true;
  }
  const occ = listRevisionOccurrences(session.ydoc).find(
    (o) => o.revId === revId && o.blockId,
  );
  if (occ?.blockId) {
    const escapedBlock =
      typeof CSS !== "undefined" && typeof CSS.escape === "function"
        ? CSS.escape(occ.blockId)
        : occ.blockId.replaceAll('"', '\\"');
    const blockEl = container.querySelector<HTMLElement>(
      `[data-word-block-id="${escapedBlock}"]`,
    );
    if (blockEl) {
      blockEl.scrollIntoView({ behavior: "smooth", block: "center" });
      return true;
    }
  }
  return false;
}

/**
 * Step `delta` (`+1` for Next, `-1` for Previous) across active ordered
 * revisions, update focused state, and scroll the canvas to the target.
 */
export function navigateTextDocRevision(
  session: TextDocSession,
  delta: 1 | -1,
  container?: HTMLElement | null,
): TextDocRevisionSummaryItem | null {
  const items = listOrderedRevisionItems(session);
  if (items.length === 0) {
    setSelectedRevisionId(session, null);
    return null;
  }
  const currentId = getSelectedRevisionId(session);
  const currentIdx = currentId
    ? items.findIndex((item) => item.revId === currentId)
    : -1;
  const nextIdx =
    currentIdx === -1
      ? delta > 0
        ? 0
        : items.length - 1
      : (currentIdx + delta + items.length) % items.length;
  const target = items[nextIdx]!;
  setSelectedRevisionId(session, target.revId);
  if (container) {
    scrollToRevisionInContainer(container, session, target.revId);
  }
  return target;
}

// ---------------------------------------------------------------------------
// Multi-instance CSS Custom Highlight Registry (`word-rev-ins`, `word-rev-del`, `word-rev-active`)
// ---------------------------------------------------------------------------

interface StoryRevisionHighlightBuckets {
  readonly ins: Range[];
  readonly del: Range[];
  readonly active: Range[];
}

class TextDocRevisionHighlightRegistry {
  private readonly byInstance = new Map<
    number,
    StoryRevisionHighlightBuckets
  >();
  private nextId = 1;

  allocate(): number {
    const id = this.nextId;
    this.nextId += 1;
    return id;
  }

  set(id: number, buckets: StoryRevisionHighlightBuckets): void {
    this.byInstance.set(id, buckets);
    this.flush();
  }

  delete(id: number): void {
    if (!this.byInstance.delete(id)) return;
    this.flush();
  }

  private flush(): void {
    const registry = (
      globalThis as unknown as {
        CSS?: { highlights?: Map<string, unknown> };
        Highlight?: new (...ranges: Range[]) => unknown;
      }
    ).CSS?.highlights;
    const HighlightCtor = (
      globalThis as unknown as {
        Highlight?: new (...ranges: Range[]) => unknown;
      }
    ).Highlight;
    if (!registry || typeof HighlightCtor !== "function") return;

    const allIns: Range[] = [];
    const allDel: Range[] = [];
    const allActive: Range[] = [];
    for (const entry of this.byInstance.values()) {
      allIns.push(...entry.ins);
      allDel.push(...entry.del);
      allActive.push(...entry.active);
    }

    if (allIns.length > 0) {
      registry.set("word-rev-ins", new HighlightCtor(...allIns));
    } else {
      registry.delete("word-rev-ins");
    }
    if (allDel.length > 0) {
      registry.set("word-rev-del", new HighlightCtor(...allDel));
    } else {
      registry.delete("word-rev-del");
    }
    if (allActive.length > 0) {
      registry.set("word-rev-active", new HighlightCtor(...allActive));
    } else {
      registry.delete("word-rev-active");
    }
  }
}

const textDocRevisionHighlightRegistry = new TextDocRevisionHighlightRegistry();

/**
 * Project live Track Changes highlights (`word-rev-ins`, `word-rev-del`,
 * `word-rev-active`) across the active story using CSS Custom Highlight API
 * when `markupMode === "all_markup"`, and clear cleanly in other modes.
 */
export function applyRevisionStoryDecorations(
  ctx: TextDocRevisionDecorationContext,
): () => void {
  const instanceId = textDocRevisionHighlightRegistry.allocate();

  const recompute = () => {
    if (ctx.markupMode !== "all_markup") {
      textDocRevisionHighlightRegistry.delete(instanceId);
      return;
    }

    const selectedRevId = getSelectedRevisionId(ctx.session);
    const orderedBlocks = listOrderedStoryBlocks(ctx.session.ydoc, ctx.storyId);
    const insRanges: Range[] = [];
    const delRanges: Range[] = [];
    const activeRanges: Range[] = [];

    for (const blk of orderedBlocks) {
      if (blk.kind !== "para") continue;
      let cursor = 0;
      for (const op of blk.text.toDelta() as Array<{
        insert?: unknown;
        attributes?: Record<string, unknown>;
      }>) {
        const len = typeof op.insert === "string" ? op.insert.length : 1;
        const attrs = op.attributes;
        if (attrs && typeof op.insert === "string" && len > 0) {
          const insId =
            typeof attrs.ins === "string" && attrs.ins.trim().length > 0
              ? attrs.ins.trim()
              : null;
          const delId =
            typeof attrs.del === "string" && attrs.del.trim().length > 0
              ? attrs.del.trim()
              : null;
          const fmtRev =
            attrs.fmtChange &&
            typeof attrs.fmtChange === "object" &&
            typeof (attrs.fmtChange as { rev?: unknown }).rev === "string"
              ? (attrs.fmtChange as { rev: string }).rev
              : null;

          if (insId || delId || (selectedRevId && fmtRev === selectedRevId)) {
            const range = ctx.resolveTextRange(
              blk.blockId,
              cursor,
              cursor + len,
            );
            if (range && !range.collapsed) {
              const isSelected =
                selectedRevId !== null &&
                (insId === selectedRevId ||
                  delId === selectedRevId ||
                  fmtRev === selectedRevId);
              if (isSelected) {
                activeRanges.push(range);
              } else if (delId) {
                delRanges.push(range);
              } else if (insId) {
                insRanges.push(range);
              }
            }
          }
        }
        cursor += len;
      }
    }

    if (
      insRanges.length === 0 &&
      delRanges.length === 0 &&
      activeRanges.length === 0
    ) {
      textDocRevisionHighlightRegistry.delete(instanceId);
    } else {
      textDocRevisionHighlightRegistry.set(instanceId, {
        ins: insRanges,
        del: delRanges,
        active: activeRanges,
      });
    }
  };

  recompute();
  const unsubFocus = subscribeSelectedRevisionId(ctx.session, recompute);

  return () => {
    unsubFocus();
    textDocRevisionHighlightRegistry.delete(instanceId);
  };
}
