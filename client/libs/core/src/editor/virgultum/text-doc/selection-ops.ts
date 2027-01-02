// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  BODY_STORY_ID,
  extractTableText,
  getParagraphDelta,
  isCollapsedWordSelection,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  toPlainObject,
  trySanitizeWordUrl,
  type TextDocBlock,
  type TextDocCharProps,
  type TextDocParaBlock,
  type TextDocSelection,
  type TextDocSession,
  type TextDocTextEmbed,
} from "@virgultum/content/text-doc";
import { checkControlRangeEditability } from "@virgultum/content/text-doc/objects-ops";
import {
  getTextDocStyleSheet,
  resolveEffectiveCharProps,
  resolveEffectiveParaProps,
  type TextDocResolvedChar,
  type TextDocResolvedPara,
} from "@virgultum/content/text-doc/styles-ops";
import {
  trackedDeleteParagraphMark,
  trackedDeleteTableRow,
} from "@virgultum/content/text-doc/track-changes";
import * as Y from "yjs";

/** Unicode word character matcher including combining diacritical marks (`\p{M}`). */
export const WORD_CHAR_RE = /[\p{L}\p{N}\p{M}_]/u;

/**
 * Character formatting keys cleared by "Clear All Formatting" on `para.mark`
 * and pending typing marks (strictly preserves revision metadata `ins`/`del`/
 * `fmtChange`, hyperlinks `link*`, and symbol font identity `symFont`).
 */
const CLEARABLE_MARK_KEYS: readonly (keyof TextDocCharProps)[] = [
  "style",
  "font",
  "fontAsciiTheme",
  "fontHansiTheme",
  "fontCs",
  "fontEa",
  "fontEaTheme",
  "fontCsTheme",
  "size",
  "sizeCs",
  "bold",
  "boldCs",
  "italic",
  "italicCs",
  "underline",
  "underlineColor",
  "strike",
  "doubleStrike",
  "color",
  "highlight",
  "shading",
  "border",
  "vertAlign",
  "caps",
  "smallCaps",
  "hidden",
  "webHidden",
  "snapToGrid",
  "spacing",
  "scale",
  "position",
  "kern",
  "outline",
  "shadow",
  "emboss",
  "engrave",
  "textEffects",
  "emphasis",
  "ligatures",
  "lang",
  "noProof",
  "rtl",
  "cs",
  "langBidi",
  "langEa",
  "eastAsianLayout",
];

// ---------------------------------------------------------------------------
// Ephemeral Caret Stored Marks (`pendingTypingMarks`)
// ---------------------------------------------------------------------------

interface PendingMarksBucket {
  storyId: string;
  blockId: string;
  offset: number;
  patch: Record<string, unknown>;
}

interface PendingMarksStore {
  bucket: PendingMarksBucket | null;
  readonly listeners: Set<() => void>;
  unsubSession: (() => void) | null;
}

const pendingMarksBySession = new WeakMap<TextDocSession, PendingMarksStore>();

function getOrCreatePendingStore(session: TextDocSession): PendingMarksStore {
  let store = pendingMarksBySession.get(session);
  if (!store) {
    store = {
      bucket: null,
      listeners: new Set(),
      unsubSession: null,
    };
    const captured = store;
    captured.unsubSession = session.subscribe(() => {
      const b = captured.bucket;
      if (!b) return;
      const sel = session.selection;
      if (
        !sel ||
        sel.kind !== "text" ||
        !isCollapsedWordSelection(sel) ||
        sel.storyId !== b.storyId ||
        sel.focus.blockId !== b.blockId ||
        sel.focus.offset !== b.offset
      ) {
        captured.bucket = null;
        for (const listener of captured.listeners) {
          listener();
        }
      }
    });
    pendingMarksBySession.set(session, store);
  }
  return store;
}

/** Subscribe to ephemeral collapsed-caret typing mark changes on `session`. */
export function subscribePendingTypingMarks(
  session: TextDocSession,
  listener: () => void,
): () => void {
  const store = getOrCreatePendingStore(session);
  store.listeners.add(listener);
  return () => {
    store.listeners.delete(listener);
  };
}

/** Read ephemeral collapsed-caret typing marks if they match the exact caret point. */
export function getPendingTypingMarks(
  session: TextDocSession,
  storyId: string,
  blockId: string,
  offset: number,
): Record<string, unknown> | undefined {
  const store = pendingMarksBySession.get(session);
  const b = store?.bucket;
  if (!b) return undefined;
  if (b.storyId !== storyId || b.blockId !== blockId || b.offset !== offset) {
    return undefined;
  }
  return Object.keys(b.patch).length > 0 ? { ...b.patch } : undefined;
}

/** Merge a character formatting patch into the ephemeral caret typing marks. */
export function mergePendingTypingMarks(
  session: TextDocSession,
  storyId: string,
  blockId: string,
  offset: number,
  patch: Record<string, unknown>,
): void {
  const store = getOrCreatePendingStore(session);
  const samePoint =
    store.bucket &&
    store.bucket.storyId === storyId &&
    store.bucket.blockId === blockId &&
    store.bucket.offset === offset;
  const nextPatch: Record<string, unknown> = samePoint
    ? { ...store.bucket!.patch }
    : {};
  for (const [key, val] of Object.entries(patch)) {
    if (val === undefined) continue;
    nextPatch[key] = val;
  }
  store.bucket = { storyId, blockId, offset, patch: nextPatch };
  for (const listener of store.listeners) {
    listener();
  }
}

/** Clear any ephemeral collapsed-caret typing marks on `session`. */
export function clearPendingTypingMarks(session: TextDocSession): void {
  const store = pendingMarksBySession.get(session);
  if (!store || !store.bucket) return;
  store.bucket = null;
  for (const listener of store.listeners) {
    listener();
  }
}

/**
 * Merge ephemeral caret typing marks on top of base run attributes, applying
 * explicit `null` clears and stripping non-inheritable link/revision metadata.
 */
export function applyPendingMarksToAttrs(
  base: TextDocCharProps | undefined,
  pending: Record<string, unknown> | undefined,
): TextDocCharProps | undefined {
  if (!base && !pending) return undefined;
  const merged: Record<string, unknown> = base ? { ...base } : {};
  if (pending) {
    for (const [key, val] of Object.entries(pending)) {
      if (val === null || val === undefined) {
        delete merged[key];
      } else {
        merged[key] = structuredClone(val);
      }
    }
  }
  delete merged.link;
  delete merged.linkTooltip;
  delete merged.linkHistory;
  delete merged.ins;
  delete merged.del;
  delete merged.fmtChange;
  return Object.keys(merged).length > 0
    ? (merged as TextDocCharProps)
    : undefined;
}

// ---------------------------------------------------------------------------
// Offset & Selection Helpers
// ---------------------------------------------------------------------------

/** Build a Y.Text UTF-16-aligned string where every inline embed is `\uFFFC`. */
export function paragraphAlignedText(
  session: TextDocSession,
  storyId: string,
  blockId: string,
): string {
  const delta = getParagraphDelta(session.ydoc, storyId, blockId);
  let out = "";
  for (const op of delta) {
    out += typeof op.insert === "string" ? op.insert : "\uFFFC";
  }
  return out;
}

/**
 * Return the `[from, to)` word span when `offset` lies strictly inside a word
 * (a word character on both sides), preserving Unicode combining marks `\p{M}`.
 */
export function findInteriorWordBounds(
  alignedText: string,
  offset: number,
): { readonly from: number; readonly to: number } | null {
  if (offset <= 0 || offset >= alignedText.length) return null;
  if (!WORD_CHAR_RE.test(alignedText[offset - 1] ?? "")) return null;
  if (!WORD_CHAR_RE.test(alignedText[offset] ?? "")) return null;
  let from = offset;
  while (from > 0 && WORD_CHAR_RE.test(alignedText[from - 1] ?? "")) {
    from -= 1;
  }
  let to = offset;
  while (to < alignedText.length && WORD_CHAR_RE.test(alignedText[to] ?? "")) {
    to += 1;
  }
  return to > from ? { from, to } : null;
}

export interface TextDocResolvedSelection {
  readonly storyId: string;
  readonly blocks: readonly TextDocBlock[];
  readonly paragraphs: readonly TextDocParaBlock[];
  readonly startOffset: number;
  readonly endOffset: number;
  readonly isRange: boolean;
}

/** Resolve the active selection (or fallback first paragraph) in `activeStoryId`. */
export function resolveWordSelection(
  session: TextDocSession,
  activeStoryId: string,
): TextDocResolvedSelection {
  const storyId = activeStoryId || BODY_STORY_ID;
  const blocks = listOrderedStoryBlocks(session.ydoc, storyId);
  const sel = session.selection;

  if (sel?.kind === "text" && sel.storyId === storyId) {
    const { start, end } = normalizeTextSelectionOrder(session.ydoc, sel);
    const sIdx = blocks.findIndex((b) => b.blockId === start.blockId);
    const eIdx = blocks.findIndex((b) => b.blockId === end.blockId);
    if (sIdx !== -1 && eIdx >= sIdx) {
      const paragraphs = blocks
        .slice(sIdx, eIdx + 1)
        .filter((b): b is TextDocParaBlock => b.kind === "para");
      if (paragraphs.length > 0) {
        return {
          storyId,
          blocks,
          paragraphs,
          startOffset: start.offset,
          endOffset: end.offset,
          isRange: !isCollapsedWordSelection(sel),
        };
      }
    }
  }

  const firstPara = blocks.find(
    (b): b is TextDocParaBlock => b.kind === "para",
  );
  const fallbackLen = firstPara
    ? paragraphAlignedText(session, storyId, firstPara.blockId).length
    : 0;
  return {
    storyId,
    blocks,
    paragraphs: firstPara ? [firstPara] : [],
    startOffset: fallbackLen,
    endOffset: fallbackLen,
    isRange: false,
  };
}

/**
 * Inspect resolved character, paragraph, and list formatting at the active
 * selection.
 *
 * For non-collapsed ranges, strictly inspects runs inside `[start, end)` so a
 * selection starting on an exact run boundary never reads the preceding run.
 * For collapsed carets, overlays ephemeral `pendingTypingMarks` on top of the
 * run under the caret (or `para.mark` for empty paragraphs).
 */
export function inspectActiveWordFormatting(
  session: TextDocSession,
  activeStoryId: string,
): {
  readonly char: TextDocResolvedChar | null;
  readonly para: TextDocResolvedPara | null;
  readonly listKind: "bullet" | "decimal" | "none";
} {
  const { storyId, paragraphs, startOffset, endOffset, isRange } =
    resolveWordSelection(session, activeStoryId);
  const first = paragraphs[0];
  if (!first) return { char: null, para: null, listKind: "none" };

  const sheet = getTextDocStyleSheet(session.ydoc);
  const para = resolveEffectiveParaProps(sheet, first.props).resolved;

  let directAttrs: TextDocCharProps | undefined;
  let styleOwner = first.props?.style;

  if (isRange) {
    let found = false;
    for (let idx = 0; idx < paragraphs.length && !found; idx += 1) {
      const blk = paragraphs[idx]!;
      const delta = getParagraphDelta(session.ydoc, storyId, blk.blockId);
      const alignedLen = delta.reduce(
        (acc, op) =>
          acc + (typeof op.insert === "string" ? op.insert.length : 1),
        0,
      );
      const from = idx === 0 ? startOffset : 0;
      const to = idx === paragraphs.length - 1 ? endOffset : alignedLen;
      if (to <= from) continue;
      let pos = 0;
      for (const op of delta) {
        const len = typeof op.insert === "string" ? op.insert.length : 1;
        const opEnd = pos + len;
        if (typeof op.insert === "string" && opEnd > from && pos < to) {
          directAttrs = op.attributes;
          styleOwner = blk.props?.style;
          found = true;
          break;
        }
        pos = opEnd;
      }
    }
    if (!found) {
      directAttrs = first.mark;
    }
  } else {
    const delta = getParagraphDelta(session.ydoc, storyId, first.blockId);
    let pos = 0;
    let matchedRun = false;
    for (const op of delta) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const opEnd = pos + len;
      if (typeof op.insert === "string") {
        if (startOffset > pos && startOffset <= opEnd) {
          directAttrs = op.attributes;
          matchedRun = true;
          break;
        }
        if (startOffset === 0 && pos === 0 && len > 0) {
          directAttrs = op.attributes;
          matchedRun = true;
          break;
        }
      }
      pos = opEnd;
    }
    if (!matchedRun) {
      directAttrs = first.mark;
    }
    const pending = getPendingTypingMarks(
      session,
      storyId,
      first.blockId,
      startOffset,
    );
    if (pending) {
      const merged: Record<string, unknown> = directAttrs
        ? { ...directAttrs }
        : {};
      for (const [k, v] of Object.entries(pending)) {
        if (v === null || v === undefined) {
          delete merged[k];
        } else {
          merged[k] = v;
        }
      }
      directAttrs = merged as TextDocCharProps;
    }
  }

  const char = resolveEffectiveCharProps(
    sheet,
    styleOwner,
    directAttrs,
  ).resolved;

  let listKind: "bullet" | "decimal" | "none" = "none";
  if (para.numbering) {
    const rawNum = toPlainObject(session.meta?.get("numbering")) as
      | {
          nums?: Array<{ id?: number; abstractId?: number }>;
          abstracts?: Array<{
            id?: number;
            levels?: Array<{ format?: string }>;
          }>;
        }
      | undefined;
    const numId = para.numbering.num;
    const numEntry = rawNum?.nums?.find((n) => Number(n.id) === numId);
    const absId = numEntry ? Number(numEntry.abstractId) : numId;
    const absEntry = rawNum?.abstracts?.find((a) => Number(a.id) === absId);
    const fmt = absEntry?.levels?.[para.numbering.level]?.format ?? "bullet";
    listKind = fmt === "bullet" ? "bullet" : "decimal";
  }

  return { char, para, listKind };
}

/**
 * Apply a character formatting patch across the active selection:
 * - Range selection: formats every selected paragraph slice.
 * - Collapsed caret strictly inside a word: formats that word.
 * - Collapsed caret elsewhere: updates ephemeral `pendingTypingMarks` (and
 *   mirrors into `para.mark` only when the paragraph is empty).
 */
export function applyWordCharPatch(
  session: TextDocSession,
  activeStoryId: string,
  patch: Record<string, unknown>,
): void {
  if (session.readonly) return;
  const { storyId, paragraphs, startOffset, endOffset, isRange } =
    resolveWordSelection(session, activeStoryId);
  if (paragraphs.length === 0) return;

  if (!isRange) {
    const para = paragraphs[0]!;
    const aligned = paragraphAlignedText(session, storyId, para.blockId);
    const wordBounds = findInteriorWordBounds(aligned, startOffset);
    if (wordBounds) {
      session.transactLocal(() => {
        session.formatRange(
          storyId,
          para.blockId,
          wordBounds.from,
          wordBounds.to - wordBounds.from,
          patch,
        );
      });
      return;
    }
    mergePendingTypingMarks(session, storyId, para.blockId, startOffset, patch);
    if (aligned.length === 0) {
      session.transactLocal(() => {
        session.setParagraphMark(storyId, para.blockId, patch);
      });
    }
    return;
  }

  session.transactLocal(() => {
    paragraphs.forEach((para, idx) => {
      const alignedLen = paragraphAlignedText(
        session,
        storyId,
        para.blockId,
      ).length;
      const from = idx === 0 ? startOffset : 0;
      const to = idx === paragraphs.length - 1 ? endOffset : alignedLen;
      if (to > from) {
        session.formatRange(storyId, para.blockId, from, to - from, patch);
      }
    });
  });
}

/** Toggle Bold / Italic / Underline consistently for Ribbon, Context Menu, and keyboard shortcuts. */
export function toggleWordQuickMark(
  session: TextDocSession,
  activeStoryId: string,
  mark: "bold" | "italic" | "underline",
): void {
  if (session.readonly) return;
  const active = inspectActiveWordFormatting(session, activeStoryId).char;
  const currentlyActive =
    mark === "underline"
      ? Boolean(active?.underline && active.underline !== "none")
      : Boolean(active?.[mark]);
  const patch =
    mark === "underline"
      ? { underline: currentlyActive ? "none" : "single" }
      : { [mark]: !currentlyActive };
  applyWordCharPatch(session, activeStoryId, patch);
}

/**
 * Clear direct character formatting across the active selection.
 *
 * Paragraph-level overrides (`align`, indents, spacing, shading, borders) are
 * reset only when the selection is collapsed or covers full paragraph(s), and
 * `para.mark` clears only formatting keys (preserving revisions/links/symFont).
 */
export function clearWordFormatting(
  session: TextDocSession,
  activeStoryId: string,
): void {
  if (session.readonly) return;
  const { storyId, paragraphs, startOffset, endOffset, isRange } =
    resolveWordSelection(session, activeStoryId);
  if (paragraphs.length === 0) return;

  clearPendingTypingMarks(session);

  session.transactLocal(() => {
    paragraphs.forEach((para, idx) => {
      const alignedLen = paragraphAlignedText(
        session,
        storyId,
        para.blockId,
      ).length;
      const from = isRange && idx === 0 ? startOffset : 0;
      const to =
        isRange && idx === paragraphs.length - 1 ? endOffset : alignedLen;
      if (to > from) {
        session.clearRangeFormatting(storyId, para.blockId, from, to - from);
      }
      const coversFullPara = !isRange || (from === 0 && to >= alignedLen);
      if (coversFullPara) {
        if (para.mark) {
          const markClear: Record<string, null> = {};
          for (const key of CLEARABLE_MARK_KEYS) {
            if (key in para.mark) {
              markClear[key] = null;
            }
          }
          if (Object.keys(markClear).length > 0) {
            session.setParagraphMark(storyId, para.blockId, markClear);
          }
        }
        session.setParagraphProps(storyId, para.blockId, {
          align: null,
          indentLeft: null,
          indentRight: null,
          indentFirst: null,
          spaceBefore: null,
          spaceBeforeAuto: null,
          spaceAfter: null,
          spaceAfterAuto: null,
          lineSpacing: null,
          shading: null,
          borders: null,
        });
      }
    });
  });
}

/**
 * Delete a text selection across one or more blocks (including intermediate
 * tables) inside an active transaction, merging boundary paragraphs cleanly
 * (or marking runs & paragraph marks with `del` when Track Changes is active).
 */
export function deleteTextSelectionInSession(
  session: TextDocSession,
  storyId: string,
  sel: Extract<TextDocSelection, { kind: "text" }>,
  options: { readonly forReplacement?: boolean } = {},
): {
  readonly blockId: string;
  readonly offset: number;
  readonly deletedPhysically: boolean;
} {
  const { start, end } = normalizeTextSelectionOrder(session.ydoc, sel);
  if (start.blockId === end.blockId) {
    if (end.offset > start.offset) {
      const res = session.deleteRangeWithResult(
        storyId,
        start.blockId,
        start.offset,
        end.offset - start.offset,
      );
      return {
        blockId: start.blockId,
        offset: options.forReplacement ? res.endOffsetAfter : start.offset,
        deletedPhysically: res.deletedPhysically,
      };
    }
    return {
      blockId: start.blockId,
      offset: start.offset,
      deletedPhysically: true,
    };
  }

  const blocks = listOrderedStoryBlocks(session.ydoc, storyId);
  const startIdx = blocks.findIndex((b) => b.blockId === start.blockId);
  const endIdx = blocks.findIndex((b) => b.blockId === end.blockId);
  if (startIdx === -1 || endIdx <= startIdx) {
    return {
      blockId: start.blockId,
      offset: start.offset,
      deletedPhysically: true,
    };
  }

  const tracking = session.isTrackingChanges();
  const startBlk = blocks[startIdx]!;
  if (startBlk.kind === "para") {
    const startLen = paragraphAlignedText(
      session,
      storyId,
      startBlk.blockId,
    ).length;
    if (startLen > start.offset) {
      session.deleteRangeWithResult(
        storyId,
        start.blockId,
        start.offset,
        startLen - start.offset,
      );
    }
  }
  const endBlk = blocks[endIdx]!;
  let endAfterOffset = 0;
  if (endBlk.kind === "para" && end.offset > 0) {
    const endRes = session.deleteRangeWithResult(
      storyId,
      end.blockId,
      0,
      end.offset,
    );
    endAfterOffset = endRes.endOffsetAfter;
  }

  if (tracking) {
    const actor = session.getRevisionActor();
    if (startBlk.kind === "para") {
      trackedDeleteParagraphMark(session.ydoc, storyId, start.blockId, actor, {
        origin: session.localOrigin,
        trackChanges: true,
      });
    }
    for (let i = startIdx + 1; i < endIdx; i += 1) {
      const mid = blocks[i];
      if (!mid) continue;
      if (mid.kind === "para") {
        if (mid.text.length > 0) {
          session.deleteRangeWithResult(
            storyId,
            mid.blockId,
            0,
            mid.text.length,
          );
        }
        trackedDeleteParagraphMark(session.ydoc, storyId, mid.blockId, actor, {
          origin: session.localOrigin,
          trackChanges: true,
        });
      } else if (mid.kind === "table") {
        const rowsMap = mid.map.get("rows");
        if (rowsMap instanceof Y.Map) {
          for (const rowId of rowsMap.keys()) {
            trackedDeleteTableRow(
              session.ydoc,
              storyId,
              mid.blockId,
              rowId,
              actor,
              {
                origin: session.localOrigin,
                trackChanges: true,
              },
            );
          }
        }
      }
    }
    return options.forReplacement && endBlk.kind === "para"
      ? {
          blockId: end.blockId,
          offset: endAfterOffset,
          deletedPhysically: false,
        }
      : {
          blockId: start.blockId,
          offset: start.offset,
          deletedPhysically: false,
        };
  }

  for (let i = endIdx - 1; i > startIdx; i -= 1) {
    const mid = blocks[i];
    if (mid) session.deleteBlock(storyId, mid.blockId);
  }
  if (startBlk.kind === "para" && endBlk.kind === "para") {
    session.mergeWithNextParagraph(storyId, start.blockId);
  }
  return {
    blockId: start.blockId,
    offset: start.offset,
    deletedPhysically: true,
  };
}

// ---------------------------------------------------------------------------
// Clipboard & Quote Extraction (Y.Text Delta-Aligned)
// ---------------------------------------------------------------------------

function escapeClipboardHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

/** Read resolved typing attributes (run + empty-para mark + pending marks) at `(blockId, offset)`. */
export function getResolvedTypingAttrsAt(
  session: TextDocSession,
  storyId: string,
  blockId: string,
  offset: number,
): TextDocCharProps | undefined {
  const delta = getParagraphDelta(session.ydoc, storyId, blockId);
  let pos = 0;
  let candidate: TextDocCharProps | undefined;
  for (const op of delta) {
    const len = typeof op.insert === "string" ? op.insert.length : 1;
    const end = pos + len;
    if (typeof op.insert === "string") {
      if (offset > pos && offset <= end) {
        candidate = op.attributes ? { ...op.attributes } : undefined;
        break;
      }
      if (offset === 0 && pos === 0 && len > 0) {
        candidate = op.attributes ? { ...op.attributes } : undefined;
        break;
      }
    }
    pos = end;
  }
  if (!candidate) {
    const blk = session.getBlock(storyId, blockId);
    if (blk?.kind === "para" && blk.mark && blk.text.length === 0) {
      candidate = { ...blk.mark };
    }
  }
  if (candidate && "symFont" in candidate) {
    delete candidate.symFont;
  }
  const pending = getPendingTypingMarks(session, storyId, blockId, offset);
  return applyPendingMarksToAttrs(candidate, pending);
}

/** Extract human-readable text for an inline embed object in Y.Text delta space. */
export function extractInlineEmbedText(
  session: TextDocSession,
  embed: TextDocTextEmbed,
): string {
  if ("kind" in embed && embed.kind === "break") return "\n";
  if ("objId" in embed && typeof embed.objId === "string") {
    const raw = toPlainObject(session.objects?.get(embed.objId));
    if (!raw) return "";
    if (raw.type === "field" && typeof raw.result === "string") {
      return raw.result;
    }
    if (raw.type === "equation" && typeof raw.linear === "string") {
      return raw.linear;
    }
    if (raw.type === "ruby" && typeof raw.base === "string") {
      return raw.base;
    }
    if (raw.type === "positionalTab") return "\t";
    if (raw.type === "opaque" && typeof raw.text === "string") {
      return raw.text;
    }
  }
  return "";
}

/**
 * Serialize the active non-collapsed selection to sanitized `{ plain, html }`
 * clipboard payloads, preserving inline embeds and intermediate tables.
 */
export function serializeSelectionForClipboard(
  session: TextDocSession,
  activeStoryId: string,
  explicitSel?: Extract<TextDocSelection, { kind: "text" }>,
): { readonly plain: string; readonly html: string } | null {
  const storyId = activeStoryId || BODY_STORY_ID;
  const sel = explicitSel ?? session.selection;
  if (!sel || sel.kind !== "text" || sel.storyId !== storyId) return null;
  if (isCollapsedWordSelection(sel)) return null;

  const { start, end } = normalizeTextSelectionOrder(session.ydoc, sel);
  const blocks = listOrderedStoryBlocks(session.ydoc, storyId);
  const startIdx = blocks.findIndex((b) => b.blockId === start.blockId);
  const endIdx = blocks.findIndex((b) => b.blockId === end.blockId);
  if (startIdx === -1 || endIdx < startIdx) return null;

  const plainLines: string[] = [];
  const htmlParts: string[] = [];

  for (let i = startIdx; i <= endIdx; i += 1) {
    const blk = blocks[i];
    if (!blk) continue;
    if (blk.kind === "table") {
      const tablePlain = extractTableText(session.ydoc, blk.map, "final");
      if (tablePlain) {
        plainLines.push(tablePlain);
        const rows = tablePlain
          .split("\n")
          .map(
            (row) =>
              `<tr>${row
                .split("\t")
                .map((cell) => `<td>${escapeClipboardHtml(cell)}</td>`)
                .join("")}</tr>`,
          )
          .join("");
        htmlParts.push(`<table><tbody>${rows}</tbody></table>`);
      }
      continue;
    }

    const delta = getParagraphDelta(session.ydoc, storyId, blk.blockId);
    const alignedLen = delta.reduce(
      (acc, op) => acc + (typeof op.insert === "string" ? op.insert.length : 1),
      0,
    );
    const sliceStart = i === startIdx ? start.offset : 0;
    const sliceEnd = i === endIdx ? end.offset : alignedLen;
    let pos = 0;
    let linePlain = "";
    let lineHtml = "";

    for (const op of delta) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const opEnd = pos + len;
      if (!op.attributes?.del) {
        if (typeof op.insert === "string") {
          const from = Math.max(sliceStart, pos);
          const to = Math.min(sliceEnd, opEnd);
          if (to > from) {
            const seg = op.insert.slice(from - pos, to - pos);
            linePlain += seg;
            let frag = escapeClipboardHtml(seg);
            if (op.attributes?.bold) frag = `<strong>${frag}</strong>`;
            if (op.attributes?.italic) frag = `<em>${frag}</em>`;
            if (
              op.attributes?.underline &&
              op.attributes.underline !== "none"
            ) {
              frag = `<u>${frag}</u>`;
            }
            if (op.attributes?.link) {
              const safe = trySanitizeWordUrl(op.attributes.link);
              if (safe) {
                frag = `<a href="${escapeClipboardHtml(safe)}">${frag}</a>`;
              }
            }
            lineHtml += frag;
          }
        } else if (pos >= sliceStart && pos < sliceEnd) {
          const embedText = extractInlineEmbedText(session, op.insert);
          if (embedText) {
            linePlain += embedText;
            lineHtml += escapeClipboardHtml(embedText);
          }
        }
      }
      pos = opEnd;
    }
    plainLines.push(linePlain);
    htmlParts.push(`<p>${lineHtml}</p>`);
  }

  return { plain: plainLines.join("\n"), html: htmlParts.join("") };
}

/**
 * Extract the selected plain-text quote in Y.Text delta offset space, skipping
 * tracked deletions (`del`) without shifting offsets across embeds or deletions.
 */
export function readSelectedQuoteInDeltaSpace(
  session: TextDocSession,
  activeStoryId: string,
): string {
  const storyId = activeStoryId || BODY_STORY_ID;
  const sel = session.selection;
  if (!sel || sel.kind !== "text" || sel.storyId !== storyId) return "";
  if (isCollapsedWordSelection(sel)) return "";

  const { start, end } = normalizeTextSelectionOrder(session.ydoc, sel);
  const blocks = listOrderedStoryBlocks(session.ydoc, storyId);
  const sIdx = blocks.findIndex((b) => b.blockId === start.blockId);
  const eIdx = blocks.findIndex((b) => b.blockId === end.blockId);
  if (sIdx === -1 || eIdx < sIdx) return "";

  const parts: string[] = [];
  for (let i = sIdx; i <= eIdx; i += 1) {
    const blk = blocks[i];
    if (!blk || blk.kind !== "para") continue;
    const delta = getParagraphDelta(session.ydoc, storyId, blk.blockId);
    const alignedLen = delta.reduce(
      (acc, op) => acc + (typeof op.insert === "string" ? op.insert.length : 1),
      0,
    );
    const sliceStart = i === sIdx ? start.offset : 0;
    const sliceEnd = i === eIdx ? end.offset : alignedLen;
    let pos = 0;
    let line = "";
    for (const op of delta) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const opEnd = pos + len;
      if (!op.attributes?.del) {
        if (typeof op.insert === "string") {
          const from = Math.max(sliceStart, pos);
          const to = Math.min(sliceEnd, opEnd);
          if (to > from) {
            line += op.insert.slice(from - pos, to - pos);
          }
        } else if (pos >= sliceStart && pos < sliceEnd) {
          line += extractInlineEmbedText(session, op.insert);
        }
      }
      pos = opEnd;
    }
    if (line.trim()) parts.push(line.trim());
  }
  return parts.join(" ").trim();
}

/**
 * Locate the contiguous hyperlink span covering `offset` in `(storyId, blockId)`
 * (matching `handleOpenLinkEditor`'s exact run expansion rule).
 */
export function findWordTextLinkSpanAt(
  session: TextDocSession,
  storyId: string,
  blockId: string,
  offset: number,
): {
  readonly href: string;
  readonly startOffset: number;
  readonly endOffset: number;
} | null {
  const delta = getParagraphDelta(session.ydoc, storyId, blockId);
  let pos = 0;
  let hitIndex = -1;
  const spans: Array<{
    readonly from: number;
    readonly to: number;
    readonly link: string;
  }> = [];

  for (const op of delta) {
    const len = typeof op.insert === "string" ? op.insert.length : 1;
    const opEnd = pos + len;
    if (typeof op.insert === "string") {
      const idx = spans.length;
      const link =
        typeof op.attributes?.link === "string" ? op.attributes.link : "";
      spans.push({ from: pos, to: opEnd, link });
      if (
        hitIndex === -1 &&
        link &&
        offset >= pos &&
        offset <= opEnd &&
        opEnd > pos
      ) {
        hitIndex = idx;
      }
    }
    pos = opEnd;
  }

  if (hitIndex === -1) return null;
  const hitLink = spans[hitIndex]!.link;
  const safeHref = trySanitizeWordUrl(hitLink);
  if (!safeHref) return null;

  let lo = hitIndex;
  while (
    lo > 0 &&
    spans[lo - 1]!.link === hitLink &&
    spans[lo - 1]!.to === spans[lo]!.from
  ) {
    lo -= 1;
  }
  let hi = hitIndex;
  while (
    hi + 1 < spans.length &&
    spans[hi + 1]!.link === hitLink &&
    spans[hi + 1]!.from === spans[hi]!.to
  ) {
    hi += 1;
  }

  return {
    href: safeHref,
    startOffset: spans[lo]!.from,
    endOffset: spans[hi]!.to,
  };
}

/**
 * Remove hyperlink metadata (`link`, `linkTooltip`, `linkHistory`) across the
 * contiguous link span at `(storyId, blockId, offset)`, honoring content
 * control editability locks.
 */
export function removeWordTextLink(
  session: TextDocSession,
  storyId: string,
  blockId: string,
  offset: number,
): boolean {
  if (session.readonly) return false;
  const span = findWordTextLinkSpanAt(session, storyId, blockId, offset);
  if (!span || span.endOffset <= span.startOffset) return false;
  const check = checkControlRangeEditability(
    session.ydoc,
    storyId,
    blockId,
    span.startOffset,
    blockId,
    span.endOffset,
    "insert",
  );
  if (!check.allowed) return false;
  session.transactLocal(() => {
    session.formatRange(
      storyId,
      blockId,
      span.startOffset,
      span.endOffset - span.startOffset,
      {
        link: null,
        linkTooltip: null,
        linkHistory: null,
      },
    );
  });
  return true;
}

/**
 * Restore DOM focus to the active `TextDocStoryEditor` inside `container` and
 * re-assert `session.selection` when focus returns from an external `<Input>`
 * overlay so the browser never resets the caret to offset 0.
 */
export function restoreWordStoryFocus(
  container: HTMLElement | null,
  session: TextDocSession | null,
  activeStoryId: string,
): void {
  if (!container) return;
  const storyId = activeStoryId || BODY_STORY_ID;
  const escapeAttr = (value: string) =>
    typeof CSS !== "undefined" && typeof CSS.escape === "function"
      ? CSS.escape(value)
      : value.replaceAll('"', '\\"');
  const escapedStory = escapeAttr(storyId);

  const savedSel = session?.selection ?? null;

  // Preserve non-text object and multi-cell table selections by focusing their
  // dedicated non-contentEditable containers instead of the enclosing story root,
  // which would otherwise synthesize a collapsed text caret and overwrite selection.
  if (savedSel?.kind === "object") {
    const objEl = container.querySelector<HTMLElement>(
      `[data-word-obj-id="${escapeAttr(savedSel.objId)}"]`,
    );
    if (objEl) {
      if (
        typeof document === "undefined" ||
        !document.activeElement ||
        !objEl.contains(document.activeElement)
      ) {
        objEl.focus({ preventScroll: true });
      }
      return;
    }
  } else if (savedSel?.kind === "tableCells") {
    const tableEl = container.querySelector<HTMLElement>(
      `[data-word-table-block-id="${escapeAttr(savedSel.tableBlockId)}"]`,
    );
    if (tableEl) {
      if (
        typeof document === "undefined" ||
        !document.activeElement ||
        !tableEl.contains(document.activeElement)
      ) {
        tableEl.focus({ preventScroll: true });
      }
      return;
    }
  }

  let target: HTMLElement | null = null;

  if (savedSel && savedSel.storyId === storyId) {
    const focusBlockId =
      savedSel.kind === "text"
        ? savedSel.focus.blockId
        : savedSel.kind === "object"
          ? savedSel.blockId
          : savedSel.tableBlockId;
    const blockEl = container.querySelector<HTMLElement>(
      `[data-word-block-id="${escapeAttr(focusBlockId)}"]`,
    );
    const owningRoot = blockEl?.closest<HTMLElement>("[data-word-story-root]");
    if (
      owningRoot &&
      owningRoot.getAttribute("data-word-story-root") === storyId &&
      owningRoot.getAttribute("data-word-story-active") === "true"
    ) {
      target = owningRoot;
    }
  }

  if (!target) {
    target =
      container.querySelector<HTMLElement>(
        `[data-word-story-root="${escapedStory}"][data-word-story-active="true"]`,
      ) ??
      container.querySelector<HTMLElement>(
        `[data-word-story-root="${escapedStory}"]`,
      ) ??
      container.querySelector<HTMLElement>(
        '[data-word-story-root][data-word-story-active="true"]',
      );
  }

  if (!target) return;
  if (
    typeof document !== "undefined" &&
    document.activeElement &&
    target.contains(document.activeElement)
  ) {
    return;
  }

  target.focus({ preventScroll: true });

  if (session && savedSel?.kind === "text" && savedSel.storyId === storyId) {
    session.setSelection(savedSel);
  }
}
