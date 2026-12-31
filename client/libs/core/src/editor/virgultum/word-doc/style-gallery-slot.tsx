// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocStyleGallerySlotProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly onOpenStylesInspector?: () => void;
}

/**
 * Pre-wired Home -> Styles Gallery slot stub for `WD-07a-2`.
 * Replaced in `WD-07b` with live Quick Style Gallery cards & inspector trigger.
 */
export function WordDocStyleGallerySlot(_props: WordDocStyleGallerySlotProps) {
  return null;
}
