// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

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

/**
 * Pre-wired Find & Replace CSS Custom Highlight decoration stub for `WD-06b`.
 * Replaced in `WD-07d` to project `word-find-match` / `word-find-active` ranges
 * without mutating paragraph DOM nodes.
 */
export function applyFindReplaceStoryDecorations(
  _ctx: WordDocFindDecorationContext,
): () => void {
  return () => {};
}
