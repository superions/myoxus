// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  WordDocMarkupViewMode,
  WordDocProtectedFlags,
} from "@myoxus/core/modules/word-doc/api";
import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocReviewRibbonProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly onMarkupModeChange?: (next: WordDocMarkupViewMode) => void;
  readonly showComments?: boolean;
  readonly onToggleShowComments?: (next: boolean) => void;
  readonly protectedFlags?: WordDocProtectedFlags | null;
  readonly onOpenCommentsSidecard?: () => void;
  readonly onOpenReviewSidecard?: () => void;
  readonly onOpenFindReplaceSidecard?: () => void;
}

/**
 * Pre-wired Review Ribbon tab panel stub for `WD-07a-2`.
 * Replaced in `WD-10c` / `WD-11b` with Comments, Track Changes, Markup View,
 * and Accept/Reject revision controls.
 */
export function WordDocReviewRibbon(_props: WordDocReviewRibbonProps) {
  return null;
}
