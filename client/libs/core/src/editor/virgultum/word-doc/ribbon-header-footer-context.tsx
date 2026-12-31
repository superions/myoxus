// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

import type { WordDocActiveHeaderFooterBand } from "./section-sheet";

export interface WordDocHeaderFooterContextRibbonProps {
  readonly session: WordDocSession;
  readonly activeBand: WordDocActiveHeaderFooterBand | null;
  readonly readonly: boolean;
  readonly onActivateBand?: (
    band: WordDocActiveHeaderFooterBand,
    storyId?: string,
  ) => void;
  readonly onCloseHeaderFooter?: () => void;
}

/**
 * Pre-wired contextual Header & Footer Ribbon tab stub for `WD-07a-2`.
 * Replaced in `WD-09a` with Link to Previous, Different First/Odd-Even, and Page Number controls.
 */
export function WordDocHeaderFooterContextRibbon(
  _props: WordDocHeaderFooterContextRibbonProps,
) {
  return null;
}
