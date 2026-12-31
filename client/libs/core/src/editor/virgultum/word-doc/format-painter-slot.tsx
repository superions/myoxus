// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocFormatPainterSlotProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
}

/**
 * Pre-wired Home -> Clipboard Format Painter slot stub for `WD-07a-2`.
 * Replaced in `WD-07b` with one-shot & sticky Format Painter controls.
 */
export function WordDocFormatPainterSlot(
  _props: WordDocFormatPainterSlotProps,
) {
  return null;
}
