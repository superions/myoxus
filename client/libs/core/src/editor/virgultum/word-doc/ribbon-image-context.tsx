// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocSession } from "@virgultum/content/word-doc";

export interface WordDocImageContextRibbonProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onOpenLinkEditor?: (anchorEl: HTMLElement | null) => void;
}

/**
 * Pre-wired contextual Picture / Image Ribbon tab stub for `WD-07a-2`.
 * Replaced in `WD-08b-2` with wrapping, sizing, alt-text, and reset controls.
 */
export function WordDocImageContextRibbon(
  _props: WordDocImageContextRibbonProps,
) {
  return null;
}
