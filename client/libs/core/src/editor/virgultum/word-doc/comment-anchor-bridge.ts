// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  DocComment,
  WordDocCommentAnchor,
} from "@myoxus/core/modules/comment/types";
import type { LiveData } from "@myoxus/infra";
import {
  BODY_STORY_ID,
  clampUtf16Offset,
  getParagraphYText,
  getWordDocObjects,
  getWordDocStories,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  resolveParagraphRelPos,
  toPlainObject,
  type WordDocParaBlock,
  type WordDocSession,
  type WordDocTextDeltaOp,
} from "@virgultum/content/word-doc";
import { readTableSnapshot } from "@virgultum/content/word-doc/table-ops";
import type * as Y from "yjs";

import { findLiveEmbedOffset } from "./node-renderers/image-view";
import { readSelectedQuoteInDeltaSpace } from "./selection-ops";

const MAX_COMMENT_QUOTE_LEN = 400;

export interface WordDocCommentAnchorRange {
  readonly wordDurableId: string;
  readonly storyId: string;
  readonly startBlockId: string;
  readonly startOffset: number;
  readonly endBlockId: string;
  readonly endOffset: number;
}

export interface WordDocCommentHighlightState {
  readonly comments$: Pick<LiveData<DocComment[]>, "value" | "subscribe">;
  readonly highlightedId$: Pick<LiveData<string | null>, "value" | "subscribe">;
}

const highlightStateBySession = new WeakMap<
  WordDocSession,
  WordDocCommentHighlightState
>();
const sessionListeners = new WeakMap<WordDocSession, Set<() => void>>();

function notifySessionListeners(session: WordDocSession): void {
  const listeners = sessionListeners.get(session);
  if (!listeners) return;
  for (const listener of Array.from(listeners)) {
    listener();
  }
}

/**
 * Bind live Postgres comment thread state (`comments$`, `commentHighlighted$`)
 * to a `WordDocSession` so all mounted `WordDocStoryEditor`s project
 * `word-comment-anchor` / `word-comment-anchor-active` CSS Custom Highlights.
 */
export function registerWordDocCommentHighlightState(
  session: WordDocSession,
  state: WordDocCommentHighlightState,
): () => void {
  highlightStateBySession.set(session, state);
  notifySessionListeners(session);
  return () => {
    if (highlightStateBySession.get(session) === state) {
      highlightStateBySession.delete(session);
      notifySessionListeners(session);
    }
  };
}

export function getWordDocCommentHighlightState(
  session: WordDocSession,
): WordDocCommentHighlightState | null {
  return highlightStateBySession.get(session) ?? null;
}

export function subscribeWordDocCommentHighlightState(
  session: WordDocSession,
  listener: () => void,
): () => void {
  let set = sessionListeners.get(session);
  if (!set) {
    set = new Set();
    sessionListeners.set(session, set);
  }
  set.add(listener);
  return () => {
    const current = sessionListeners.get(session);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) {
      sessionListeners.delete(session);
    }
  };
}

function capQuote(raw: string | undefined): string | undefined {
  if (!raw) return undefined;
  const cleaned = raw.replace(/\s+/g, " ").trim();
  if (!cleaned) return undefined;
  return cleaned.length > MAX_COMMENT_QUOTE_LEN
    ? cleaned.slice(0, MAX_COMMENT_QUOTE_LEN)
    : cleaned;
}

function extractPlainTextSlice(
  ytext: Y.Text,
  from: number,
  to: number,
): string {
  if (to <= from) return "";
  let out = "";
  let cursor = 0;
  for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
    if (typeof op.insert === "string") {
      const end = cursor + op.insert.length;
      const sliceStart = Math.max(from, cursor);
      const sliceEnd = Math.min(to, end);
      if (sliceEnd > sliceStart) {
        out += op.insert.slice(sliceStart - cursor, sliceEnd - cursor);
      }
      cursor = end;
    } else {
      cursor += 1;
    }
  }
  return out;
}

/**
 * Extract single-paragraph UTF-16 anchor coordinates accepted by
 * `createWordDocComment` (`comments.rs::validate_and_build_comment_anchor_delta`)
 * from the active `WordDocSession` selection, falling back cleanly to the start
 * of the first body paragraph when no selection is active.
 */
export function extractWordCommentAnchorFromSelection(
  session: WordDocSession,
  preferredQuote?: string,
): WordDocCommentAnchor | null {
  const sel = session.selection;

  if (sel && sel.kind === "text") {
    const ordered = normalizeTextSelectionOrder(session.ydoc, sel);
    const ytext = getParagraphYText(
      session.ydoc,
      sel.storyId,
      ordered.start.blockId,
    );
    if (ytext) {
      const resolvedStart =
        (ordered.start.relPos
          ? resolveParagraphRelPos(
              session.ydoc,
              sel.storyId,
              ordered.start.blockId,
              ordered.start.relPos,
            )
          : null) ?? ordered.start.offset;
      const resolvedEnd =
        ordered.start.blockId === ordered.end.blockId
          ? ((ordered.end.relPos
              ? resolveParagraphRelPos(
                  session.ydoc,
                  sel.storyId,
                  ordered.end.blockId,
                  ordered.end.relPos,
                )
              : null) ?? ordered.end.offset)
          : ytext.length;
      const startRelPos = clampUtf16Offset(ytext, resolvedStart);
      const endRelPos = Math.max(
        startRelPos,
        clampUtf16Offset(ytext, resolvedEnd),
      );
      const liveQuote =
        preferredQuote ||
        readSelectedQuoteInDeltaSpace(session, sel.storyId) ||
        extractPlainTextSlice(ytext, startRelPos, endRelPos);
      return {
        storyId: sel.storyId,
        paraId: ordered.start.blockId,
        startRelPos,
        endRelPos,
        quote: capQuote(liveQuote),
      };
    }
  }

  if (sel && sel.kind === "object") {
    const ytext = getParagraphYText(session.ydoc, sel.storyId, sel.blockId);
    if (ytext) {
      const live = findLiveEmbedOffset(
        session.ydoc,
        sel.storyId,
        sel.blockId,
        sel.objId,
        sel.offset,
      );
      const startRelPos = clampUtf16Offset(ytext, live.offset);
      const endRelPos = Math.min(ytext.length, startRelPos + 1);
      return {
        storyId: sel.storyId,
        paraId: sel.blockId,
        startRelPos,
        endRelPos,
        quote: capQuote(preferredQuote),
      };
    }
  }

  if (sel && sel.kind === "tableCells") {
    const snap = readTableSnapshot(session.ydoc, sel.storyId, sel.tableBlockId);
    let firstCellStoryId: string | undefined;
    if (snap) {
      const startColIdx = snap.gridCols.findIndex(
        (col) => col.colId === sel.startColId,
      );
      const rowCells = snap.cellsByRow.get(sel.startRowId) ?? [];
      const matchedCell =
        rowCells.find(
          (cell) =>
            cell.startColId === sel.startColId ||
            (startColIdx >= 0 &&
              startColIdx >= cell.startColIndex &&
              startColIdx <= cell.endColIndex),
        ) ??
        rowCells[0] ??
        snap.rows.flatMap((row) => snap.cellsByRow.get(row.rowId) ?? [])[0];
      firstCellStoryId = matchedCell?.storyId;
    }
    if (firstCellStoryId) {
      const cellPara = listOrderedStoryBlocks(
        session.ydoc,
        firstCellStoryId,
      ).find((b): b is WordDocParaBlock => b.kind === "para");
      if (cellPara) {
        const cellQuote =
          preferredQuote ||
          extractPlainTextSlice(cellPara.text, 0, cellPara.text.length);
        return {
          storyId: firstCellStoryId,
          paraId: cellPara.blockId,
          startRelPos: 0,
          endRelPos: cellPara.text.length,
          quote: capQuote(cellQuote),
        };
      }
    }
  }

  // Fallback: first paragraph of active story, body story, or any story
  // (covers table-only body documents where text lives inside cell stories).
  const candidateStoryIds: string[] = [];
  if (sel?.storyId) candidateStoryIds.push(sel.storyId);
  if (!candidateStoryIds.includes(BODY_STORY_ID)) {
    candidateStoryIds.push(BODY_STORY_ID);
  }
  const stories = getWordDocStories(session.ydoc);
  if (stories) {
    const extra: string[] = [];
    stories.forEach((_v, sid) => {
      if (!candidateStoryIds.includes(sid)) extra.push(sid);
    });
    extra.sort();
    candidateStoryIds.push(...extra);
  }

  for (const sid of candidateStoryIds) {
    const firstPara = listOrderedStoryBlocks(session.ydoc, sid).find(
      (b): b is WordDocParaBlock => b.kind === "para",
    );
    if (firstPara) {
      return {
        storyId: sid,
        paraId: firstPara.blockId,
        startRelPos: 0,
        endRelPos: 0,
        quote: capQuote(preferredQuote),
      };
    }
  }
  return null;
}

/**
 * Enumerate paired `commentStart`..`commentEnd` ranges inside a single story,
 * matching markers by `wordDurableId` (or `pairId` fallback).
 */
export function listWordCommentAnchorRanges(
  ydoc: Y.Doc,
  storyId: string,
): WordDocCommentAnchorRange[] {
  const objects = getWordDocObjects(ydoc);
  if (!objects) return [];

  interface OpenCommentMarker {
    readonly wordDurableId: string;
    readonly blockId: string;
    readonly offset: number;
  }

  const openByKey = new Map<string, OpenCommentMarker[]>();
  const out: WordDocCommentAnchorRange[] = [];

  for (const blk of listOrderedStoryBlocks(ydoc, storyId)) {
    if (blk.kind !== "para") continue;
    let offset = 0;
    for (const op of blk.text.toDelta() as WordDocTextDeltaOp[]) {
      if (typeof op.insert === "string") {
        offset += op.insert.length;
        continue;
      }
      if (
        op.insert &&
        typeof op.insert === "object" &&
        "objId" in op.insert &&
        typeof op.insert.objId === "string"
      ) {
        const plain = toPlainObject(objects.get(op.insert.objId));
        if (plain?.type === "commentStart" || plain?.type === "commentEnd") {
          const durableId =
            typeof plain.wordDurableId === "string" &&
            plain.wordDurableId.trim().length > 0
              ? plain.wordDurableId.trim()
              : "";
          const pairId =
            typeof plain.pairId === "string" && plain.pairId.trim().length > 0
              ? plain.pairId.trim()
              : "";
          const matchKey = durableId || pairId;
          if (matchKey) {
            if (plain.type === "commentStart") {
              const stack = openByKey.get(matchKey) ?? [];
              stack.push({
                wordDurableId: durableId || matchKey,
                blockId: blk.blockId,
                offset,
              });
              openByKey.set(matchKey, stack);
            } else {
              const start = openByKey.get(matchKey)?.pop();
              if (start) {
                out.push({
                  wordDurableId: start.wordDurableId,
                  storyId,
                  startBlockId: start.blockId,
                  startOffset: start.offset,
                  endBlockId: blk.blockId,
                  endOffset: offset,
                });
              }
            }
          }
        }
      }
      offset += 1;
    }
  }

  return out;
}

/**
 * Locate a comment's paired Yjs anchor range across all stories of a Word doc.
 */
export function findWordCommentAnchorAcrossStories(
  ydoc: Y.Doc,
  wordDurableId: string,
): WordDocCommentAnchorRange | null {
  const needle = wordDurableId.trim();
  if (!needle) return null;
  const stories = getWordDocStories(ydoc);
  if (!stories) return null;

  const storyIds: string[] = [];
  stories.forEach((_v, k) => storyIds.push(k));
  storyIds.sort((a, b) =>
    a === BODY_STORY_ID ? -1 : b === BODY_STORY_ID ? 1 : a.localeCompare(b),
  );

  for (const sid of storyIds) {
    const match = listWordCommentAnchorRanges(ydoc, sid).find(
      (r) => r.wordDurableId === needle,
    );
    if (match) return match;
  }
  return null;
}

function escapeCssAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(value);
  }
  return value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
}

/**
 * Scroll the Word canvas smoothly to the paragraph hosting a comment thread's
 * durable anchor (`wordDurableId`), preferring the active story root when a
 * header/footer is linked across sections.
 */
export function scrollToWordCommentAnchor(
  container: HTMLElement | null,
  session: WordDocSession,
  thread: DocComment,
): boolean {
  if (!container || !thread.wordDurableId) return false;
  const anchor = findWordCommentAnchorAcrossStories(
    session.ydoc,
    thread.wordDurableId,
  );
  if (!anchor) return false;

  const escapedStory = escapeCssAttr(anchor.storyId);
  const escapedBlock = escapeCssAttr(anchor.startBlockId);
  const storyRoots = container.querySelectorAll<HTMLElement>(
    `[data-word-story-root="${escapedStory}"]`,
  );

  let targetPara: HTMLElement | null = null;
  for (const storyRoot of storyRoots) {
    const candidates = storyRoot.querySelectorAll<HTMLElement>(
      `[data-word-block-kind="para"][data-word-block-id="${escapedBlock}"]`,
    );
    for (const paraEl of candidates) {
      if (paraEl.closest("[data-word-story-root]") === storyRoot) {
        if (
          storyRoot.dataset.wordStoryActive === "true" ||
          storyRoot.isContentEditable
        ) {
          targetPara = paraEl;
          break;
        }
        if (!targetPara) {
          targetPara = paraEl;
        }
      }
    }
    if (targetPara && storyRoot.dataset.wordStoryActive === "true") break;
  }

  if (!targetPara) return false;
  targetPara.scrollIntoView({
    behavior: "smooth",
    block: "center",
    inline: "nearest",
  });
  return true;
}
