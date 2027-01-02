// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { Tooltip } from "@myoxus/ui-facade";
import {
  listWordNotes,
  type TextDocNoteKind,
} from "@virgultum/content/text-doc/notes-ops";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  useEffect,
  useMemo,
  useState,
} from "react";
import type * as Y from "yjs";

import type { TextDocInlineObjectViewProps } from "./index";

const MAX_TOOLTIP_PREVIEW_CHARS = 120;

function truncatePreview(text: string): string {
  const normalized = text.replace(/\s+/g, " ").trim();
  if (normalized.length <= MAX_TOOLTIP_PREVIEW_CHARS) return normalized;
  return `${normalized.slice(0, MAX_TOOLTIP_PREVIEW_CHARS - 1).trimEnd()}…`;
}

/**
 * Interactive inline footnote / endnote reference superscript (`WD-09a`).
 * Subscribes strictly to mutating Yjs transactions (`txn.changed.size > 0`) so
 * section numbering rules, insertions, deletions, and note-body preview
 * tooltips stay live without recomputing on selection or awareness ticks.
 */
export function TextDocNoteRefView({
  session,
  objId,
  objectData,
  selected,
  onSelectObject,
  onNavigateNote,
}: TextDocInlineObjectViewProps) {
  const t = useI18n();
  const [docTick, setDocTick] = useState(0);

  useEffect(() => {
    const handleAfterTransaction = (txn: Y.Transaction) => {
      if (txn.changed.size > 0) {
        setDocTick((v) => v + 1);
      }
    };
    session.ydoc.on("afterTransaction", handleAfterTransaction);
    return () => {
      session.ydoc.off("afterTransaction", handleAfterTransaction);
    };
  }, [session.ydoc]);

  const custom =
    typeof objectData.custom === "string" && objectData.custom.trim().length > 0
      ? objectData.custom.trim()
      : null;
  const noteStoryId =
    typeof objectData.storyId === "string" ? objectData.storyId : null;

  const entry = useMemo(() => {
    void docTick;
    if (!noteStoryId) return undefined;
    return listWordNotes(session.ydoc).find(
      (item) => item.objId === objId || item.storyId === noteStoryId,
    );
  }, [docTick, noteStoryId, objId, session.ydoc]);

  const noteKind: TextDocNoteKind =
    entry?.noteKind ??
    (objectData.noteKind === "endnote" ? "endnote" : "footnote");
  const display = custom ?? entry?.displayNumber ?? "*";

  const referenceLabel =
    noteKind === "endnote"
      ? t["com.myoxus.editor.endnote.reference"]({ label: display })
      : t["com.myoxus.editor.footnote.reference"]({ label: display });
  const preview = entry?.previewText ? truncatePreview(entry.previewText) : "";
  const tooltipContent = preview
    ? `${referenceLabel}: ${preview}`
    : `${referenceLabel} ${t["com.myoxus.text-doc.notes.empty-preview"]()}`;

  const handleActivate = () => {
    if (noteStoryId && onNavigateNote) {
      onNavigateNote(noteStoryId);
      return;
    }
    onSelectObject?.(objId);
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      event.stopPropagation();
      handleActivate();
    }
  };

  return (
    <Tooltip content={tooltipContent}>
      <sup
        role="button"
        tabIndex={0}
        className="text-doc-note-ref"
        contentEditable={false}
        aria-label={referenceLabel}
        data-word-obj-id={objId}
        data-word-obj-type="noteRef"
        data-word-note-kind={noteKind}
        data-word-note-story={noteStoryId ?? undefined}
        data-selected={selected ? "true" : undefined}
        data-testid={`text-doc-note-ref-${objId}`}
        onClick={(event) => {
          event.stopPropagation();
          handleActivate();
        }}
        onKeyDown={handleKeyDown}
      >
        {display}
      </sup>
    </Tooltip>
  );
}
