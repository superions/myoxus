// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { listWordNotes } from "@virgultum/content/word-doc/notes-ops";

import type { WordDocInlineObjectViewProps } from "./index";

/**
 * Pre-wired footnote / endnote reference renderer for `WD-06b`.
 * Enhanced in `WD-09a` with full note authoring & context controls.
 */
export function WordDocNoteRefView({
  session,
  objId,
  objectData,
  selected,
  onSelectObject,
  onNavigateNote,
}: WordDocInlineObjectViewProps) {
  const custom =
    typeof objectData.custom === "string" && objectData.custom.trim().length > 0
      ? objectData.custom.trim()
      : null;
  const noteStoryId =
    typeof objectData.storyId === "string" ? objectData.storyId : null;
  const entry = noteStoryId
    ? listWordNotes(session.ydoc).find(
        (item) => item.objId === objId || item.storyId === noteStoryId,
      )
    : undefined;
  const display = custom ?? entry?.displayNumber ?? "*";

  return (
    <sup
      className="word-doc-note-ref"
      contentEditable={false}
      data-word-obj-id={objId}
      data-word-obj-type="noteRef"
      data-selected={selected ? "true" : undefined}
      onClick={(event) => {
        event.stopPropagation();
        onSelectObject?.(objId);
        if (noteStoryId) {
          onNavigateNote?.(noteStoryId);
        }
      }}
    >
      {display}
    </sup>
  );
}
