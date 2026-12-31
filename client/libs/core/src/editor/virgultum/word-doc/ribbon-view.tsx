// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocViewRibbonProps {
  readonly session: WordDocSession;
  readonly viewMode: "edit" | "print";
  readonly onViewModeChange?: (next: "edit" | "print") => void;
  readonly showRuler: boolean;
  readonly onToggleRuler?: () => void;
  readonly showPageGuides: boolean;
  readonly onTogglePageGuides?: () => void;
  readonly showFormattingMarks: boolean;
  readonly onToggleFormattingMarks?: () => void;
  readonly showComments?: boolean;
  readonly onToggleShowComments?: (next: boolean) => void;
  readonly onOpenFindReplaceSidecard?: () => void;
  readonly onPrint?: () => void;
}

/**
 * Pre-wired View Ribbon tab panel stub for `WD-07a-2`.
 * Replaced in `WD-12` with Edit ↔ Print Preview switch, Ruler/Guides,
 * Show Comments, and WordCraft Print controls.
 */
export function WordDocViewRibbon(_props: WordDocViewRibbonProps) {
  return null;
}
