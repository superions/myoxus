// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocCommentDecorationContext {
  readonly storyId: string;
  readonly rootElement: HTMLElement;
  readonly session: WordDocSession;
  readonly showComments?: boolean;
  readonly resolveTextRange: (
    blockId: string,
    startOffset: number,
    endOffset: number,
  ) => Range | null;
}

/**
 * Pre-wired Comment Anchor CSS Custom Highlight decoration stub for `WD-06b`.
 * Replaced in `WD-10c` to project `word-comment-anchor` ranges cleanly.
 */
export function applyCommentStoryDecorations(
  _ctx: WordDocCommentDecorationContext,
): () => void {
  return () => {};
}
