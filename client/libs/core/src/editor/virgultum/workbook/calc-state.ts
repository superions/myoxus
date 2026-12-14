// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import { addressName, type Rectangle } from "@virgultum/content/workbook";

export function rangeLabel(a: Rectangle) {
  const start = addressName(a);
  return a.rows === 1 && a.columns === 1
    ? start
    : start +
        ":" +
        addressName({
          row: a.row + a.rows - 1,
          column: a.column + a.columns - 1,
        });
}

const pendingFocusBlocks = new Set<string>();

/** Mark a newly created Calc Table block so its first cell receives focus once mounted. */
export function requestCalcTableFocus(blockId: string) {
  pendingFocusBlocks.add(blockId);
}

export function hasCalcTableFocus(blockId: string) {
  return pendingFocusBlocks.has(blockId);
}

export function consumeCalcTableFocus(blockId: string) {
  return pendingFocusBlocks.delete(blockId);
}

type ReturnPosition = { blockId: string; scrollTop: number };
const returnPositions = new Map<string, ReturnPosition>();

/** Remember Page scroll offset before navigating to the full workbook so returning restores it. */
export function savePageReturnPosition(
  pageId: string,
  blockId: string,
  scrollTop: number,
) {
  returnPositions.set(pageId, { blockId, scrollTop });
}

export function consumePageReturnPosition(
  pageId: string,
  blockId: string,
): number | undefined {
  const saved = returnPositions.get(pageId);
  if (!saved || saved.blockId !== blockId) return undefined;
  returnPositions.delete(pageId);
  return saved.scrollTop;
}
