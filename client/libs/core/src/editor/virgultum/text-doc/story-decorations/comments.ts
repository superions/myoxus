// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  listOrderedStoryBlocks,
  type TextDocSession,
} from "@virgultum/content/text-doc";

import {
  getTextDocCommentHighlightState,
  listWordCommentAnchorRanges,
  subscribeTextDocCommentHighlightState,
  type TextDocCommentHighlightState,
} from "../comment-anchor-bridge";

const WORD_COMMENT_ANCHOR_HIGHLIGHT = "word-comment-anchor";
const WORD_COMMENT_ACTIVE_HIGHLIGHT = "word-comment-anchor-active";

export interface TextDocCommentDecorationContext {
  readonly storyId: string;
  readonly rootElement: HTMLElement;
  readonly session: TextDocSession;
  readonly showComments?: boolean;
  readonly resolveTextRange: (
    blockId: string,
    startOffset: number,
    endOffset: number,
  ) => Range | null;
}

interface HighlightRegistryLike {
  set(name: string, highlight: unknown): void;
  delete(name: string): void;
}

interface StoryCommentHighlights {
  readonly normal: readonly Range[];
  readonly active: readonly Range[];
}

function getCssHighlights(): HighlightRegistryLike | null {
  if (typeof CSS === "undefined") return null;
  const candidate = (CSS as unknown as { highlights?: HighlightRegistryLike })
    .highlights;
  if (
    !candidate ||
    typeof candidate.set !== "function" ||
    typeof candidate.delete !== "function"
  ) {
    return null;
  }
  if (typeof (globalThis as { Highlight?: unknown }).Highlight !== "function") {
    return null;
  }
  return candidate;
}

/**
 * Coordinates global `CSS.highlights` (`word-comment-anchor`,
 * `word-comment-anchor-active`) across all mounted `TextDocStoryEditor`s
 * (multi-section body sheets, headers/footers, table cells, footnotes,
 * endnotes, textboxes, and Split View panes).
 */
export class TextDocCommentHighlightRegistry {
  private readonly entries = new Map<symbol, StoryCommentHighlights>();

  set(instanceId: symbol, entry: StoryCommentHighlights): void {
    this.entries.set(instanceId, entry);
    this.flush();
  }

  delete(instanceId: symbol): void {
    if (!this.entries.delete(instanceId)) return;
    this.flush();
  }

  get instanceCount(): number {
    return this.entries.size;
  }

  private flush(): void {
    const registry = getCssHighlights();
    if (!registry) return;
    const HighlightCtor = (
      globalThis as unknown as {
        Highlight: new (...ranges: Range[]) => unknown;
      }
    ).Highlight;

    const allNormal: Range[] = [];
    const allActive: Range[] = [];
    for (const entry of this.entries.values()) {
      for (const range of entry.normal) allNormal.push(range);
      for (const range of entry.active) allActive.push(range);
    }

    if (allNormal.length > 0) {
      registry.set(
        WORD_COMMENT_ANCHOR_HIGHLIGHT,
        new HighlightCtor(...allNormal),
      );
    } else {
      registry.delete(WORD_COMMENT_ANCHOR_HIGHLIGHT);
    }

    if (allActive.length > 0) {
      registry.set(
        WORD_COMMENT_ACTIVE_HIGHLIGHT,
        new HighlightCtor(...allActive),
      );
    } else {
      registry.delete(WORD_COMMENT_ACTIVE_HIGHLIGHT);
    }
  }
}

export const textDocCommentHighlightRegistry =
  new TextDocCommentHighlightRegistry();

/**
 * Project live Word comment anchor ranges (`commentStart`..`commentEnd` whose
 * `textDocDurableId` matches a live Postgres comment thread) onto `CSS.highlights`
 * (`word-comment-anchor` & `word-comment-anchor-active`) without mutating
 * paragraph DOM nodes (`WD-10c`).
 */
export function applyCommentStoryDecorations(
  ctx: TextDocCommentDecorationContext,
): () => void {
  const instanceId = Symbol(`text-doc-comments:${ctx.storyId}`);
  let activeState: TextDocCommentHighlightState | null = null;
  let unsubState: (() => void) | null = null;
  let paintScheduled = false;
  let disposed = false;

  const paint = (state: TextDocCommentHighlightState | null): void => {
    if (disposed) return;
    if (ctx.showComments === false || !state || !ctx.rootElement.isConnected) {
      textDocCommentHighlightRegistry.delete(instanceId);
      return;
    }

    const comments = state.comments$.value;
    const highlightedId = state.highlightedId$.value;
    if (comments.length === 0) {
      textDocCommentHighlightRegistry.delete(instanceId);
      return;
    }

    const activeDurableIds = new Set<string>();
    const visibleDurableIds = new Set<string>();
    for (const comment of comments) {
      const durableId = comment.textDocDurableId?.trim();
      if (!durableId) continue;
      if (comment.id === highlightedId) {
        activeDurableIds.add(durableId);
        visibleDurableIds.add(durableId);
      } else if (!comment.resolved) {
        visibleDurableIds.add(durableId);
      }
    }

    if (visibleDurableIds.size === 0) {
      textDocCommentHighlightRegistry.delete(instanceId);
      return;
    }

    const anchors = listWordCommentAnchorRanges(ctx.session.ydoc, ctx.storyId);
    if (anchors.length === 0) {
      textDocCommentHighlightRegistry.delete(instanceId);
      return;
    }

    const orderedBlocks = listOrderedStoryBlocks(ctx.session.ydoc, ctx.storyId);
    const blockIdxById = new Map<string, number>();
    orderedBlocks.forEach((b, idx) => blockIdxById.set(b.blockId, idx));

    const normalRanges: Range[] = [];
    const activeRanges: Range[] = [];

    for (const anchor of anchors) {
      if (!visibleDurableIds.has(anchor.textDocDurableId)) continue;
      const sIdx = blockIdxById.get(anchor.startBlockId);
      const eIdx = blockIdxById.get(anchor.endBlockId);
      if (sIdx === undefined || eIdx === undefined || eIdx < sIdx) continue;

      const isActive = activeDurableIds.has(anchor.textDocDurableId);
      const bucket = isActive ? activeRanges : normalRanges;

      for (let i = sIdx; i <= eIdx; i += 1) {
        const blk = orderedBlocks[i];
        if (!blk || blk.kind !== "para") continue;
        const from = i === sIdx ? anchor.startOffset + 1 : 0;
        const to = i === eIdx ? anchor.endOffset : blk.text.length;
        if (to <= from) continue;
        const range = ctx.resolveTextRange(blk.blockId, from, to);
        if (range && !range.collapsed) {
          bucket.push(range);
        }
      }
    }

    if (normalRanges.length === 0 && activeRanges.length === 0) {
      textDocCommentHighlightRegistry.delete(instanceId);
    } else {
      textDocCommentHighlightRegistry.set(instanceId, {
        normal: normalRanges,
        active: activeRanges,
      });
    }
  };

  const schedulePaint = (): void => {
    if (disposed || paintScheduled) return;
    paintScheduled = true;
    queueMicrotask(() => {
      paintScheduled = false;
      if (disposed) return;
      paint(activeState);
    });
  };

  const attach = (state: TextDocCommentHighlightState | null): void => {
    unsubState?.();
    unsubState = null;
    activeState = state;

    if (!state) {
      textDocCommentHighlightRegistry.delete(instanceId);
      return;
    }

    let initialized = false;
    const onStateChange = () => {
      if (!initialized) return;
      schedulePaint();
    };
    const subComments = state.comments$.subscribe(onStateChange);
    const subHighlight = state.highlightedId$.subscribe(onStateChange);
    initialized = true;
    paint(state);

    unsubState = () => {
      subComments.unsubscribe();
      subHighlight.unsubscribe();
    };
  };

  // Rely on `story-editor.tsx`'s post-commit `useEffect([docVersion, domEpoch])`
  // for Yjs/DOM updates (matching `story-decorations/find-replace.ts`) so ranges
  // are never resolved against stale pre-commit DOM nodes or missed on late
  // Yjs hydration.
  const unsubSession = subscribeTextDocCommentHighlightState(
    ctx.session,
    () => {
      if (disposed) return;
      attach(getTextDocCommentHighlightState(ctx.session));
    },
  );
  attach(getTextDocCommentHighlightState(ctx.session));

  return () => {
    disposed = true;
    activeState = null;
    unsubSession();
    unsubState?.();
    unsubState = null;
    textDocCommentHighlightRegistry.delete(instanceId);
  };
}
