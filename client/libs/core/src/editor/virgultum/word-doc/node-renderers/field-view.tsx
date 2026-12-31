// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";

import type { WordDocInlineObjectViewProps } from "./index";

/**
 * Pre-wired field / TOC / bookmark renderer stub for `WD-06b`.
 * Replaced in `WD-09b-2` with interactive field evaluation, TOC, and bookmark controls.
 */
export function WordDocFieldView({
  objId,
  objectData,
  selected,
  onSelectObject,
}: WordDocInlineObjectViewProps) {
  const t = useI18n();
  if (
    objectData.type === "bookmarkStart" ||
    objectData.type === "bookmarkEnd" ||
    objectData.type === "fieldStart" ||
    objectData.type === "fieldEnd"
  ) {
    return (
      <span
        className="word-doc-inline-marker"
        contentEditable={false}
        data-word-obj-id={objId}
        data-word-obj-type={objectData.type}
      />
    );
  }

  const cached =
    typeof objectData.result === "string" && objectData.result.length > 0
      ? objectData.result
      : typeof objectData.instruction === "string" &&
          objectData.instruction.trim().length > 0
        ? objectData.instruction.trim()
        : t["com.myoxus.word-doc.object.field"]();

  return (
    <span
      className="word-doc-inline-field"
      contentEditable={false}
      data-word-obj-id={objId}
      data-word-obj-type={objectData.type}
      data-selected={selected ? "true" : undefined}
      onClick={(event) => {
        event.stopPropagation();
        onSelectObject?.(objId);
      }}
    >
      {cached}
    </span>
  );
}
