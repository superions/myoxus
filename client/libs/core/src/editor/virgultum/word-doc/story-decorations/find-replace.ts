// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

import type { WordDocFindReplaceController } from "../find-replace-controller";

const WORD_FIND_MATCH_HIGHLIGHT = "word-find-match";
const WORD_FIND_ACTIVE_HIGHLIGHT = "word-find-active";

export interface WordDocFindDecorationContext {
  readonly storyId: string;
  readonly rootElement: HTMLElement;
  readonly session: WordDocSession;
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

interface StoryFindHighlights {
  readonly matches: readonly Range[];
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
 * Coordinates global `CSS.highlights` (`word-find-match`, `word-find-active`)
 * across every mounted `WordDocStoryEditor` instance (multi-section body
 * sheets, headers, footers, table cells, footnotes, endnotes, textboxes, and
 * Split View panes) so no story editor overwrites another's match ranges.
 */
export class WordDocFindHighlightRegistry {
  private readonly entries = new Map<symbol, StoryFindHighlights>();

  set(instanceId: symbol, entry: StoryFindHighlights): void {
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

    const allMatches: Range[] = [];
    const allActive: Range[] = [];
    for (const entry of this.entries.values()) {
      for (const range of entry.matches) {
        allMatches.push(range);
      }
      for (const range of entry.active) {
        allActive.push(range);
      }
    }

    if (allMatches.length > 0) {
      registry.set(WORD_FIND_MATCH_HIGHLIGHT, new HighlightCtor(...allMatches));
    } else {
      registry.delete(WORD_FIND_MATCH_HIGHLIGHT);
    }

    if (allActive.length > 0) {
      registry.set(WORD_FIND_ACTIVE_HIGHLIGHT, new HighlightCtor(...allActive));
    } else {
      registry.delete(WORD_FIND_ACTIVE_HIGHLIGHT);
    }
  }
}

export const wordDocFindHighlightRegistry = new WordDocFindHighlightRegistry();

const controllersBySession = new WeakMap<
  WordDocSession,
  WordDocFindReplaceController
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
 * Bind a pane-scoped `WordDocFindReplaceController` to its `WordDocSession`
 * so mounted `WordDocStoryEditor`s project `word-find-match` / `word-find-active`
 * CSS Custom Highlights without coupling `story-editor.tsx` to sidecard state.
 */
export function registerWordDocFindController(
  session: WordDocSession,
  controller: WordDocFindReplaceController,
): () => void {
  controllersBySession.set(session, controller);
  notifySessionListeners(session);
  return () => {
    if (controllersBySession.get(session) === controller) {
      controllersBySession.delete(session);
      notifySessionListeners(session);
    }
  };
}

export function getWordDocFindController(
  session: WordDocSession,
): WordDocFindReplaceController | null {
  return controllersBySession.get(session) ?? null;
}

function subscribeSessionController(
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

/**
 * Project live Find & Replace ranges for a single mounted `WordDocStoryEditor`
 * onto `CSS.highlights` (`word-find-match` & `word-find-active`) without
 * mutating paragraph DOM nodes (`WD-07d`).
 */
export function applyFindReplaceStoryDecorations(
  ctx: WordDocFindDecorationContext,
): () => void {
  const instanceId = Symbol(`word-doc-find:${ctx.storyId}`);
  let unsubController: (() => void) | null = null;
  let activeController: WordDocFindReplaceController | null = null;
  let paintScheduled = false;
  let disposed = false;

  const paint = (controller: WordDocFindReplaceController | null): void => {
    if (disposed) return;
    if (
      !controller ||
      !controller.active$.value ||
      !ctx.rootElement.isConnected
    ) {
      wordDocFindHighlightRegistry.delete(instanceId);
      return;
    }

    const matches = controller.matches$.value;
    const activeIndex = controller.activeIndex$.value;
    if (matches.length === 0) {
      wordDocFindHighlightRegistry.delete(instanceId);
      return;
    }

    const matchRanges: Range[] = [];
    const activeRanges: Range[] = [];
    // Multi-section body stories mount one editor per section; cache absent
    // block IDs per pass to avoid redundant DOM queries across foreign sections.
    const missingBlocks = new Set<string>();

    for (let i = 0; i < matches.length; i += 1) {
      const match = matches[i]!;
      const loc = controller.resolveMatchLocation(match);
      if (!loc || loc.storyId !== ctx.storyId) continue;
      if (missingBlocks.has(loc.blockId)) continue;

      const range = ctx.resolveTextRange(loc.blockId, loc.start, loc.end);
      if (!range) {
        missingBlocks.add(loc.blockId);
        continue;
      }
      if (range.collapsed) continue;

      if (i === activeIndex) {
        activeRanges.push(range);
      } else {
        matchRanges.push(range);
      }
    }

    if (matchRanges.length === 0 && activeRanges.length === 0) {
      wordDocFindHighlightRegistry.delete(instanceId);
    } else {
      wordDocFindHighlightRegistry.set(instanceId, {
        matches: matchRanges,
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
      paint(activeController);
    });
  };

  const attach = (controller: WordDocFindReplaceController | null): void => {
    unsubController?.();
    unsubController = null;
    activeController = controller;

    if (!controller) {
      wordDocFindHighlightRegistry.delete(instanceId);
      return;
    }

    let initialized = false;
    const onStateChange = () => {
      if (!initialized) return;
      schedulePaint();
    };
    const subActive = controller.active$.subscribe(onStateChange);
    const subMatches = controller.matches$.subscribe(onStateChange);
    const subIndex = controller.activeIndex$.subscribe(onStateChange);
    initialized = true;
    paint(controller);

    unsubController = () => {
      subActive.unsubscribe();
      subMatches.unsubscribe();
      subIndex.unsubscribe();
    };
  };

  const unsubSession = subscribeSessionController(ctx.session, () => {
    if (disposed) return;
    attach(getWordDocFindController(ctx.session));
  });
  attach(getWordDocFindController(ctx.session));

  return () => {
    disposed = true;
    activeController = null;
    unsubSession();
    unsubController?.();
    unsubController = null;
    wordDocFindHighlightRegistry.delete(instanceId);
  };
}
