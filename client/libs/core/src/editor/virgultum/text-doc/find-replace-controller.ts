// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { LiveData } from "@myoxus/infra";
import {
  BODY_STORY_ID,
  ENDNOTE_STORY_PREFIX,
  extractParagraphText,
  FOOTER_STORY_PREFIX,
  FOOTNOTE_STORY_PREFIX,
  getTextDocMeta,
  getTextDocStories,
  HEADER_STORY_PREFIX,
  isCollapsedWordSelection,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  TEXTBOX_STORY_PREFIX,
  toPlainObject,
  TEXT_DOC_MAX_TABLE_DEPTH,
  type TextDocCharProps,
  type TextDocParaProps,
  type TextDocSelection,
  type TextDocSession,
  type TextDocTextDeltaOp,
} from "@virgultum/content/text-doc";
import {
  canEditControlContent,
  listContentControls,
  type TextDocControlRange,
} from "@virgultum/content/text-doc/objects-ops";
import {
  listDocumentSections,
  type TextDocHeaderFooterSlot,
} from "@virgultum/content/text-doc/section-ops";
import {
  getTextDocStyleSheet,
  resolveEffectiveParaProps,
  resolveStyleChain,
  type TextDocStyleSheet,
} from "@virgultum/content/text-doc/styles-ops";
import { readTableSnapshot } from "@virgultum/content/text-doc/table-ops";
import {
  isTrackChangesEnabled,
  isTrackChangesLocked,
  trackedDeleteRange,
  trackedInsertText,
  type TextDocRevisionActor,
} from "@virgultum/content/text-doc/track-changes";
import * as Y from "yjs";

import { computeReplacementText } from "../../../modules/find-replace/replace";
import type { FindFocusRequest } from "../../../modules/find-replace/session";
import type { FindReplaceController } from "../../../modules/find-replace/shortcuts";
import {
  DEFAULT_FIND_OPTIONS,
  type FindGroupKind,
  type FindMatch,
  type FindOptions,
  type FindSegment,
  type FindSegmentGroup,
  MAX_FIND_MATCHES,
  type ReplaceSummary,
} from "../../../modules/find-replace/types";

const REINDEX_DEBOUNCE_MS = 100;
const UNICODE_WORD_CHAR = /[\p{L}\p{N}_]/u;
const HEADING_STYLE_PATTERN = /^Heading\s*([1-9])$/i;
const MAX_GROUP_LABEL_CHARS = 80;

const REVISION_ATTR_KEYS = ["ins", "del", "fmtChange"] as const;

export interface TextDocFindSegmentMeta {
  readonly storyId: string;
  readonly blockId: string;
  readonly yText: Y.Text;
  readonly segment: FindSegment;
}

export interface TextDocFindMatchLocation {
  readonly match: FindMatch;
  readonly storyId: string;
  readonly blockId: string;
  readonly start: number;
  readonly end: number;
}

export interface TextDocStoryGroupLabels {
  readonly header?: string;
  readonly footer?: string;
  readonly headerForSection?: (sectionNumber: string) => string;
  readonly footerForSection?: (sectionNumber: string) => string;
  readonly footnote?: string;
  readonly endnote?: string;
  readonly textbox?: string;
}

export interface TextDocFindReplaceControllerOptions {
  readonly session: TextDocSession;
  readonly isReadonly?: () => boolean;
  /**
   * Optional author identity for Track Changes replacements when
   * `isTrackChangesEnabled(ydoc)` or `settings.protection === "trackedChanges"`
   * is active. When `trackedChanges` protection is locked and no actor is
   * provided, replacements fail closed with `readonlyNotice$`.
   */
  readonly revisionActor?:
    TextDocRevisionActor | (() => TextDocRevisionActor | null);
  readonly storyGroupLabels?:
    TextDocStoryGroupLabels | (() => TextDocStoryGroupLabels);
  readonly onJumpToMatch?: (location: TextDocFindMatchLocation) => void;
  readonly onRestoreFocus?: () => void;
  readonly maxMatches?: number;
}

interface SearchableRun {
  readonly start: number;
  readonly text: string;
}

interface LockedOffsetInterval {
  readonly start: number;
  readonly end: number;
}

type TextDocSelectionScope =
  | {
      readonly kind: "text";
      readonly storyId: string;
      readonly startBlockId: string;
      readonly startOffset: number;
      readonly endBlockId: string;
      endOffset: number;
    }
  | {
      readonly kind: "tableCells";
      readonly allowedStoryIds: ReadonlySet<string>;
    };

interface WordDeltaSpan {
  readonly start: number;
  readonly end: number;
  readonly text: string | null;
  readonly deleted: boolean;
  readonly attributes?: Record<string, unknown>;
}

function escapeRegExp(literal: string): string {
  return literal.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function compileMatcher(
  query: string,
  options: Pick<FindOptions, "matchCase" | "useRegex">,
): { regex: RegExp; error: null } | { regex: null; error: string } {
  const flags = options.matchCase ? "gu" : "giu";
  if (!options.useRegex) {
    return { regex: new RegExp(escapeRegExp(query), flags), error: null };
  }
  try {
    return { regex: new RegExp(query, flags), error: null };
  } catch (error) {
    return {
      regex: null,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

function passesWholeWordBoundary(
  runText: string,
  matchStart: number,
  matchEnd: number,
): boolean {
  if (matchStart >= matchEnd) return false;
  const firstCodePoint = runText.codePointAt(matchStart);
  const firstChar =
    firstCodePoint !== undefined ? String.fromCodePoint(firstCodePoint) : "";
  const lastChar = Array.from(runText.slice(matchStart, matchEnd)).at(-1) ?? "";
  if (UNICODE_WORD_CHAR.test(firstChar) && matchStart > 0) {
    const prev = Array.from(runText.slice(0, matchStart)).at(-1) ?? "";
    if (UNICODE_WORD_CHAR.test(prev)) return false;
  }
  if (UNICODE_WORD_CHAR.test(lastChar) && matchEnd < runText.length) {
    const nextCodePoint = runText.codePointAt(matchEnd);
    const next =
      nextCodePoint !== undefined ? String.fromCodePoint(nextCodePoint) : "";
    if (UNICODE_WORD_CHAR.test(next)) return false;
  }
  return true;
}

function isDeletedAttr(attrs: Record<string, unknown> | undefined): boolean {
  return attrs?.del !== undefined && attrs?.del !== null;
}

/**
 * Split a `myoxus:text-doc` paragraph `Y.Text` into contiguous plain-text runs,
 * omitting inline embeds (`{ objId }`, `{ kind: "break" }`) and tracked-deleted
 * runs (`attributes.del`) so matches never bridge across inline objects or
 * mutate deleted revisions.
 */
function extractWordSearchableRuns(yText: Y.Text): SearchableRun[] {
  const delta = yText.toDelta() as TextDocTextDeltaOp[];
  const runs: SearchableRun[] = [];
  let offset = 0;
  let currentStart: number | null = null;
  let currentText = "";

  const flush = () => {
    if (currentStart !== null && currentText.length > 0) {
      runs.push({ start: currentStart, text: currentText });
    }
    currentStart = null;
    currentText = "";
  };

  for (const op of delta) {
    if (typeof op.insert !== "string") {
      flush();
      offset += 1;
      continue;
    }
    if (isDeletedAttr(op.attributes as Record<string, unknown> | undefined)) {
      flush();
      offset += op.insert.length;
      continue;
    }
    if (currentStart === null) {
      currentStart = offset;
    }
    currentText += op.insert;
    offset += op.insert.length;
  }

  flush();
  return runs;
}

function resolveHeadingLevel(
  sheet: TextDocStyleSheet,
  props: TextDocParaProps | undefined,
): 1 | 2 | 3 | 4 | 5 | 6 | null {
  const effective = resolveEffectiveParaProps(sheet, props).props;
  const rawOutline =
    effective.outlineLevel ?? (effective as Record<string, unknown>).outlineLvl;
  if (typeof rawOutline === "number" && Number.isFinite(rawOutline)) {
    // ECMA-376 §17.3.1.20: outlineLevel 9 explicitly clears inherited heading level.
    if (rawOutline < 0 || rawOutline > 8) return null;
    return Math.min(6, Math.max(1, Math.floor(rawOutline) + 1)) as
      1 | 2 | 3 | 4 | 5 | 6;
  }
  const styleId = effective.style ?? props?.style;
  if (typeof styleId === "string" && styleId.trim().length > 0) {
    const trimmed = styleId.trim();
    const directMatch = HEADING_STYLE_PATTERN.exec(trimmed);
    if (directMatch) {
      return Math.min(6, Number(directMatch[1])) as 1 | 2 | 3 | 4 | 5 | 6;
    }
    const chain = resolveStyleChain(sheet, trimmed);
    for (let i = chain.length - 1; i >= 0; i--) {
      const s = chain[i];
      const idMatch = HEADING_STYLE_PATTERN.exec(s.id.trim());
      if (idMatch) {
        return Math.min(6, Number(idMatch[1])) as 1 | 2 | 3 | 4 | 5 | 6;
      }
      const nameMatch = HEADING_STYLE_PATTERN.exec(s.name.trim());
      if (nameMatch) {
        return Math.min(6, Number(nameMatch[1])) as 1 | 2 | 3 | 4 | 5 | 6;
      }
    }
  }
  return null;
}

function truncateLabel(text: string): string {
  const normalized = text.replace(/\s+/gu, " ").trim();
  if (normalized.length <= MAX_GROUP_LABEL_CHARS) return normalized;
  return `${normalized.slice(0, MAX_GROUP_LABEL_CHARS - 1).trimEnd()}…`;
}

const HF_SLOTS: readonly TextDocHeaderFooterSlot[] = [
  "default",
  "first",
  "even",
];

function buildHeaderFooterSectionNumbers(ydoc: Y.Doc): Map<string, number> {
  const map = new Map<string, number>();
  for (const section of listDocumentSections(ydoc)) {
    const secNumber = section.sectionIndex + 1;
    for (const slot of HF_SLOTS) {
      const headerId = section.props.headers?.[slot];
      if (headerId && !map.has(headerId)) {
        map.set(headerId, secNumber);
      }
      const footerId = section.props.footers?.[slot];
      if (footerId && !map.has(footerId)) {
        map.set(footerId, secNumber);
      }
    }
  }
  return map;
}

function groupForStory(
  storyId: string,
  labels: TextDocStoryGroupLabels | undefined,
  hfSectionNumbers: ReadonlyMap<string, number>,
): FindSegmentGroup {
  if (storyId.startsWith(HEADER_STORY_PREFIX)) {
    const secNum = hfSectionNumbers.get(storyId);
    const label =
      secNum !== undefined && labels?.headerForSection
        ? labels.headerForSection(String(secNum))
        : labels?.header;
    return {
      key: `word-story:${storyId}`,
      kind: "body",
      ...(label ? { label } : {}),
    };
  }
  if (storyId.startsWith(FOOTER_STORY_PREFIX)) {
    const secNum = hfSectionNumbers.get(storyId);
    const label =
      secNum !== undefined && labels?.footerForSection
        ? labels.footerForSection(String(secNum))
        : labels?.footer;
    return {
      key: `word-story:${storyId}`,
      kind: "body",
      ...(label ? { label } : {}),
    };
  }
  if (storyId.startsWith(FOOTNOTE_STORY_PREFIX)) {
    return {
      key: `word-story:${storyId}`,
      kind: "footnote",
      ...(labels?.footnote ? { label: labels.footnote } : {}),
    };
  }
  if (storyId.startsWith(ENDNOTE_STORY_PREFIX)) {
    return {
      key: `word-story:${storyId}`,
      kind: "footnote",
      ...(labels?.endnote ? { label: labels.endnote } : {}),
    };
  }
  if (storyId.startsWith(TEXTBOX_STORY_PREFIX)) {
    return {
      key: `word-story:${storyId}`,
      kind: "shape",
      ...(labels?.textbox ? { label: labels.textbox } : {}),
    };
  }
  return {
    key: `word-story:${storyId}`,
    kind: "body" as FindGroupKind,
  };
}

const NON_EDITABLE_PROTECTION_MODES = new Set([
  "readOnly",
  "comments",
  "forms",
]);

function isBodyEditBlockedByProtection(ydoc: Y.Doc): boolean {
  const settings = toPlainObject(getTextDocMeta(ydoc)?.get("settings"));
  return (
    typeof settings?.protection === "string" &&
    NON_EDITABLE_PROTECTION_MODES.has(settings.protection)
  );
}

function isControlEntryContentLocked(entry: unknown): boolean {
  if (!entry || typeof entry !== "object") return false;
  const rec = entry as Record<string, unknown>;
  const ctrl =
    rec.control && typeof rec.control === "object"
      ? (rec.control as Record<string, unknown>)
      : rec;
  const lock = ctrl.lock;
  return lock === "contentLocked" || lock === "sdtContentLocked";
}

/**
 * Parse the frozen OOXML `ControlWrap` payload (`{ open: ContentControl[], close: number }`,
 * cf. `yjs_seed.rs::serialize_control_wrap`) into per-control locked booleans and
 * close count so row/cell sibling stacks track cross-sibling locked wraps accurately.
 */
function readControlWrapLocks(controls: unknown): {
  readonly openLocks: boolean[];
  readonly closeCount: number;
} {
  if (!controls || typeof controls !== "object") {
    return { openLocks: [], closeCount: 0 };
  }
  if (Array.isArray(controls)) {
    return {
      openLocks: controls.map(isControlEntryContentLocked),
      closeCount: controls.length,
    };
  }
  const rec = controls as Record<string, unknown>;
  if (Array.isArray(rec.open)) {
    const openLocks = rec.open.map(isControlEntryContentLocked);
    const closeCount =
      typeof rec.close === "number" &&
      Number.isFinite(rec.close) &&
      rec.close >= 0
        ? Math.floor(rec.close)
        : 0;
    return { openLocks, closeCount };
  }
  return {
    openLocks: isControlEntryContentLocked(rec) ? [true] : [],
    closeCount: 1,
  };
}

function hasLockedControlWrap(controls: unknown): boolean {
  const { openLocks } = readControlWrapLocks(controls);
  return openLocks.some(Boolean);
}

function compareStoryIdNatural(a: string, b: string): number {
  const colonA = a.indexOf(":");
  const colonB = b.indexOf(":");
  if (colonA > 0 && colonB > 0) {
    const prefixA = a.slice(0, colonA);
    const prefixB = b.slice(0, colonB);
    if (prefixA === prefixB) {
      const restA = a.slice(colonA + 1);
      const restB = b.slice(colonB + 1);
      if (/^\d+$/.test(restA) && /^\d+$/.test(restB)) {
        const diff = Number(restA) - Number(restB);
        if (diff !== 0) return diff;
      }
    }
  }
  return a < b ? -1 : a > b ? 1 : 0;
}

interface LockedControlsIndex {
  readonly intervalsBySeg: Map<string, LockedOffsetInterval[]>;
  readonly lockedStoryIds: Set<string>;
}

function buildLockedControlIndex(ydoc: Y.Doc): LockedControlsIndex {
  const locked = listContentControls(ydoc).filter(
    (c: TextDocControlRange) => !canEditControlContent(c.control.lock),
  );
  const intervalsBySeg = new Map<string, LockedOffsetInterval[]>();
  const lockedStoryIds = new Set<string>();
  if (locked.length === 0) return { intervalsBySeg, lockedStoryIds };

  const blocksByStory = new Map<
    string,
    ReturnType<typeof listOrderedStoryBlocks>
  >();
  const getBlocks = (sid: string) => {
    let list = blocksByStory.get(sid);
    if (!list) {
      list = listOrderedStoryBlocks(ydoc, sid);
      blocksByStory.set(sid, list);
    }
    return list;
  };

  const pushInterval = (segId: string, start: number, end: number) => {
    if (end <= start) return;
    const list = intervalsBySeg.get(segId) ?? [];
    list.push({ start, end });
    intervalsBySeg.set(segId, list);
  };

  for (const ctrl of locked) {
    const blocks = getBlocks(ctrl.storyId);
    const sIdx = blocks.findIndex((b) => b.blockId === ctrl.startBlockId);
    const eIdx = blocks.findIndex((b) => b.blockId === ctrl.endBlockId);
    if (sIdx === -1 || eIdx === -1 || eIdx < sIdx) continue;
    for (let i = sIdx; i <= eIdx; i++) {
      const blk = blocks[i];
      if (blk.kind === "table") {
        // Table sits strictly between controlStart and controlEnd -> protect
        // all cell stories (and nested tables) inside it.
        const snap = readTableSnapshot(ydoc, ctrl.storyId, blk.blockId);
        if (snap) {
          for (const row of snap.rows) {
            for (const cell of snap.cellsByRow.get(row.rowId) ?? []) {
              collectNestedCellStoryIds(ydoc, cell.storyId, lockedStoryIds, 0);
            }
          }
        }
        continue;
      }
      const from = i === sIdx ? ctrl.startOffset : 0;
      const to = i === eIdx ? ctrl.endOffset + 1 : blk.text.length;
      pushInterval(`word:${ctrl.storyId}:${blk.blockId}`, from, to);
    }
  }
  return { intervalsBySeg, lockedStoryIds };
}

function collectStorySegments(
  ydoc: Y.Doc,
  sheet: TextDocStyleSheet,
  storyId: string,
  inheritedGroup: FindSegmentGroup | null,
  inheritedProtected: boolean,
  storyGroupLabels: TextDocStoryGroupLabels | undefined,
  hfSectionNumbers: ReadonlyMap<string, number>,
  depth: number,
  out: TextDocFindSegmentMeta[],
  visitedStories: Set<string>,
): void {
  if (depth > TEXT_DOC_MAX_TABLE_DEPTH || visitedStories.has(storyId)) return;
  visitedStories.add(storyId);

  const blocks = listOrderedStoryBlocks(ydoc, storyId);
  let activeHeading: FindSegmentGroup | null = inheritedGroup;
  const fallbackGroup = groupForStory(
    storyId,
    storyGroupLabels,
    hfSectionNumbers,
  );

  for (const block of blocks) {
    if (block.kind === "para") {
      if (storyId === BODY_STORY_ID) {
        const headingLevel = resolveHeadingLevel(sheet, block.props);
        if (headingLevel !== null) {
          const headingText = truncateLabel(
            extractParagraphText(ydoc, storyId, block.blockId, "final"),
          );
          if (headingText.length > 0) {
            activeHeading = {
              key: `word-heading:${block.blockId}`,
              kind: "heading",
              label: headingText,
              headingLevel,
            };
          }
        }
      }

      const group: FindSegmentGroup = activeHeading ?? fallbackGroup;
      const segmentId = `word:${storyId}:${block.blockId}`;
      const yText = block.text;
      const segment: FindSegment = {
        id: segmentId,
        storage: "ytext",
        targetKind: depth > 0 ? "page-table-cell" : "page-text",
        group,
        blockId: block.blockId,
        noteId: storyId,
        propName: "text",
        yText,
        // Note: `storage === "ytext"` consumers (`extractMatchSnippet`) inspect
        // `yText.toDelta()` directly; `getText()` provides clean live text.
        getText: () =>
          extractParagraphText(ydoc, storyId, block.blockId, "final"),
        modeScope: "page",
        isTitle: false,
        protected: inheritedProtected,
      };
      out.push({ storyId, blockId: block.blockId, yText, segment });
    } else if (block.kind === "table") {
      const snapshot = readTableSnapshot(ydoc, storyId, block.blockId);
      if (!snapshot) continue;
      const tableProtected =
        inheritedProtected || hasLockedControlWrap(snapshot.controls);
      const tableGroup: FindSegmentGroup = activeHeading ?? {
        key: `word-table:${storyId}:${block.blockId}`,
        kind: "table",
      };

      // Mirror `track-changes.ts::projectTableView`: skip tracked-deleted rows
      // and promote surviving `vmerge === "continue"` cells whose restart row
      // was deleted (or orphaned continue cells with no active visible parent).
      // Propagate `ControlWrap` `{ open, close }` lock stacks across sibling
      // rows and cells.
      const activeMergeCols = new Set<string>();
      const droppedRestartCols = new Set<string>();
      const rowControlLockStack: boolean[] = [];

      for (const row of snapshot.rows) {
        const rowWrap = readControlWrapLocks(row.controls);
        for (const isLocked of rowWrap.openLocks) {
          rowControlLockStack.push(isLocked);
        }
        const rowProtected =
          tableProtected || rowControlLockStack.some(Boolean);

        const rowCells = snapshot.cellsByRow.get(row.rowId) ?? [];
        const rowDeleted =
          row.props?.del !== undefined &&
          row.props?.del !== null &&
          String(row.props.del).length > 0;
        if (rowDeleted) {
          for (const cell of rowCells) {
            if (cell.vmerge === "restart") {
              droppedRestartCols.add(cell.startColId);
              activeMergeCols.delete(cell.startColId);
            } else if (cell.vmerge === "none") {
              droppedRestartCols.delete(cell.startColId);
              activeMergeCols.delete(cell.startColId);
            }
          }
          for (let c = 0; c < rowWrap.closeCount; c++) {
            rowControlLockStack.pop();
          }
          continue;
        }

        const cellControlLockStack: boolean[] = [];
        for (const cell of rowCells) {
          const cellWrap = readControlWrapLocks(cell.controls);
          for (const isLocked of cellWrap.openLocks) {
            cellControlLockStack.push(isLocked);
          }
          const cellProtected =
            rowProtected || cellControlLockStack.some(Boolean);

          let skipCell = false;
          if (cell.vmerge === "restart") {
            activeMergeCols.add(cell.startColId);
            droppedRestartCols.delete(cell.startColId);
          } else if (cell.vmerge === "continue") {
            if (activeMergeCols.has(cell.startColId)) {
              skipCell = true;
            } else if (droppedRestartCols.has(cell.startColId)) {
              activeMergeCols.add(cell.startColId);
              droppedRestartCols.delete(cell.startColId);
            }
          } else {
            activeMergeCols.delete(cell.startColId);
            droppedRestartCols.delete(cell.startColId);
          }

          if (!skipCell) {
            collectStorySegments(
              ydoc,
              sheet,
              cell.storyId,
              tableGroup,
              cellProtected,
              storyGroupLabels,
              hfSectionNumbers,
              depth + 1,
              out,
              visitedStories,
            );
          }

          for (let c = 0; c < cellWrap.closeCount; c++) {
            cellControlLockStack.pop();
          }
        }

        for (let c = 0; c < rowWrap.closeCount; c++) {
          rowControlLockStack.pop();
        }
      }
    }
  }
}

/**
 * Collect searchable paragraph segments across all `myoxus:text-doc` stories in
 * reading order: `body` (including nested tables), `header:*`, `footer:*`,
 * `footnote:*`, `endnote:*`, and `textbox:*`.
 */
export function collectTextDocFindSegments(
  ydoc: Y.Doc,
  storyGroupLabels?: TextDocStoryGroupLabels,
): TextDocFindSegmentMeta[] {
  const sheet = getTextDocStyleSheet(ydoc);
  const hfSectionNumbers = buildHeaderFooterSectionNumbers(ydoc);
  const out: TextDocFindSegmentMeta[] = [];
  const visited = new Set<string>();

  collectStorySegments(
    ydoc,
    sheet,
    BODY_STORY_ID,
    null,
    false,
    storyGroupLabels,
    hfSectionNumbers,
    0,
    out,
    visited,
  );

  const stories = getTextDocStories(ydoc);
  if (!stories) return out;

  const secondaryIds: string[] = [];
  stories.forEach((rawStory, storyId) => {
    if (storyId === BODY_STORY_ID || visited.has(storyId)) return;
    const rawKind =
      rawStory instanceof Y.Map ? rawStory.get("kind") : undefined;
    if (rawKind === "cell") return;
    secondaryIds.push(storyId);
  });

  const priority = (id: string): number => {
    if (id.startsWith(HEADER_STORY_PREFIX)) return 1;
    if (id.startsWith(FOOTER_STORY_PREFIX)) return 2;
    if (id.startsWith(FOOTNOTE_STORY_PREFIX)) return 3;
    if (id.startsWith(ENDNOTE_STORY_PREFIX)) return 4;
    if (id.startsWith(TEXTBOX_STORY_PREFIX)) return 5;
    return 6;
  };
  secondaryIds.sort((a, b) => {
    const diff = priority(a) - priority(b);
    return diff !== 0 ? diff : compareStoryIdNatural(a, b);
  });

  for (const sid of secondaryIds) {
    collectStorySegments(
      ydoc,
      sheet,
      sid,
      null,
      false,
      storyGroupLabels,
      hfSectionNumbers,
      0,
      out,
      visited,
    );
  }

  return out;
}

function collectNestedCellStoryIds(
  ydoc: Y.Doc,
  storyId: string,
  out: Set<string>,
  depth = 0,
): void {
  if (depth > TEXT_DOC_MAX_TABLE_DEPTH || out.has(storyId)) return;
  out.add(storyId);
  for (const blk of listOrderedStoryBlocks(ydoc, storyId)) {
    if (blk.kind !== "table") continue;
    const snap = readTableSnapshot(ydoc, storyId, blk.blockId);
    if (!snap) continue;
    for (const row of snap.rows) {
      for (const cell of snap.cellsByRow.get(row.rowId) ?? []) {
        collectNestedCellStoryIds(ydoc, cell.storyId, out, depth + 1);
      }
    }
  }
}

function resolveTableCellsSelectionStories(
  ydoc: Y.Doc,
  sel: Extract<TextDocSelection, { kind: "tableCells" }>,
): Set<string> {
  const allowed = new Set<string>();
  const snap = readTableSnapshot(ydoc, sel.storyId, sel.tableBlockId);
  if (!snap) return allowed;

  const rowIdx = new Map<string, number>();
  snap.rows.forEach((r, idx) => rowIdx.set(r.rowId, idx));
  const colIdx = new Map<string, number>();
  snap.gridCols.forEach((c, idx) => colIdx.set(c.colId, idx));

  const r1 = rowIdx.get(sel.startRowId);
  const r2 = rowIdx.get(sel.endRowId);
  const c1 = colIdx.get(sel.startColId);
  const c2 = colIdx.get(sel.endColId);
  if (
    r1 === undefined ||
    r2 === undefined ||
    c1 === undefined ||
    c2 === undefined
  ) {
    return allowed;
  }

  const minR = Math.min(r1, r2);
  const maxR = Math.max(r1, r2);
  const minC = Math.min(c1, c2);
  const maxC = Math.max(c1, c2);

  for (let r = minR; r <= maxR; r++) {
    const row = snap.rows[r];
    if (!row) continue;
    for (const cell of snap.cellsByRow.get(row.rowId) ?? []) {
      if (cell.endColIndex < minC || cell.startColIndex > maxC) continue;
      collectNestedCellStoryIds(ydoc, cell.storyId, allowed, 0);
    }
  }
  return allowed;
}

/**
 * Snapshot a `Y.Text`'s delta spans once before a descending batch replacement
 * loop so slice verification and attribute lookup stay `O(ops + M)` instead of
 * quadratic `O(M * ops)`.
 */
function buildWordDeltaSpans(yText: Y.Text): WordDeltaSpan[] {
  const spans: WordDeltaSpan[] = [];
  let cursor = 0;
  for (const op of yText.toDelta() as TextDocTextDeltaOp[]) {
    const attrs = op.attributes as Record<string, unknown> | undefined;
    if (typeof op.insert === "string") {
      const len = op.insert.length;
      spans.push({
        start: cursor,
        end: cursor + len,
        text: op.insert,
        deleted: isDeletedAttr(attrs),
        attributes: attrs,
      });
      cursor += len;
    } else {
      spans.push({
        start: cursor,
        end: cursor + 1,
        text: null,
        deleted: isDeletedAttr(attrs),
        attributes: attrs,
      });
      cursor += 1;
    }
  }
  return spans;
}

function findSpanIndexAt(
  spans: readonly WordDeltaSpan[],
  offset: number,
): number {
  let lo = 0;
  let hi = spans.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const span = spans[mid];
    if (offset < span.start) {
      hi = mid - 1;
    } else if (offset >= span.end) {
      lo = mid + 1;
    } else {
      return mid;
    }
  }
  return -1;
}

function readSpanSlice(
  spans: readonly WordDeltaSpan[],
  start: number,
  end: number,
): string | null {
  if (start < 0 || end < start) return null;
  if (start === end) return "";
  const firstIdx = findSpanIndexAt(spans, start);
  if (firstIdx < 0) return null;
  let out = "";
  for (let i = firstIdx; i < spans.length; i++) {
    const span = spans[i];
    if (span.start >= end) break;
    if (span.text === null || span.deleted) {
      return null;
    }
    const s = Math.max(start, span.start) - span.start;
    const e = Math.min(end, span.end) - span.start;
    out += span.text.slice(s, e);
  }
  return out.length === end - start ? out : null;
}

/**
 * Extract clean formatting attributes at `offset` for untracked or tracked
 * replacement: strips TextDoc revision markers (`ins`, `del`, `fmtChange`).
 * Returning a plain object (even `{}`) ensures `yText.insert(pos, text, attrs)`
 * never inherits adjacent attributes (such as `ins`/`del`) from `offset - 1`.
 */
function extractWordReplaceAttrs(
  spans: readonly WordDeltaSpan[],
  offset: number,
): Record<string, unknown> {
  const clean: Record<string, unknown> = {};
  const idx = findSpanIndexAt(spans, offset);
  const current = idx >= 0 ? spans[idx].attributes : undefined;
  if (current) {
    for (const [k, v] of Object.entries(current)) {
      if (
        (REVISION_ATTR_KEYS as readonly string[]).includes(k) ||
        v === undefined ||
        v === null
      ) {
        continue;
      }
      clean[k] = structuredClone(v);
    }
  }
  return clean;
}

/**
 * Host-neutral `FindReplaceController` implementation for `myoxus:text-doc`
 * documents (`WD-07d`). Plugs directly into the shared `FindReplaceSidecard`
 * without requiring `EditorScope` or a Virgultum `Store`.
 */
export class TextDocFindReplaceController implements FindReplaceController {
  readonly active$ = new LiveData<boolean>(false);
  readonly query$ = new LiveData<string>("");
  readonly replacement$ = new LiveData<string>("");
  readonly options$ = new LiveData<FindOptions>(DEFAULT_FIND_OPTIONS);
  readonly hasSelection$ = new LiveData<boolean>(false);
  readonly matches$ = new LiveData<readonly FindMatch[]>([]);
  readonly capped$ = new LiveData<boolean>(false);
  readonly activeIndex$ = new LiveData<number>(-1);
  readonly regexError$ = new LiveData<string | null>(null);
  readonly replaceExpanded$ = new LiveData<boolean>(false);
  readonly readonlyNotice$ = new LiveData<boolean>(false);
  readonly focusRequest$ = new LiveData<FindFocusRequest>({
    target: "find",
    seq: 0,
  });

  private readonly session: TextDocSession;
  private readonly isReadonlyFn: () => boolean;
  private readonly revisionActorOption?:
    TextDocRevisionActor | (() => TextDocRevisionActor | null);
  private readonly storyGroupLabelsOption?:
    TextDocStoryGroupLabels | (() => TextDocStoryGroupLabels);
  private readonly onJumpToMatch?: (location: TextDocFindMatchLocation) => void;
  private readonly onRestoreFocus?: () => void;
  private readonly maxMatches: number;
  private latestSelectionScope: TextDocSelectionScope | null = null;
  private lockedSelectionScope: TextDocSelectionScope | null = null;
  private lastObservedSelection: TextDocSelection | null = null;
  private segmentMetaById = new Map<string, TextDocFindSegmentMeta>();
  private activeAnchor: {
    readonly segmentId: string;
    readonly yText: Y.Text;
    readonly relPos: Y.RelativePosition;
    readonly fallbackStart: number;
  } | null = null;
  private detachListeners: (() => void) | null = null;
  private debounceTimer: ReturnType<typeof setTimeout> | null = null;
  private pendingJumpOnActivate = false;
  private disposed = false;

  constructor(options: TextDocFindReplaceControllerOptions) {
    this.session = options.session;
    this.isReadonlyFn = options.isReadonly ?? (() => this.session.readonly);
    this.revisionActorOption = options.revisionActor;
    this.storyGroupLabelsOption = options.storyGroupLabels;
    this.onJumpToMatch = options.onJumpToMatch;
    this.onRestoreFocus = options.onRestoreFocus;
    this.maxMatches = options.maxMatches ?? MAX_FIND_MATCHES;
  }

  get activeMatchLocation(): TextDocFindMatchLocation | null {
    const idx = this.activeIndex$.value;
    const match = this.matches$.value[idx];
    if (!match) return null;
    const meta = this.segmentMetaById.get(match.segment.id);
    if (!meta) return null;
    return {
      match,
      storyId: meta.storyId,
      blockId: meta.blockId,
      start: match.start,
      end: match.end,
    };
  }

  restoreFocus(): void {
    if (this.disposed) return;
    this.onRestoreFocus?.();
  }

  activate(options?: {
    isJournal?: boolean;
    query?: string;
    expandReplace?: boolean;
    jump?: boolean;
    resetOptions?: boolean;
  }): void {
    if (this.disposed) return;
    const wasActive = this.active$.value;
    this.active$.next(true);
    this.attachListeners();

    if (options?.resetOptions) {
      this.options$.next({ ...DEFAULT_FIND_OPTIONS });
      this.lockedSelectionScope = null;
    }
    this.refreshSelectionAvailability({ preserveLastWhenEmpty: true });

    if (options?.query !== undefined) {
      this.query$.next(options.query);
    }
    if (options?.expandReplace !== undefined) {
      if (options.expandReplace && this.isReadonlyFn()) {
        this.replaceExpanded$.next(false);
        this.readonlyNotice$.next(true);
      } else {
        this.replaceExpanded$.next(options.expandReplace);
        if (!options.expandReplace) {
          this.readonlyNotice$.next(false);
        }
      }
    }

    const shouldJump = Boolean(options?.jump || this.pendingJumpOnActivate);
    this.pendingJumpOnActivate = false;
    this.clearDebounceTimer();
    this.recompute({
      preserveAnchor: wasActive && options?.query === undefined,
    });
    if (shouldJump && this.matches$.value.length > 0) {
      this.emitJump();
    }
  }

  deactivate(): void {
    this.active$.next(false);
    this.detachAllListeners();
    this.clearDebounceTimer();
    this.pendingJumpOnActivate = false;
    this.activeAnchor = null;
    this.latestSelectionScope = null;
    this.lockedSelectionScope = null;
    this.lastObservedSelection = null;
    this.segmentMetaById.clear();
    this.query$.next("");
    this.replaceExpanded$.next(false);
    this.readonlyNotice$.next(false);
    this.hasSelection$.next(false);
    if (this.options$.value.inSelection) {
      this.options$.next({ ...this.options$.value, inSelection: false });
    }
    this.matches$.next([]);
    this.capped$.next(false);
    this.activeIndex$.next(-1);
    this.regexError$.next(null);
  }

  dispose(): void {
    this.disposed = true;
    this.deactivate();
  }

  syncContext(_context: { isJournal?: boolean }): void {
    // Word documents are never journals; no mode context to sync.
  }

  setQuery(query: string, opts?: { jump?: boolean }): void {
    if (this.disposed) return;
    this.query$.next(query);
    if (!this.active$.value) {
      if (opts?.jump) {
        this.pendingJumpOnActivate = true;
      }
      return;
    }
    this.clearDebounceTimer();
    this.recompute({ preserveAnchor: false });
    if (opts?.jump && this.matches$.value.length > 0) {
      this.emitJump();
    }
  }

  setReplacement(replacement: string): void {
    if (this.disposed) return;
    this.replacement$.next(replacement);
  }

  toggleOption(key: keyof FindOptions): void {
    if (this.disposed) return;
    const current = this.options$.value;
    const nextValue = !current[key];
    if (key === "inSelection") {
      if (nextValue) {
        const scope = this.refreshSelectionAvailability({
          preserveLastWhenEmpty: true,
        });
        if (!scope) {
          return;
        }
        this.lockedSelectionScope = scope;
      } else {
        this.lockedSelectionScope = null;
      }
    }
    this.options$.next({ ...current, [key]: nextValue });
    if (!this.active$.value) return;
    this.clearDebounceTimer();
    this.recompute({ preserveAnchor: true });
  }

  setReplaceExpanded(expanded: boolean): void {
    if (this.disposed) return;
    if (expanded && this.isReadonlyFn()) {
      this.replaceExpanded$.next(false);
      this.readonlyNotice$.next(true);
      return;
    }
    this.replaceExpanded$.next(expanded);
    if (expanded) {
      this.readonlyNotice$.next(false);
    }
  }

  next(): void {
    if (this.disposed) return;
    const total = this.matches$.value.length;
    if (total === 0) return;
    const current = this.activeIndex$.value;
    const nextIndex = current < 0 ? 0 : (current + 1) % total;
    this.selectIndex(nextIndex, { jump: true });
  }

  previous(): void {
    if (this.disposed) return;
    const total = this.matches$.value.length;
    if (total === 0) return;
    const current = this.activeIndex$.value;
    const prevIndex = current <= 0 ? total - 1 : current - 1;
    this.selectIndex(prevIndex, { jump: true });
  }

  selectIndex(index: number, opts?: { jump?: boolean }): void {
    if (this.disposed) return;
    const matches = this.matches$.value;
    if (matches.length === 0) {
      this.activeIndex$.next(-1);
      this.activeAnchor = null;
      return;
    }
    const clamped = Math.max(
      0,
      Math.min(matches.length - 1, Math.floor(index)),
    );
    this.activeIndex$.next(clamped);
    this.captureAnchorForMatch(matches[clamped]);
    if (opts?.jump !== false) {
      this.emitJump();
    }
  }

  selectFirstInBlock(blockId: string, opts?: { jump?: boolean }): boolean {
    if (this.disposed) return false;
    const idx = this.matches$.value.findIndex(
      (m) => m.segment.blockId === blockId,
    );
    if (idx < 0) return false;
    this.selectIndex(idx, opts);
    return true;
  }

  selectFirstBodyMatch(opts?: { jump?: boolean }): boolean {
    if (this.disposed) return false;
    const idx = this.matches$.value.findIndex((m) => !m.isTitle);
    if (idx < 0) return false;
    this.selectIndex(idx, opts);
    return true;
  }

  replaceActive(): ReplaceSummary {
    if (this.disposed) {
      return {
        replacedCount: 0,
        skippedProtectedCount: 0,
        skippedReadonlyCount: 0,
      };
    }
    const previousMatches = this.matches$.value;
    const previousIndex = this.activeIndex$.value;
    const match = previousMatches[previousIndex];
    if (!match) {
      return {
        replacedCount: 0,
        skippedProtectedCount: 0,
        skippedReadonlyCount: 0,
      };
    }

    const beforeSegments = new Set<string>();
    for (let i = 0; i < previousIndex; i++) {
      beforeSegments.add(previousMatches[i].segment.id);
    }

    const endBlockLenBefore = this.measureSelectionEndBlockLength();
    const { summary, singleNextMinStart } = this.applyWordReplacements([match]);

    if (summary.replacedCount === 0 && summary.skippedProtectedCount > 0) {
      const nextEditable = this.findNextEditableIndex(
        previousMatches,
        previousIndex + 1,
      );
      if (nextEditable >= 0) {
        this.selectIndex(nextEditable, { jump: true });
      }
      return summary;
    }

    if (summary.replacedCount > 0) {
      this.adjustSelectionEndOffset(endBlockLenBefore);
      this.clearDebounceTimer();
      const minStart = singleNextMinStart ?? match.end;
      this.recompute({
        preserveAnchor: false,
        preferredIndexResolver: (nextMatches) =>
          this.findNextMatchAfterReplacement(
            nextMatches,
            match.segment.id,
            minStart,
            beforeSegments,
          ),
      });
      if (this.matches$.value.length > 0) {
        this.emitJump();
      }
      return summary;
    }

    // Stale match (e.g. concurrent edit during debounce window): refresh now.
    if (summary.skippedReadonlyCount === 0) {
      this.clearDebounceTimer();
      this.recompute({ preserveAnchor: true });
    }
    return summary;
  }

  replaceAll(): ReplaceSummary {
    if (this.disposed) {
      return {
        replacedCount: 0,
        skippedProtectedCount: 0,
        skippedReadonlyCount: 0,
      };
    }
    const matches = this.matches$.value;
    if (matches.length === 0 || this.capped$.value) {
      return {
        replacedCount: 0,
        skippedProtectedCount: 0,
        skippedReadonlyCount: 0,
      };
    }

    const endBlockLenBefore = this.measureSelectionEndBlockLength();
    const { summary } = this.applyWordReplacements(matches);

    if (summary.replacedCount > 0) {
      this.adjustSelectionEndOffset(endBlockLenBefore);
      this.clearDebounceTimer();
      this.recompute({ preserveAnchor: false });
    } else if (
      summary.skippedReadonlyCount === 0 &&
      summary.skippedProtectedCount === 0
    ) {
      this.clearDebounceTimer();
      this.recompute({ preserveAnchor: true });
    }
    return summary;
  }

  refreshSelectionAvailability(opts?: {
    preserveLastWhenEmpty?: boolean;
  }): TextDocSelectionScope | null {
    if (this.disposed) return null;
    const sel = this.session.selection;
    this.lastObservedSelection = sel;

    if (sel && sel.kind === "text" && !isCollapsedWordSelection(sel)) {
      const normalized = normalizeTextSelectionOrder(this.session.ydoc, sel);
      this.latestSelectionScope = {
        kind: "text",
        storyId: sel.storyId,
        startBlockId: normalized.start.blockId,
        startOffset: normalized.start.offset,
        endBlockId: normalized.end.blockId,
        endOffset: normalized.end.offset,
      };
      this.hasSelection$.next(true);
      return this.latestSelectionScope;
    }

    if (sel && sel.kind === "tableCells") {
      const allowedStoryIds = resolveTableCellsSelectionStories(
        this.session.ydoc,
        sel,
      );
      if (allowedStoryIds.size > 0) {
        this.latestSelectionScope = { kind: "tableCells", allowedStoryIds };
        this.hasSelection$.next(true);
        return this.latestSelectionScope;
      }
    }

    if (!opts?.preserveLastWhenEmpty) {
      this.latestSelectionScope = null;
    }
    this.hasSelection$.next(this.latestSelectionScope !== null);
    return this.latestSelectionScope;
  }

  showReadonlyNotice(): void {
    this.readonlyNotice$.next(true);
  }

  clearReadonlyNotice(): void {
    this.readonlyNotice$.next(false);
  }

  requestFocus(target: "find" | "replace"): void {
    if (this.disposed) return;
    this.focusRequest$.next({
      target,
      seq: this.focusRequest$.value.seq + 1,
    });
  }

  /**
   * Read the live `storyId` and `blockId` for any match emitted by `matches$`
   * (used by `story-decorations/find-replace.ts` to project canvas highlights).
   */
  resolveMatchLocation(match: FindMatch): TextDocFindMatchLocation | null {
    const meta = this.segmentMetaById.get(match.segment.id);
    if (!meta) return null;
    return {
      match,
      storyId: meta.storyId,
      blockId: meta.blockId,
      start: match.start,
      end: match.end,
    };
  }

  /**
   * Read-only pre-flight check for `?find=` search handoffs: returns `true`
   * iff `query` matches at least one live run across any Word document story
   * under default literal case-insensitive options, without mutating state.
   */
  hasSearchHandoffMatch(query: string): boolean {
    if (this.disposed) return false;
    if (!query.trim()) return false;
    const compiled = compileMatcher(query, DEFAULT_FIND_OPTIONS);
    if (compiled.error !== null) return false;
    const segments = collectTextDocFindSegments(this.session.ydoc);
    for (const meta of segments) {
      const runs = extractWordSearchableRuns(meta.yText);
      for (const run of runs) {
        if (run.text.length === 0) continue;
        compiled.regex.lastIndex = 0;
        if (compiled.regex.test(run.text)) {
          return true;
        }
      }
    }
    return false;
  }

  /**
   * Re-project localized story group labels on open matches (e.g. after a
   * dynamic UI language change) while preserving the active match anchor.
   */
  refreshLabels(): void {
    if (this.disposed || !this.active$.value || !this.query$.value) return;
    this.clearDebounceTimer();
    this.recompute({ preserveAnchor: true });
  }

  private resolveStoryGroupLabels(): TextDocStoryGroupLabels | undefined {
    if (!this.storyGroupLabelsOption) return undefined;
    if (typeof this.storyGroupLabelsOption === "function") {
      return this.storyGroupLabelsOption();
    }
    return this.storyGroupLabelsOption;
  }

  private resolveRevisionActor(): TextDocRevisionActor | null {
    if (!this.revisionActorOption) return null;
    if (typeof this.revisionActorOption === "function") {
      return this.revisionActorOption();
    }
    return this.revisionActorOption;
  }

  private clearDebounceTimer(): void {
    if (this.debounceTimer) {
      clearTimeout(this.debounceTimer);
      this.debounceTimer = null;
    }
  }

  private attachListeners(): void {
    if (this.detachListeners) return;
    const onTransaction = (txn: Y.Transaction) => {
      if (
        this.disposed ||
        !this.active$.value ||
        !this.query$.value ||
        txn.changed.size === 0
      ) {
        return;
      }
      this.clearDebounceTimer();
      this.debounceTimer = setTimeout(() => {
        this.debounceTimer = null;
        if (!this.disposed && this.active$.value) {
          this.recompute({ preserveAnchor: true });
        }
      }, REINDEX_DEBOUNCE_MS);
    };
    this.session.ydoc.on("afterTransaction", onTransaction);

    const unsubSession = this.session.subscribe(() => {
      if (this.disposed || !this.active$.value) return;
      if (this.session.selection === this.lastObservedSelection) return;
      // Preserve the active locked search scope while `inSelection` is enabled;
      // otherwise track live selection updates (including collapse -> false).
      if (!this.options$.value.inSelection) {
        this.refreshSelectionAvailability({ preserveLastWhenEmpty: false });
      } else {
        this.lastObservedSelection = this.session.selection;
      }
    });

    this.detachListeners = () => {
      this.session.ydoc.off("afterTransaction", onTransaction);
      unsubSession();
      this.clearDebounceTimer();
    };
  }

  private detachAllListeners(): void {
    this.detachListeners?.();
    this.detachListeners = null;
  }

  private recompute(opts: {
    preserveAnchor: boolean;
    preferredIndexResolver?: (matches: readonly FindMatch[]) => number;
  }): void {
    const query = this.query$.value;
    const options = this.options$.value;
    if (!query) {
      this.segmentMetaById.clear();
      this.matches$.next([]);
      this.capped$.next(false);
      this.activeIndex$.next(-1);
      this.regexError$.next(null);
      this.activeAnchor = null;
      return;
    }

    const compiled = compileMatcher(query, options);
    if (compiled.error !== null) {
      this.matches$.next([]);
      this.capped$.next(false);
      this.activeIndex$.next(-1);
      this.regexError$.next(compiled.error);
      this.activeAnchor = null;
      return;
    }

    this.regexError$.next(null);
    const segments = collectTextDocFindSegments(
      this.session.ydoc,
      this.resolveStoryGroupLabels(),
    );
    this.segmentMetaById = new Map(segments.map((s) => [s.segment.id, s]));
    const { intervalsBySeg: lockedBySeg, lockedStoryIds } =
      buildLockedControlIndex(this.session.ydoc);

    const selectionFilter =
      options.inSelection && this.lockedSelectionScope
        ? this.buildSelectionPredicate(segments, this.lockedSelectionScope)
        : null;

    const matches: FindMatch[] = [];
    let capped = false;

    outer: for (const meta of segments) {
      const runs = extractWordSearchableRuns(meta.yText);
      const lockedIntervals = lockedBySeg.get(meta.segment.id);
      const storyLocked = lockedStoryIds.has(meta.storyId);
      for (const run of runs) {
        if (run.text.length === 0) continue;
        compiled.regex.lastIndex = 0;

        while (true) {
          const exec = compiled.regex.exec(run.text);
          if (!exec) break;

          const matchedText = exec[0];
          const runStart = exec.index;
          const runEnd = runStart + matchedText.length;

          if (matchedText.length === 0) {
            if (compiled.regex.lastIndex >= run.text.length) break;
            const cp = run.text.codePointAt(compiled.regex.lastIndex) ?? 0;
            compiled.regex.lastIndex += cp > 0xffff ? 2 : 1;
            continue;
          }

          if (
            options.wholeWord &&
            !passesWholeWordBoundary(run.text, runStart, runEnd)
          ) {
            continue;
          }

          const start = run.start + runStart;
          const end = run.start + runEnd;

          if (selectionFilter && !selectionFilter(meta, start, end)) {
            continue;
          }

          if (matches.length >= this.maxMatches) {
            capped = true;
            break outer;
          }

          const isProtected =
            meta.segment.protected ||
            storyLocked ||
            (lockedIntervals !== undefined &&
              lockedIntervals.some((iv) => start < iv.end && end > iv.start));

          matches.push({
            id: `${meta.segment.id}@${start}:${end}`,
            segment: meta.segment,
            start,
            end,
            text: matchedText,
            groups: options.useRegex ? exec.slice(1) : undefined,
            protected: isProtected,
            isTitle: false,
          });
        }
      }
    }

    this.matches$.next(matches);
    this.capped$.next(capped);

    if (matches.length === 0) {
      this.activeIndex$.next(-1);
      this.activeAnchor = null;
      return;
    }

    if (opts.preferredIndexResolver) {
      const resolved = opts.preferredIndexResolver(matches);
      const idx = resolved >= 0 ? Math.min(resolved, matches.length - 1) : 0;
      this.activeIndex$.next(idx);
      this.captureAnchorForMatch(matches[idx]);
      return;
    }

    if (opts.preserveAnchor && this.activeAnchor) {
      const resolvedIdx = this.resolveAnchoredMatchIndex(matches);
      this.activeIndex$.next(resolvedIdx);
      this.captureAnchorForMatch(matches[resolvedIdx]);
    } else {
      this.activeIndex$.next(0);
      this.captureAnchorForMatch(matches[0]);
    }
  }

  private buildSelectionPredicate(
    segments: readonly TextDocFindSegmentMeta[],
    scope: TextDocSelectionScope,
  ): (meta: TextDocFindSegmentMeta, start: number, end: number) => boolean {
    if (scope.kind === "tableCells") {
      return (meta) => scope.allowedStoryIds.has(meta.storyId);
    }

    // Locate start & end directly in the full reading-order segments array so
    // tables (whose cells use `cell:*` stories) sitting between startBlockId
    // and endBlockId in the same enclosing story are cleanly included.
    const startIdx = segments.findIndex(
      (s) => s.storyId === scope.storyId && s.blockId === scope.startBlockId,
    );
    const endIdx = segments.findIndex(
      (s) => s.storyId === scope.storyId && s.blockId === scope.endBlockId,
    );
    if (startIdx === -1 || endIdx === -1 || endIdx < startIdx) {
      return () => false;
    }
    const indexBySegId = new Map<string, number>();
    for (let i = startIdx; i <= endIdx; i++) {
      indexBySegId.set(segments[i].segment.id, i);
    }

    return (meta, start, end) => {
      const idx = indexBySegId.get(meta.segment.id);
      if (idx === undefined) return false;
      if (idx === startIdx && start < scope.startOffset) return false;
      if (idx === endIdx && end > scope.endOffset) return false;
      return true;
    };
  }

  private measureSelectionEndBlockLength(): number | null {
    if (!this.options$.value.inSelection) return null;
    if (
      !this.lockedSelectionScope ||
      this.lockedSelectionScope.kind !== "text"
    ) {
      return null;
    }
    const segId = `word:${this.lockedSelectionScope.storyId}:${this.lockedSelectionScope.endBlockId}`;
    const meta = this.segmentMetaById.get(segId);
    return meta ? meta.yText.length : null;
  }

  private adjustSelectionEndOffset(lengthBefore: number | null): void {
    if (
      lengthBefore === null ||
      !this.options$.value.inSelection ||
      !this.lockedSelectionScope ||
      this.lockedSelectionScope.kind !== "text"
    ) {
      return;
    }
    const segId = `word:${this.lockedSelectionScope.storyId}:${this.lockedSelectionScope.endBlockId}`;
    const meta = this.segmentMetaById.get(segId);
    if (!meta) return;
    const delta = meta.yText.length - lengthBefore;
    if (delta === 0) return;
    const minEnd =
      this.lockedSelectionScope.startBlockId ===
      this.lockedSelectionScope.endBlockId
        ? this.lockedSelectionScope.startOffset
        : 0;
    this.lockedSelectionScope.endOffset = Math.max(
      minEnd,
      this.lockedSelectionScope.endOffset + delta,
    );
  }

  private findNextMatchAfterReplacement(
    matches: readonly FindMatch[],
    replacedSegmentId: string,
    minStart: number,
    beforeSegments: ReadonlySet<string>,
  ): number {
    if (matches.length === 0) return -1;
    for (let i = 0; i < matches.length; i++) {
      const m = matches[i];
      if (m.segment.id === replacedSegmentId) {
        if (m.start >= minStart) return i;
      } else if (!beforeSegments.has(m.segment.id)) {
        return i;
      }
    }
    return 0;
  }

  private findNextEditableIndex(
    matches: readonly FindMatch[],
    startFrom: number,
  ): number {
    if (matches.length === 0) return -1;
    for (let offset = 0; offset < matches.length; offset++) {
      const idx = (startFrom + offset) % matches.length;
      if (!matches[idx]?.protected) return idx;
    }
    return -1;
  }

  private captureAnchorForMatch(match: FindMatch | undefined): void {
    if (!match?.segment.yText) {
      this.activeAnchor = null;
      return;
    }
    const yText = match.segment.yText;
    try {
      const clamped = Math.max(0, Math.min(yText.length, match.start));
      this.activeAnchor = {
        segmentId: match.segment.id,
        yText,
        relPos: Y.createRelativePositionFromTypeIndex(yText, clamped),
        fallbackStart: match.start,
      };
    } catch {
      this.activeAnchor = null;
    }
  }

  private resolveAnchoredMatchIndex(matches: readonly FindMatch[]): number {
    const anchor = this.activeAnchor;
    if (!anchor) return 0;
    let targetStart = anchor.fallbackStart;
    try {
      const abs = Y.createAbsolutePositionFromRelativePosition(
        anchor.relPos,
        this.session.ydoc,
      );
      if (abs && abs.type === anchor.yText) {
        targetStart = abs.index;
      }
    } catch {
      targetStart = anchor.fallbackStart;
    }

    let bestIdx = -1;
    let bestDistance = Number.POSITIVE_INFINITY;
    for (let i = 0; i < matches.length; i++) {
      const m = matches[i];
      if (m.segment.id !== anchor.segmentId) continue;
      if (m.start === targetStart) return i;
      const dist = Math.abs(m.start - targetStart);
      if (dist < bestDistance) {
        bestDistance = dist;
        bestIdx = i;
      }
    }
    return bestIdx >= 0 ? bestIdx : 0;
  }

  private emitJump(): void {
    const loc = this.activeMatchLocation;
    if (loc) {
      this.onJumpToMatch?.(loc);
    }
  }

  private applyWordReplacements(matches: readonly FindMatch[]): {
    readonly summary: ReplaceSummary;
    readonly singleNextMinStart?: number;
  } {
    if (matches.length === 0) {
      return {
        summary: {
          replacedCount: 0,
          skippedProtectedCount: 0,
          skippedReadonlyCount: 0,
        },
      };
    }
    const ydoc = this.session.ydoc;
    if (
      this.isReadonlyFn() ||
      this.session.readonly ||
      isBodyEditBlockedByProtection(ydoc)
    ) {
      this.readonlyNotice$.next(true);
      return {
        summary: {
          replacedCount: 0,
          skippedProtectedCount: 0,
          skippedReadonlyCount: matches.length,
        },
      };
    }

    const trackEnabled = isTrackChangesEnabled(ydoc);
    const trackLocked = isTrackChangesLocked(ydoc);
    const actor = this.resolveRevisionActor();
    if ((trackEnabled || trackLocked) && !actor) {
      this.readonlyNotice$.next(true);
      return {
        summary: {
          replacedCount: 0,
          skippedProtectedCount: 0,
          skippedReadonlyCount: matches.length,
        },
      };
    }
    const useTracked = (trackEnabled || trackLocked) && actor !== null;

    const grouped = new Map<string, FindMatch[]>();
    let skippedProtectedCount = 0;
    for (const match of matches) {
      if (match.protected) {
        skippedProtectedCount += 1;
        continue;
      }
      const list = grouped.get(match.segment.id);
      if (list) list.push(match);
      else grouped.set(match.segment.id, [match]);
    }

    if (grouped.size === 0) {
      return {
        summary: {
          replacedCount: 0,
          skippedProtectedCount,
          skippedReadonlyCount: 0,
        },
      };
    }

    const replacement = this.replacement$.value;
    const options = this.options$.value;
    let replacedCount = 0;
    let singleNextMinStart: number | undefined;
    let batchInsRevId: string | undefined;
    let batchDelRevId: string | undefined;

    this.session.undoController.stopCapturing();
    this.session.transactLocal(() => {
      for (const [segId, segMatches] of grouped.entries()) {
        const meta = this.segmentMetaById.get(segId);
        const yText = meta?.yText ?? segMatches[0]?.segment.yText;
        if (!yText || !meta) continue;

        // Snapshot delta spans ONCE per segment before descending mutations
        // (descending offsets never invalidate earlier span offsets).
        const spans = buildWordDeltaSpans(yText);
        const sorted = [...segMatches].sort((a, b) => b.start - a.start);
        let lastStart = Number.POSITIVE_INFINITY;

        for (const match of sorted) {
          if (match.end > lastStart) continue;
          const length = match.end - match.start;
          if (length <= 0) continue;

          // Verify live slice matches verbatim and contains no embed or `del` run.
          const liveSlice = readSpanSlice(spans, match.start, match.end);
          if (liveSlice !== match.text) continue;

          const cleanNext = computeReplacementText(
            match,
            replacement,
            options,
          ).replaceAll("\uFFFC", "");

          const cleanAttrs = extractWordReplaceAttrs(spans, match.start);
          if (useTracked && actor) {
            if (cleanNext.length > 0) {
              const insRes = trackedInsertText(
                ydoc,
                meta.storyId,
                meta.blockId,
                match.start,
                cleanNext,
                Object.keys(cleanAttrs).length > 0
                  ? (cleanAttrs as TextDocCharProps)
                  : undefined,
                actor,
                {
                  origin: this.session.localOrigin,
                  trackChanges: true,
                  ...(batchInsRevId ? { revId: batchInsRevId } : {}),
                },
              );
              if (insRes.revId) batchInsRevId = insRes.revId;
            }
            const delRes = trackedDeleteRange(
              ydoc,
              meta.storyId,
              meta.blockId,
              match.start + cleanNext.length,
              length,
              actor,
              {
                origin: this.session.localOrigin,
                trackChanges: true,
                ...(batchDelRevId ? { revId: batchDelRevId } : {}),
              },
            );
            if (delRes.revId) batchDelRevId = delRes.revId;
            if (matches.length === 1) {
              singleNextMinStart =
                match.start +
                cleanNext.length +
                (delRes.deletedPhysically ? 0 : length);
            }
          } else {
            // Insert before delete so RelativePosition anchors survive.
            if (cleanNext.length > 0) {
              yText.insert(match.start, cleanNext, cleanAttrs);
            }
            yText.delete(match.start + cleanNext.length, length);
            if (matches.length === 1) {
              singleNextMinStart = match.start + cleanNext.length;
            }
          }

          lastStart = match.start;
          replacedCount += 1;
        }
      }
    });
    this.session.undoController.stopCapturing();

    return {
      summary: {
        replacedCount,
        skippedProtectedCount,
        skippedReadonlyCount: 0,
      },
      singleNextMinStart,
    };
  }
}
