// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocMarkupViewMode } from "@myoxus/core/modules/word-doc/api";
import { useI18n } from "@myoxus/i18n";
import { DeleteIcon, Settings2Icon } from "@myoxus/icons/react";
import {
  Button,
  Divider,
  Group,
  IconButton,
  Input,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Select,
  Stack,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import {
  deleteWordNote,
  getDocumentNoteDefaults,
  isStoryDescendantOf,
  listWordNotes,
  updateNoteNumberingProps,
  type WordDocNoteRefEntry,
} from "@virgultum/content/word-doc/notes-ops";
import {
  listDocumentSections,
  type WordDocNoteProps,
  type WordDocSectionDescriptor,
} from "@virgultum/content/word-doc/section-ops";
import {
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { WordDocStoryEditor } from "./story-editor";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

const NOTE_NUM_FORMAT_OPTIONS = [
  { value: "decimal", label: "1, 2, 3, …" },
  { value: "lowerRoman", label: "i, ii, iii, …" },
  { value: "upperRoman", label: "I, II, III, …" },
  { value: "lowerLetter", label: "a, b, c, …" },
  { value: "upperLetter", label: "A, B, C, …" },
  { value: "chicago", label: "*, †, ‡, §" },
] as const;

const MAX_NOTE_START = 32_767;
const POS_INT_RE = /^\d+$/;

interface NumberingDraft {
  readonly fnFmt: string;
  readonly fnRestart: NonNullable<WordDocNoteProps["numRestart"]>;
  readonly fnPos: NonNullable<WordDocNoteProps["pos"]>;
  readonly fnStart: string;
  readonly enFmt: string;
  readonly enRestart: NonNullable<WordDocNoteProps["numRestart"]>;
  readonly enPos: NonNullable<WordDocNoteProps["pos"]>;
  readonly enStart: string;
}

function resolveSectionIndexForNote(
  sections: readonly WordDocSectionDescriptor[],
  entry: WordDocNoteRefEntry,
  fallbackIndex: number,
): number {
  if (entry.anchorStoryId === BODY_STORY_ID) {
    const owner = sections.find((sec) =>
      sec.blockIds.includes(entry.anchorBlockId),
    );
    if (owner) return owner.sectionIndex;
  }
  return fallbackIndex;
}

export interface WordDocNotesPaneProps {
  readonly session: WordDocSession;
  readonly pageWidthPt: number;
  readonly activeStoryId: string;
  readonly activeSectionIndex?: number;
  readonly editingHeaderOrFooter: boolean;
  readonly readonly: boolean;
  readonly showFormattingMarks?: boolean;
  readonly showFieldCodes?: boolean;
  readonly onToggleFieldCodes?: () => void;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onActivateStory: (storyId: string) => void;
  readonly onReturnToAnchor?: (entry: WordDocNoteRefEntry) => void;
  readonly onContextMenu?: (event: ReactMouseEvent<HTMLDivElement>) => void;
}

/**
 * Collaborative bottom Footnotes & Endnotes editing zone (`WD-09a`) with live
 * section numbering/placement controls, note deletion, and bidirectional anchor
 * navigation.
 */
export function WordDocNotesPane({
  session,
  pageWidthPt,
  activeStoryId,
  activeSectionIndex = 0,
  editingHeaderOrFooter,
  readonly,
  showFormattingMarks,
  showFieldCodes,
  onToggleFieldCodes,
  markupMode = "no_markup",
  showComments = false,
  workspaceId,
  docId,
  onActivateStory,
  onReturnToAnchor,
  onContextMenu,
}: WordDocNotesPaneProps) {
  const t = useI18n();
  const [docTick, setDocTick] = useState(0);
  const [numberingOpen, setNumberingOpen] = useState(false);

  const [fnFmt, setFnFmt] = useState("decimal");
  const [fnRestart, setFnRestart] =
    useState<NonNullable<WordDocNoteProps["numRestart"]>>("continuous");
  const [fnPos, setFnPos] =
    useState<NonNullable<WordDocNoteProps["pos"]>>("pageBottom");
  const [fnStart, setFnStart] = useState("1");

  const [enFmt, setEnFmt] = useState("lowerRoman");
  const [enRestart, setEnRestart] =
    useState<NonNullable<WordDocNoteProps["numRestart"]>>("continuous");
  const [enPos, setEnPos] =
    useState<NonNullable<WordDocNoteProps["pos"]>>("docEnd");
  const [enStart, setEnStart] = useState("1");
  const initialDraftRef = useRef<NumberingDraft | null>(null);

  useEffect(() => {
    return session.subscribe(() => {
      setDocTick((v) => v + 1);
    });
  }, [session]);

  const disabled = readonly || session.readonly || editingHeaderOrFooter;

  useEffect(() => {
    if (disabled) {
      setNumberingOpen(false);
    }
  }, [disabled]);

  const { footnotes, endnotes, safeSectionIndex, activeSection } =
    useMemo(() => {
      void docTick;
      const secs = listDocumentSections(session.ydoc);
      const allNotes = listWordNotes(session.ydoc);
      const fnList = allNotes.filter((n) => n.noteKind === "footnote");
      const enList = allNotes.filter((n) => n.noteKind === "endnote");
      const fallbackIdx =
        secs.length > 0
          ? Math.max(0, Math.min(activeSectionIndex, secs.length - 1))
          : 0;
      const activeNote = allNotes.find((n) =>
        isStoryDescendantOf(session.ydoc, activeStoryId, n.storyId),
      );
      const targetIdx = activeNote
        ? resolveSectionIndexForNote(secs, activeNote, fallbackIdx)
        : fallbackIdx;
      return {
        footnotes: fnList,
        endnotes: enList,
        safeSectionIndex: targetIdx,
        activeSection: secs[targetIdx] ?? null,
      };
    }, [activeSectionIndex, activeStoryId, docTick, session.ydoc]);

  const handleOpenNumbering = useCallback(
    (nextOpen: boolean) => {
      if (nextOpen && activeSection) {
        const docDefaults = getDocumentNoteDefaults(session.ydoc);
        const fnPr = {
          ...docDefaults.footnotePr,
          ...activeSection.props.footnotePr,
        };
        const enPr = {
          ...docDefaults.endnotePr,
          ...activeSection.props.endnotePr,
        };

        const nextDraft: NumberingDraft = {
          fnFmt: fnPr.numFmt ?? "decimal",
          fnRestart: fnPr.numRestart ?? "continuous",
          fnPos: fnPr.pos === "beneathText" ? "beneathText" : "pageBottom",
          fnStart: String(fnPr.numStart ?? 1),
          enFmt: enPr.numFmt ?? "lowerRoman",
          enRestart: enPr.numRestart === "eachSect" ? "eachSect" : "continuous",
          enPos: enPr.pos === "sectEnd" ? "sectEnd" : "docEnd",
          enStart: String(enPr.numStart ?? 1),
        };
        initialDraftRef.current = nextDraft;
        setFnFmt(nextDraft.fnFmt);
        setFnRestart(nextDraft.fnRestart);
        setFnPos(nextDraft.fnPos);
        setFnStart(nextDraft.fnStart);
        setEnFmt(nextDraft.enFmt);
        setEnRestart(nextDraft.enRestart);
        setEnPos(nextDraft.enPos);
        setEnStart(nextDraft.enStart);
      }
      setNumberingOpen(nextOpen);
    },
    [activeSection, session],
  );

  const parsedFnStart = POS_INT_RE.test(fnStart.trim())
    ? Number.parseInt(fnStart.trim(), 10)
    : Number.NaN;
  const parsedEnStart = POS_INT_RE.test(enStart.trim())
    ? Number.parseInt(enStart.trim(), 10)
    : Number.NaN;
  const numberingValid =
    Number.isInteger(parsedFnStart) &&
    parsedFnStart >= 1 &&
    parsedFnStart <= MAX_NOTE_START &&
    Number.isInteger(parsedEnStart) &&
    parsedEnStart >= 1 &&
    parsedEnStart <= MAX_NOTE_START;

  const handleApplyNumbering = useCallback(() => {
    if (disabled || !numberingValid || !activeSection) return;
    const init = initialDraftRef.current;
    const fnChanged =
      !init ||
      init.fnFmt !== fnFmt ||
      init.fnRestart !== fnRestart ||
      init.fnPos !== fnPos ||
      init.fnStart !== fnStart.trim();
    const enChanged =
      !init ||
      init.enFmt !== enFmt ||
      init.enRestart !== enRestart ||
      init.enPos !== enPos ||
      init.enStart !== enStart.trim();

    if (fnChanged || enChanged) {
      session.transactLocal(() => {
        if (fnChanged) {
          updateNoteNumberingProps(
            session.ydoc,
            safeSectionIndex,
            "footnote",
            {
              numFmt: fnFmt,
              numRestart: fnRestart,
              pos: fnPos,
              numStart: parsedFnStart,
            },
            session.localOrigin,
          );
        }
        if (enChanged) {
          updateNoteNumberingProps(
            session.ydoc,
            safeSectionIndex,
            "endnote",
            {
              numFmt: enFmt,
              numRestart: enRestart,
              pos: enPos,
              numStart: parsedEnStart,
            },
            session.localOrigin,
          );
        }
      });
    }
    setNumberingOpen(false);
  }, [
    activeSection,
    disabled,
    enFmt,
    enPos,
    enRestart,
    enStart,
    fnFmt,
    fnPos,
    fnRestart,
    fnStart,
    numberingValid,
    parsedEnStart,
    parsedFnStart,
    safeSectionIndex,
    session,
  ]);

  const handleDeleteNote = useCallback(
    (entry: WordDocNoteRefEntry) => {
      if (disabled) return;
      const wasActive = isStoryDescendantOf(
        session.ydoc,
        activeStoryId,
        entry.storyId,
      );
      deleteWordNote(session.ydoc, entry.objId, session.localOrigin);
      if (wasActive) {
        onReturnToAnchor?.(entry);
      }
    },
    [activeStoryId, disabled, onReturnToAnchor, session],
  );

  const fnFormatOptions = useMemo(() => {
    const exists = NOTE_NUM_FORMAT_OPTIONS.some((opt) => opt.value === fnFmt);
    return exists
      ? [...NOTE_NUM_FORMAT_OPTIONS]
      : [...NOTE_NUM_FORMAT_OPTIONS, { value: fnFmt, label: fnFmt }];
  }, [fnFmt]);

  const enFormatOptions = useMemo(() => {
    const exists = NOTE_NUM_FORMAT_OPTIONS.some((opt) => opt.value === enFmt);
    return exists
      ? [...NOTE_NUM_FORMAT_OPTIONS]
      : [...NOTE_NUM_FORMAT_OPTIONS, { value: enFmt, label: enFmt }];
  }, [enFmt]);

  if (footnotes.length === 0 && endnotes.length === 0) {
    return null;
  }

  const footnoteRestartOptions = [
    {
      value: "continuous",
      label: t["com.myoxus.word-doc.layout.line-numbers.continuous"](),
    },
    {
      value: "eachSect",
      label: t["com.myoxus.word-doc.layout.line-numbers.restart-section"](),
    },
    {
      value: "eachPage",
      label: t["com.myoxus.word-doc.layout.line-numbers.restart-page"](),
    },
  ];

  const endnoteRestartOptions = [
    {
      value: "continuous",
      label: t["com.myoxus.word-doc.layout.line-numbers.continuous"](),
    },
    {
      value: "eachSect",
      label: t["com.myoxus.word-doc.layout.line-numbers.restart-section"](),
    },
  ];

  const footnotePosOptions = [
    {
      value: "pageBottom",
      label: t["com.myoxus.word-doc.notes.pos.page-bottom"](),
    },
    {
      value: "beneathText",
      label: t["com.myoxus.word-doc.notes.pos.beneath-text"](),
    },
  ];

  const endnotePosOptions = [
    {
      value: "docEnd",
      label: t["com.myoxus.word-doc.notes.pos.doc-end"](),
    },
    {
      value: "sectEnd",
      label: t["com.myoxus.word-doc.notes.pos.sect-end"](),
    },
  ];

  const renderGroup = (
    title: string,
    entries: readonly WordDocNoteRefEntry[],
    groupTestId: string,
  ) => (
    <Stack gap="xs" data-testid={groupTestId}>
      <MyoxusText typographySlot="caption" tone="secondary">
        {title}
      </MyoxusText>
      {entries.map((entry) => {
        const isEntryActive = isStoryDescendantOf(
          session.ydoc,
          activeStoryId,
          entry.storyId,
        );
        const deleteLabel =
          entry.noteKind === "endnote"
            ? t["com.myoxus.word-doc.notes.delete-endnote"]({
                label: entry.displayNumber,
              })
            : t["com.myoxus.editor.footnote.delete"]({
                label: entry.displayNumber,
              });
        return (
          <div
            key={entry.objId}
            className="word-doc-notes-entry"
            data-word-note-story={entry.storyId}
            data-word-note-kind={entry.noteKind}
            data-active={isEntryActive ? "true" : undefined}
            data-testid={`word-doc-note-entry-${entry.objId}`}
          >
            <Tooltip content={t["com.myoxus.editor.footnote.return"]()}>
              <Button
                size="compact"
                variant="plain"
                data-testid={`word-doc-note-return-${entry.objId}`}
                onMouseDown={(event) => event.stopPropagation()}
                onClick={() => onReturnToAnchor?.(entry)}
                aria-label={`${t["com.myoxus.editor.footnote.return"]()} · ${entry.displayNumber}`}
              >
                {entry.displayNumber}
              </Button>
            </Tooltip>
            <div className="word-doc-notes-entry-body">
              <WordDocStoryEditor
                session={session}
                storyId={entry.storyId}
                ariaLabel={
                  entry.noteKind === "footnote"
                    ? t["com.myoxus.editor.footnote.reference"]({
                        label: entry.displayNumber,
                      })
                    : t["com.myoxus.editor.endnote.reference"]({
                        label: entry.displayNumber,
                      })
                }
                readonly={readonly || editingHeaderOrFooter}
                active={!editingHeaderOrFooter}
                showFormattingMarks={showFormattingMarks}
                showFieldCodes={showFieldCodes}
                onToggleFieldCodes={onToggleFieldCodes}
                markupMode={markupMode}
                showComments={showComments}
                workspaceId={workspaceId}
                docId={docId}
                onActivateStory={onActivateStory}
                onContextMenu={onContextMenu}
              />
            </div>
            {!disabled ? (
              <Tooltip content={deleteLabel}>
                <IconButton
                  size="compact"
                  variant="plain"
                  aria-label={deleteLabel}
                  data-testid={`word-doc-note-delete-${entry.objId}`}
                  onMouseDown={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                  }}
                  onClick={() => handleDeleteNote(entry)}
                >
                  <DeleteIcon />
                </IconButton>
              </Tooltip>
            ) : null}
          </div>
        );
      })}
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
          {!disabled ? (
            <Popover
              open={numberingOpen}
              returnFocus={false}
              onOpenChange={handleOpenNumbering}
            >
              <PopoverTarget>
                <Button
                  size="compact"
                  variant="secondary"
                  prefix={<Settings2Icon />}
                  data-testid="word-doc-notes-numbering-btn"
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => handleOpenNumbering(!numberingOpen)}
                >
                  {t["com.myoxus.word-doc.notes.numbering"]()}
                </Button>
              </PopoverTarget>
              <PopoverContent
                className="word-doc-notes-numbering-popover"
                data-testid="word-doc-notes-numbering-popover"
              >
                <Stack gap="sm">
                  <MyoxusText typographySlot="label-compact">
                    {t["com.myoxus.word-doc.notes.numbering-title"]({
                      section: String(safeSectionIndex + 1),
                    })}
                  </MyoxusText>

                  <Stack gap="xs">
                    <MyoxusText typographySlot="caption" tone="secondary">
                      {t["com.myoxus.word-doc.notes.footnotes"]()}
                    </MyoxusText>
                    <Group gap="xs" grow>
                      <Select
                        label={t["com.myoxus.editor.context-menu.format"]()}
                        value={fnFmt}
                        block
                        data={fnFormatOptions}
                        data-testid="word-doc-notes-fn-format"
                        onChange={(val) => {
                          if (val) setFnFmt(val);
                        }}
                      />
                      <Input
                        label={t[
                          "com.myoxus.word-doc.layout.line-numbers.start-at"
                        ]()}
                        value={fnStart}
                        block
                        data-testid="word-doc-notes-fn-start"
                        onChange={(val) => setFnStart(val)}
                        onEnter={handleApplyNumbering}
                      />
                    </Group>
                    <Group gap="xs" grow>
                      <Select
                        label={t["com.myoxus.word-doc.notes.restart-label"]()}
                        value={fnRestart}
                        block
                        data={footnoteRestartOptions}
                        data-testid="word-doc-notes-fn-restart"
                        onChange={(val) => {
                          if (
                            val === "continuous" ||
                            val === "eachSect" ||
                            val === "eachPage"
                          ) {
                            setFnRestart(val);
                          }
                        }}
                      />
                      <Select
                        label={t["com.myoxus.word-doc.notes.placement"]()}
                        value={fnPos}
                        block
                        data={footnotePosOptions}
                        data-testid="word-doc-notes-fn-placement"
                        onChange={(val) => {
                          if (val === "pageBottom" || val === "beneathText") {
                            setFnPos(val);
                          }
                        }}
                      />
                    </Group>
                  </Stack>

                  <Divider />

                  <Stack gap="xs">
                    <MyoxusText typographySlot="caption" tone="secondary">
                      {t["com.myoxus.word-doc.notes.endnotes"]()}
                    </MyoxusText>
                    <Group gap="xs" grow>
                      <Select
                        label={t["com.myoxus.editor.context-menu.format"]()}
                        value={enFmt}
                        block
                        data={enFormatOptions}
                        data-testid="word-doc-notes-en-format"
                        onChange={(val) => {
                          if (val) setEnFmt(val);
                        }}
                      />
                      <Input
                        label={t[
                          "com.myoxus.word-doc.layout.line-numbers.start-at"
                        ]()}
                        value={enStart}
                        block
                        data-testid="word-doc-notes-en-start"
                        onChange={(val) => setEnStart(val)}
                        onEnter={handleApplyNumbering}
                      />
                    </Group>
                    <Group gap="xs" grow>
                      <Select
                        label={t["com.myoxus.word-doc.notes.restart-label"]()}
                        value={enRestart}
                        block
                        data={endnoteRestartOptions}
                        data-testid="word-doc-notes-en-restart"
                        onChange={(val) => {
                          if (val === "continuous" || val === "eachSect") {
                            setEnRestart(val);
                          }
                        }}
                      />
                      <Select
                        label={t["com.myoxus.word-doc.notes.placement"]()}
                        value={enPos}
                        block
                        data={endnotePosOptions}
                        data-testid="word-doc-notes-en-placement"
                        onChange={(val) => {
                          if (val === "docEnd" || val === "sectEnd") {
                            setEnPos(val);
                          }
                        }}
                      />
                    </Group>
                  </Stack>

                  <Group justify="flex-end" gap="xs">
                    <Button
                      size="compact"
                      variant="primary"
                      disabled={!numberingValid}
                      data-testid="word-doc-notes-numbering-apply"
                      onClick={handleApplyNumbering}
                    >
                      {t["Apply"]()}
                    </Button>
                  </Group>
                </Stack>
              </PopoverContent>
            </Popover>
          ) : null}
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
