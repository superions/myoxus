// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocTableContextRibbonProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
}

/**
 * Pre-wired contextual Table Ribbon tab stub for `WD-07a-2`.
 * Replaced in `WD-08a-2` with row/column, merge/split, shading & border controls.
 */
export function WordDocTableContextRibbon(
  _props: WordDocTableContextRibbonProps,
) {
  return null;
}
