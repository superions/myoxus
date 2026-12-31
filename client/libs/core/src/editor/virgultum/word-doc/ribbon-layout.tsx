// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocLayoutRibbonProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly activeSectionIndex: number;
  readonly readonly: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
}

/**
 * Pre-wired Layout Ribbon tab panel stub for `WD-07a-2`.
 * Replaced in `WD-07c` with Page Setup, Margins, Orientation, Columns, Section Breaks,
 * Page Borders, Page Color, and Watermark controls.
 */
export function WordDocLayoutRibbon(_props: WordDocLayoutRibbonProps) {
  return null;
}
