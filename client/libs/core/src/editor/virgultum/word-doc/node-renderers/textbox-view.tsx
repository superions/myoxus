// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { extractStoryText } from "@virgultum/content/word-doc";

import type { WordDocInlineObjectViewProps } from "./index";

/**
 * Pre-wired textbox / shape story renderer stub for `WD-06b`.
 * Replaced in `WD-09c` with nested editable textbox stories & geometry controls.
 */
export function WordDocTextboxView({
  session,
  objId,
  objectData,
  selected,
  onSelectObject,
}: WordDocInlineObjectViewProps) {
  const t = useI18n();
  const nestedStoryId =
    typeof objectData.storyId === "string" ? objectData.storyId : null;
  const preview = nestedStoryId
    ? extractStoryText(session.ydoc, nestedStoryId, "final").trim()
    : "";

  return (
    <span
      className="word-doc-inline-chip"
      contentEditable={false}
      data-word-obj-id={objId}
      data-word-obj-type="shape"
      data-selected={selected ? "true" : undefined}
      onClick={(event) => {
        event.stopPropagation();
        onSelectObject?.(objId);
      }}
    >
      {preview || t["com.myoxus.word-doc.object.textbox"]()}
    </span>
  );
}
