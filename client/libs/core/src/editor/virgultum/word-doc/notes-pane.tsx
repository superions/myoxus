// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocMarkupViewMode } from "@myoxus/core/modules/word-doc/api";
import { useI18n } from "@myoxus/i18n";
import { Button, Divider, Group, MyoxusText, Stack } from "@myoxus/ui-facade";
import type { WordDocSession } from "@virgultum/content/word-doc";
import {
  listWordNotes,
  type WordDocNoteRefEntry,
} from "@virgultum/content/word-doc/notes-ops";
import type { CSSProperties, MouseEvent as ReactMouseEvent } from "react";

import { WordDocStoryEditor } from "./story-editor";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

export interface WordDocNotesPaneProps {
  readonly session: WordDocSession;
  readonly pageWidthPt: number;
  readonly activeStoryId: string;
  readonly editingHeaderOrFooter: boolean;
  readonly readonly: boolean;
  readonly showFormattingMarks?: boolean;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onActivateStory: (storyId: string) => void;
  readonly onReturnToAnchor?: (entry: WordDocNoteRefEntry) => void;
  readonly onContextMenu?: (event: ReactMouseEvent<HTMLDivElement>) => void;
}

/**
 * Pre-wired bottom Footnotes & Endnotes editing pane for `WD-06b`.
 * Enhanced in `WD-09a` with full numbering options, deletion, and insert controls.
 */
export function WordDocNotesPane({
  session,
  pageWidthPt,
  activeStoryId,
  editingHeaderOrFooter,
  readonly,
  showFormattingMarks,
  markupMode = "no_markup",
  showComments = false,
  workspaceId,
  docId,
  onActivateStory,
  onReturnToAnchor,
  onContextMenu,
}: WordDocNotesPaneProps) {
  const t = useI18n();
  const footnotes = listWordNotes(session.ydoc, "footnote");
  const endnotes = listWordNotes(session.ydoc, "endnote");

  if (footnotes.length === 0 && endnotes.length === 0) {
    return null;
  }

  const renderGroup = (
    title: string,
    entries: readonly WordDocNoteRefEntry[],
    groupTestId: string,
  ) => (
    <Stack gap="xs" data-testid={groupTestId}>
      <MyoxusText typographySlot="caption" tone="secondary">
        {title}
      </MyoxusText>
      {entries.map((entry) => (
        <div
          key={entry.storyId}
          className="word-doc-notes-entry"
          data-word-note-story={entry.storyId}
          data-active={activeStoryId === entry.storyId ? "true" : undefined}
          data-testid={`word-doc-note-entry-${entry.objId}`}
        >
          <Button
            size="compact"
            variant="plain"
            onMouseDown={(event) => event.stopPropagation()}
            onClick={() => onReturnToAnchor?.(entry)}
            aria-label={t["com.myoxus.editor.footnote.return"]()}
          >
            {entry.displayNumber}
          </Button>
          <div className="word-doc-notes-entry-body">
            <WordDocStoryEditor
              session={session}
              storyId={entry.storyId}
              readonly={readonly || editingHeaderOrFooter}
              active={!editingHeaderOrFooter}
              showFormattingMarks={showFormattingMarks}
              markupMode={markupMode}
              showComments={showComments}
              workspaceId={workspaceId}
              docId={docId}
              onActivateStory={onActivateStory}
              onContextMenu={onContextMenu}
            />
          </div>
        </div>
      ))}
    </Stack>
  );

  return (
    <aside
      className="word-doc-notes-pane"
      style={
        { "--word-page-w": `${Math.max(240, pageWidthPt)}pt` } as CssVarsStyle
      }
      data-testid="word-doc-notes-pane"
    >
      <Stack gap="sm">
        <Group justify="space-between" align="center">
          <MyoxusText typographySlot="label-compact">
            {t["com.myoxus.word-doc.notes.pane-title"]()}
          </MyoxusText>
        </Group>
        {footnotes.length > 0
          ? renderGroup(
              t["com.myoxus.word-doc.notes.footnotes"](),
              footnotes,
              "word-doc-footnotes-group",
            )
          : null}
        {footnotes.length > 0 && endnotes.length > 0 ? <Divider /> : null}
        {endnotes.length > 0
          ? renderGroup(
              t["com.myoxus.word-doc.notes.endnotes"](),
              endnotes,
              "word-doc-endnotes-group",
            )
          : null}
      </Stack>
    </aside>
  );
}
