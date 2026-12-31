// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";

import type { WordDocInlineObjectViewProps } from "./index";

/**
 * Pre-wired inline image renderer stub for `WD-06b`.
 * Replaced in `WD-08b-2` with workspace-blob backed image rendering & resize UI.
 */
export function WordDocImageView({
  objId,
  objectData,
  selected,
  onSelectObject,
}: WordDocInlineObjectViewProps) {
  const t = useI18n();
  const alt =
    typeof objectData.alt === "string" && objectData.alt.trim().length > 0
      ? objectData.alt.trim()
      : typeof objectData.name === "string" && objectData.name.trim().length > 0
        ? objectData.name.trim()
        : t["com.myoxus.word-doc.object.image"]();

  return (
    <span
      className="word-doc-inline-chip"
      contentEditable={false}
      data-word-obj-id={objId}
      data-word-obj-type="image"
      data-selected={selected ? "true" : undefined}
      onClick={(event) => {
        event.stopPropagation();
        onSelectObject?.(objId);
      }}
    >
      {alt}
    </span>
  );
}
