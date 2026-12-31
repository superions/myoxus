// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocInlineObjectViewProps } from "./index";

/**
 * Pre-wired preserved graphic / DrawingML / OLE / opaque object stub for `WD-06b`.
 * Replaced in `WD-08b-2` with preview-backed preserved graphic cards.
 */
export function WordDocPreservedGraphicView({
  objId,
  objectData,
  selected,
  onSelectObject,
}: WordDocInlineObjectViewProps) {
  const label =
    typeof objectData.text === "string" && objectData.text.trim().length > 0
      ? objectData.text.trim()
      : typeof objectData.name === "string" && objectData.name.trim().length > 0
        ? objectData.name.trim()
        : objectData.type;

  return (
    <span
      className="word-doc-inline-chip"
      contentEditable={false}
      data-word-obj-id={objId}
      data-word-obj-type={objectData.type}
      data-selected={selected ? "true" : undefined}
      onClick={(event) => {
        event.stopPropagation();
        onSelectObject?.(objId);
      }}
    >
      {label}
    </span>
  );
}
