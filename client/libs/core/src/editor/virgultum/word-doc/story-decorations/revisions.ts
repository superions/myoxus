// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocMarkupViewMode } from "@myoxus/core/modules/word-doc/api";
import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocRevisionDecorationContext {
  readonly storyId: string;
  readonly rootElement: HTMLElement;
  readonly session: WordDocSession;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly resolveTextRange: (
    blockId: string,
    startOffset: number,
    endOffset: number,
  ) => Range | null;
}

/**
 * Pre-wired Track Changes CSS Custom Highlight decoration stub for `WD-06b`.
 * Replaced in `WD-11b` to project `word-rev-ins` and `word-rev-del` ranges
 * across all four markup view modes cleanly.
 */
export function applyRevisionStoryDecorations(
  _ctx: WordDocRevisionDecorationContext,
): () => void {
  return () => {};
}
