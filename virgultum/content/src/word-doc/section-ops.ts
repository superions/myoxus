// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import { sanitizeWordFontName, sanitizeWordUrl } from "./sanitize";
import {
  BODY_STORY_ID,
  createWordDocId,
  ensureWordDocRoot,
  FOOTER_STORY_PREFIX,
  generateWordOrderKeyBetween,
  getStoryBlock,
  getStoryBlocksMap,
  getWordDocMeta,
  getWordDocStories,
  HEADER_STORY_PREFIX,
  insertParagraph,
  listOrderedStoryBlocks,
  splitParagraph,
  toPlainObject,
  type WordDocHeaderSet,
  type WordDocPropChange,
} from "./story-ops";
import { normalizeBorders, type WordDocBorders } from "./styles-ops";

export type WordDocSectionStart =
  "nextPage" | "continuous" | "evenPage" | "oddPage" | "nextColumn";

export type WordDocPageVAlign = "top" | "center" | "justify" | "bottom";

export type WordDocLineNumberRestart = "page" | "section" | "continuous";

export interface WordDocColumns {
  count: number;
  space: number;
  separator: boolean;
  widths: Array<[number, number]>;
}

export interface WordDocLineNumbering {
  countBy: number;
  start: number;
  distance: number;
  restart: WordDocLineNumberRestart;
}

export interface WordDocGrid {
  type: "default" | "lines" | "linesAndChars" | "snapToChars";
  linePitch: number;
  charSpace: number;
}

export interface WordDocNoteProps {
  pos?: "pageBottom" | "beneathText" | "sectEnd" | "docEnd";
  numFmt?: string;
  numStart?: number;
  numRestart?: "continuous" | "eachSect" | "eachPage";
}

export interface WordDocSectionModel {
  start: WordDocSectionStart;
  pageW: number;
  pageH: number;
  landscape: boolean;
  marginTop: number;
  marginBottom: number;
  marginLeft: number;
  marginRight: number;
  header: number;
  footer: number;
  headerGap?: number;
  footerGap?: number;
  gutter: number;
  columns: WordDocColumns;
  headers: WordDocHeaderSet;
  footers: WordDocHeaderSet;
  titlePage: boolean;
  pageNumStart: number | null;
  pageNumFormat: string;
  chapterStyle: number | null;
  chapterSep: string | null;
  pageNumSet?: boolean;
  lineNumbers: WordDocLineNumbering | null;
  valign: WordDocPageVAlign;
  formProt?: boolean | null;
  pageBorders: WordDocBorders | null;
  rtl: boolean;
  textDirection?: "horizontal" | "down" | "up";
  textDirectionSet?: boolean;
  fmtChange?: WordDocPropChange<WordDocSectionModel> | null;
  docGrid: WordDocGrid | null;
  footnotePr?: WordDocNoteProps;
  endnotePr?: WordDocNoteProps;
  paperSrcFirst: number | null;
  paperSrcOther: number | null;
  noEndnote: boolean | null;
  footnoteColumns: number | null;
  balanceColumns?: boolean | null;
}

export type WordDocPaperPresetName =
  | "Letter"
  | "Legal"
  | "Executive"
  | "A3"
  | "A4"
  | "A5"
  | "B4 (JIS)"
  | "B5 (JIS)"
  | "Tabloid"
  | "Statement"
  | "Envelope #10"
  | "Envelope DL";

export const WORD_DOC_PAPER_SIZES: Readonly<
  Record<WordDocPaperPresetName, readonly [number, number]>
> = {
  Letter: [612.0, 792.0],
  Legal: [612.0, 1008.0],
  Executive: [522.0, 756.0],
  A3: [841.89, 1190.55],
  A4: [595.28, 841.89],
  A5: [419.53, 595.28],
  "B4 (JIS)": [728.5, 1031.8],
  "B5 (JIS)": [515.9, 728.5],
  Tabloid: [792.0, 1224.0],
  Statement: [396.0, 612.0],
  "Envelope #10": [297.0, 684.0],
  "Envelope DL": [311.8, 623.6],
} as const;

export const DEFAULT_WORD_SECTION_PROPS: Readonly<WordDocSectionModel> = {
  start: "nextPage",
  pageW: 612.0,
  pageH: 792.0,
  landscape: false,
  marginTop: 72.0,
  marginBottom: 72.0,
  marginLeft: 72.0,
  marginRight: 72.0,
  header: 36.0,
  footer: 36.0,
  gutter: 0.0,
  columns: {
    count: 1,
    space: 36.0,
    separator: false,
    widths: [],
  },
  headers: {},
  footers: {},
  titlePage: false,
  pageNumStart: null,
  pageNumFormat: "decimal",
  chapterStyle: null,
  chapterSep: null,
  lineNumbers: null,
  valign: "top",
  pageBorders: null,
  rtl: false,
  docGrid: null,
  paperSrcFirst: null,
  paperSrcOther: null,
  noEndnote: null,
  footnoteColumns: null,
};

export interface WordDocSectionDescriptor {
  readonly sectionIndex: number;
  readonly terminatorBlockId: string | null;
  readonly blockIds: readonly string[];
  readonly props: WordDocSectionModel;
}

export interface WordDocInsertSectionBreakOptions {
  readonly start?: WordDocSectionStart;
  readonly splitAtOffset?: number;
  readonly rightBlockId?: string;
  readonly linkHeadersFootersToPrevious?: boolean;
}

export interface WordDocInsertSectionBreakResult {
  readonly terminatorBlockId: string;
  readonly followingSectionIndex: number;
  readonly newRightBlockId?: string;
}

export interface WordDocDeleteSectionBreakOptions {
  readonly preservePreviousSetup?: boolean;
  readonly removeEmptyTerminatorParagraph?: boolean;
  readonly pruneOrphanHeaderFooterStories?: boolean;
}

export interface WordDocPageSetupPatch {
  readonly start?: WordDocSectionStart;
  readonly paperSize?:
    | WordDocPaperPresetName
    | { readonly widthPt: number; readonly heightPt: number };
  readonly pageW?: number;
  readonly pageH?: number;
  readonly landscape?: boolean;
  readonly margins?: {
    readonly top?: number;
    readonly bottom?: number;
    readonly left?: number;
    readonly right?: number;
  };
  readonly marginTop?: number;
  readonly marginBottom?: number;
  readonly marginLeft?: number;
  readonly marginRight?: number;
  readonly header?: number;
  readonly footer?: number;
  readonly gutter?: number;
  readonly gutterAtTop?: boolean;
  readonly mirrorMargins?: boolean;
  readonly evenOddHeaders?: boolean;
  readonly columns?: Partial<WordDocColumns>;
  readonly valign?: WordDocPageVAlign;
  readonly lineNumbers?: Partial<WordDocLineNumbering> | null;
  readonly pageBorders?: WordDocBorders | null;
  readonly titlePage?: boolean;
  readonly pageNumStart?: number | null;
  readonly pageNumFormat?: string;
  readonly rtl?: boolean;
}

export interface WordDocPagePicture {
  readonly media: string;
  readonly fillType: string;
  readonly title: string;
}

export interface WordDocPageBackground {
  readonly pageColor?: readonly [number, number, number] | null;
  readonly pagePicture?: WordDocPagePicture | null;
}

export interface WordDocWatermark {
  readonly text: string;
  readonly font: string;
  readonly color: readonly [number, number, number];
  readonly diagonal: boolean;
  readonly semitransparent: boolean;
  readonly size?: readonly [number, number] | null;
}

export interface WordDocWatermarkInput {
  readonly text: string;
  readonly font?: string;
  readonly color?: readonly [number, number, number];
  readonly diagonal?: boolean;
  readonly semitransparent?: boolean;
  readonly size?: readonly [number, number] | null;
}

export type WordDocHeaderFooterKind = "header" | "footer";
export type WordDocHeaderFooterSlot = "default" | "first" | "even";

export interface WordDocLinkHeaderFooterOptions {
  readonly storyId?: string;
  readonly initialText?: string;
  readonly enableTitlePage?: boolean;
  readonly enableEvenOddHeaders?: boolean;
}

export interface WordDocUnlinkHeaderFooterOptions {
  readonly pruneIfUnused?: boolean;
}

function finiteOr(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function nonNegativeFinite(value: unknown, fallback: number): number {
  const num = finiteOr(value, fallback);
  return Math.max(0, num);
}

function clampPageDim(value: number, fallback: number): number {
  if (!Number.isFinite(value)) return fallback;
  return Math.max(72, Math.min(4000, value));
}

function normalizeHeaderSet(raw: unknown): WordDocHeaderSet {
  const obj = toPlainObject(raw);
  if (!obj) return {};
  const out: WordDocHeaderSet = {};
  if (typeof obj.default === "string" && obj.default.length > 0) {
    out.default = obj.default;
  }
  if (typeof obj.first === "string" && obj.first.length > 0) {
    out.first = obj.first;
  }
  if (typeof obj.even === "string" && obj.even.length > 0) {
    out.even = obj.even;
  }
  return out;
}

function normalizeColumns(raw: unknown): WordDocColumns {
  if (typeof raw === "number" && Number.isFinite(raw)) {
    return {
      count: Math.max(1, Math.min(45, Math.floor(raw))),
      space: 36,
      separator: false,
      widths: [],
    };
  }
  const obj = toPlainObject(raw);
  if (!obj) {
    return structuredClone(DEFAULT_WORD_SECTION_PROPS.columns);
  }
  const count = Math.max(1, Math.min(45, Math.floor(finiteOr(obj.count, 1))));
  const space = nonNegativeFinite(obj.space, 36);
  const separator = Boolean(obj.separator);
  const widths: Array<[number, number]> = [];
  if (Array.isArray(obj.widths)) {
    for (const item of obj.widths) {
      if (
        Array.isArray(item) &&
        item.length >= 2 &&
        typeof item[0] === "number" &&
        typeof item[1] === "number"
      ) {
        widths.push([
          Math.max(18, finiteOr(item[0], 72)),
          nonNegativeFinite(item[1], 0),
        ]);
      }
    }
  }
  return { count, space, separator, widths };
}

function normalizeLineNumbering(raw: unknown): WordDocLineNumbering | null {
  const obj = toPlainObject(raw);
  if (!obj) return null;
  const restart =
    obj.restart === "section" || obj.restart === "continuous"
      ? obj.restart
      : "page";
  return {
    countBy: Math.max(1, Math.floor(finiteOr(obj.countBy, 1))),
    start: Math.max(1, Math.floor(finiteOr(obj.start, 1))),
    distance: nonNegativeFinite(obj.distance, 0),
    restart,
  };
}

export function normalizeSectionProps(raw: unknown): WordDocSectionModel {
  const obj = toPlainObject(raw);
  if (!obj) return structuredClone(DEFAULT_WORD_SECTION_PROPS);

  const legacyMargins = toPlainObject(obj.margins);
  const start =
    obj.start === "continuous" ||
    obj.start === "evenPage" ||
    obj.start === "oddPage" ||
    obj.start === "nextColumn"
      ? obj.start
      : "nextPage";
  const valign =
    obj.valign === "center" ||
    obj.valign === "justify" ||
    obj.valign === "bottom"
      ? obj.valign
      : "top";

  const out: WordDocSectionModel = {
    start,
    pageW: clampPageDim(finiteOr(obj.pageW, 612), 612),
    pageH: clampPageDim(finiteOr(obj.pageH, 792), 792),
    landscape: Boolean(obj.landscape),
    marginTop: nonNegativeFinite(
      obj.marginTop ?? legacyMargins?.top,
      DEFAULT_WORD_SECTION_PROPS.marginTop,
    ),
    marginBottom: nonNegativeFinite(
      obj.marginBottom ?? legacyMargins?.bottom,
      DEFAULT_WORD_SECTION_PROPS.marginBottom,
    ),
    marginLeft: nonNegativeFinite(
      obj.marginLeft ?? legacyMargins?.left,
      DEFAULT_WORD_SECTION_PROPS.marginLeft,
    ),
    marginRight: nonNegativeFinite(
      obj.marginRight ?? legacyMargins?.right,
      DEFAULT_WORD_SECTION_PROPS.marginRight,
    ),
    header: nonNegativeFinite(obj.header, DEFAULT_WORD_SECTION_PROPS.header),
    footer: nonNegativeFinite(obj.footer, DEFAULT_WORD_SECTION_PROPS.footer),
    gutter: nonNegativeFinite(obj.gutter, 0),
    columns: normalizeColumns(obj.columns),
    headers: normalizeHeaderSet(obj.headers),
    footers: normalizeHeaderSet(obj.footers),
    titlePage: Boolean(obj.titlePage),
    pageNumStart:
      typeof obj.pageNumStart === "number" && Number.isFinite(obj.pageNumStart)
        ? Math.max(0, Math.floor(obj.pageNumStart))
        : null,
    pageNumFormat:
      typeof obj.pageNumFormat === "string" && obj.pageNumFormat.length > 0
        ? obj.pageNumFormat
        : "decimal",
    chapterStyle:
      typeof obj.chapterStyle === "number" ? obj.chapterStyle : null,
    chapterSep: typeof obj.chapterSep === "string" ? obj.chapterSep : null,
    lineNumbers: normalizeLineNumbering(obj.lineNumbers),
    valign,
    pageBorders:
      normalizeBorders(obj.pageBorders as WordDocBorders | undefined) ?? null,
    rtl: Boolean(obj.rtl),
    docGrid: (toPlainObject(obj.docGrid) as WordDocGrid | undefined) ?? null,
    paperSrcFirst:
      typeof obj.paperSrcFirst === "number" ? obj.paperSrcFirst : null,
    paperSrcOther:
      typeof obj.paperSrcOther === "number" ? obj.paperSrcOther : null,
    noEndnote: typeof obj.noEndnote === "boolean" ? obj.noEndnote : null,
    footnoteColumns:
      typeof obj.footnoteColumns === "number" ? obj.footnoteColumns : null,
  };

  if (typeof obj.headerGap === "number" && obj.headerGap > 0) {
    out.headerGap = obj.headerGap;
  }
  if (typeof obj.footerGap === "number" && obj.footerGap > 0) {
    out.footerGap = obj.footerGap;
  }
  if (obj.pageNumSet) out.pageNumSet = true;
  if (typeof obj.formProt === "boolean") out.formProt = obj.formProt;
  if (
    obj.textDirection === "down" ||
    obj.textDirection === "up" ||
    obj.textDirection === "horizontal"
  ) {
    out.textDirection = obj.textDirection;
  }
  if (obj.textDirectionSet) out.textDirectionSet = true;
  if (obj.fmtChange && typeof obj.fmtChange === "object") {
    out.fmtChange = structuredClone(
      obj.fmtChange,
    ) as WordDocPropChange<WordDocSectionModel>;
  }
  if (obj.footnotePr && typeof obj.footnotePr === "object") {
    out.footnotePr = structuredClone(obj.footnotePr) as WordDocNoteProps;
  }
  if (obj.endnotePr && typeof obj.endnotePr === "object") {
    out.endnotePr = structuredClone(obj.endnotePr) as WordDocNoteProps;
  }
  if (typeof obj.balanceColumns === "boolean") {
    out.balanceColumns = obj.balanceColumns;
  }

  return out;
}

function readLastSectionProps(ydoc: Y.Doc): WordDocSectionModel {
  const meta = getWordDocMeta(ydoc);
  if (!meta) return structuredClone(DEFAULT_WORD_SECTION_PROPS);
  return normalizeSectionProps(meta.get("lastSection"));
}

function writeLastSectionProps(
  ydoc: Y.Doc,
  props: WordDocSectionModel,
  origin?: unknown,
): void {
  ensureWordDocRoot(ydoc, origin);
  const meta = getWordDocMeta(ydoc);
  if (!meta) return;
  meta.set("lastSection", structuredClone(props));
}

function writeParaSectionProps(
  ydoc: Y.Doc,
  blockId: string,
  props: WordDocSectionModel | null,
): void {
  const blocksMap = getStoryBlocksMap(ydoc, BODY_STORY_ID);
  const rawBlock = blocksMap?.get(blockId);
  if (!(rawBlock instanceof Y.Map) || rawBlock.get("kind") !== "para") {
    throw new Error(`Body paragraph not found: ${blockId}`);
  }
  if (props === null) {
    rawBlock.delete("section");
  } else {
    rawBlock.set("section", structuredClone(props));
  }
}

/**
 * List all sections in document order along with the body block IDs belonging
 * to each section and each section's terminating paragraph (`null` for `meta.lastSection`).
 */
export function listDocumentSections(ydoc: Y.Doc): WordDocSectionDescriptor[] {
  const blocks = listOrderedStoryBlocks(ydoc, BODY_STORY_ID);
  const sections: WordDocSectionDescriptor[] = [];
  let currentBlockIds: string[] = [];

  for (const block of blocks) {
    currentBlockIds.push(block.blockId);
    if (block.kind === "para" && block.section) {
      sections.push({
        sectionIndex: sections.length,
        terminatorBlockId: block.blockId,
        blockIds: currentBlockIds,
        props: normalizeSectionProps(block.section),
      });
      currentBlockIds = [];
    }
  }

  sections.push({
    sectionIndex: sections.length,
    terminatorBlockId: null,
    blockIds: currentBlockIds,
    props: readLastSectionProps(ydoc),
  });

  return sections;
}

export function getSectionByIndex(
  ydoc: Y.Doc,
  sectionIndex: number,
): WordDocSectionDescriptor | undefined {
  const sections = listDocumentSections(ydoc);
  return sections[sectionIndex];
}

export function getSectionForBlock(
  ydoc: Y.Doc,
  blockId: string,
): WordDocSectionDescriptor | undefined {
  const sections = listDocumentSections(ydoc);
  return sections.find((s) => s.blockIds.includes(blockId));
}

function writeSectionByDescriptor(
  ydoc: Y.Doc,
  section: WordDocSectionDescriptor,
  nextProps: WordDocSectionModel,
  origin?: unknown,
): void {
  if (section.terminatorBlockId === null) {
    writeLastSectionProps(ydoc, nextProps, origin);
  } else {
    writeParaSectionProps(ydoc, section.terminatorBlockId, nextProps);
  }
}

/**
 * Insert a paragraph-bound section break at `targetBlockId` in `stories.body`.
 *
 * If `splitAtOffset` is supplied, the paragraph is split first so text before
 * the offset ends the preceding section and text after begins the following section.
 * The preceding section receives `para.section` preserving its setup and
 * header/footer links, while the following section starts with `options.start`
 * (default `"nextPage"`) and links headers/footers to previous by default.
 */
export function insertSectionBreak(
  ydoc: Y.Doc,
  targetBlockId: string,
  options: WordDocInsertSectionBreakOptions = {},
  origin?: unknown,
): WordDocInsertSectionBreakResult {
  ensureWordDocRoot(ydoc, origin);
  const target = getStoryBlock(ydoc, BODY_STORY_ID, targetBlockId);
  if (!target || target.kind !== "para") {
    throw new Error(`Target body paragraph not found: ${targetBlockId}`);
  }

  const nextStart: WordDocSectionStart = options.start ?? "nextPage";
  const linkHeadersFooters = options.linkHeadersFootersToPrevious ?? true;
  let result: WordDocInsertSectionBreakResult = {
    terminatorBlockId: targetBlockId,
    followingSectionIndex: 1,
  };

  ydoc.transact(() => {
    let terminatorBlockId = targetBlockId;
    let newRightBlockId: string | undefined;

    if (typeof options.splitAtOffset === "number") {
      const splitRes = splitParagraph(
        ydoc,
        BODY_STORY_ID,
        targetBlockId,
        options.splitAtOffset,
        { rightBlockId: options.rightBlockId, origin },
      );
      terminatorBlockId = splitRes.leftBlockId;
      newRightBlockId = splitRes.rightBlockId;
    } else if (target.section) {
      // Target paragraph already terminates a section: insert a clean paragraph
      // right after it so we split without overwriting the existing section break.
      const inserted = insertParagraph(ydoc, BODY_STORY_ID, {
        afterBlockId: targetBlockId,
        origin,
      });
      terminatorBlockId = inserted.blockId;
      newRightBlockId = inserted.blockId;
    }

    const sectionsAfterSplit = listDocumentSections(ydoc);
    const ownerSection = sectionsAfterSplit.find((s) =>
      s.blockIds.includes(terminatorBlockId),
    );
    if (!ownerSection) {
      throw new Error(
        `Failed to locate owning section for ${terminatorBlockId}`,
      );
    }

    const prevProps = structuredClone(ownerSection.props);
    const nextProps = structuredClone(ownerSection.props);
    nextProps.start = nextStart;
    if (linkHeadersFooters) {
      nextProps.headers = {};
      nextProps.footers = {};
    }

    writeParaSectionProps(ydoc, terminatorBlockId, prevProps);
    writeSectionByDescriptor(ydoc, ownerSection, nextProps, origin);

    result = {
      terminatorBlockId,
      followingSectionIndex: ownerSection.sectionIndex + 1,
      ...(newRightBlockId ? { newRightBlockId } : {}),
    };
  }, origin);

  return result;
}

/**
 * Absorb `before` section's linked (missing) header/footer slots into `following`,
 * matching `craft_wordmodel::section::SectionProps::absorb`.
 */
export function absorbSectionProps(
  following: WordDocSectionModel,
  before: WordDocSectionModel,
): WordDocSectionModel {
  const out = structuredClone(following);
  const slots: ReadonlyArray<WordDocHeaderFooterSlot> = [
    "default",
    "first",
    "even",
  ];
  for (const slot of slots) {
    if (!out.headers[slot] && before.headers[slot]) {
      out.headers[slot] = before.headers[slot];
    }
    if (!out.footers[slot] && before.footers[slot]) {
      out.footers[slot] = before.footers[slot];
    }
  }
  return out;
}

function collectReferencedHeaderFooterStories(ydoc: Y.Doc): Set<string> {
  const refs = new Set<string>();
  for (const sec of listDocumentSections(ydoc)) {
    for (const slot of ["default", "first", "even"] as const) {
      const h = sec.props.headers[slot];
      if (h) refs.add(h);
      const f = sec.props.footers[slot];
      if (f) refs.add(f);
    }
  }
  return refs;
}

function pruneUnreferencedHeaderFooterStories(
  ydoc: Y.Doc,
  candidates: readonly string[],
): void {
  if (candidates.length === 0) return;
  const stories = getWordDocStories(ydoc);
  if (!stories) return;
  const stillReferenced = collectReferencedHeaderFooterStories(ydoc);
  for (const storyId of candidates) {
    if (
      !stillReferenced.has(storyId) &&
      (storyId.startsWith(HEADER_STORY_PREFIX) ||
        storyId.startsWith(FOOTER_STORY_PREFIX))
    ) {
      stories.delete(storyId);
    }
  }
}

/**
 * Delete a section break (`para.section`) at `terminatorBlockId` and cleanly
 * absorb missing header/footer links from the deleted section into the following
 * section without losing section properties.
 */
export function deleteSectionBreak(
  ydoc: Y.Doc,
  terminatorBlockId: string,
  options: WordDocDeleteSectionBreakOptions = {},
  origin?: unknown,
): boolean {
  const sections = listDocumentSections(ydoc);
  const idx = sections.findIndex(
    (s) => s.terminatorBlockId === terminatorBlockId,
  );
  if (idx === -1 || idx + 1 >= sections.length) {
    return false;
  }

  const prevSection = sections[idx];
  const nextSection = sections[idx + 1];

  ydoc.transact(() => {
    const baseFollowing = options.preservePreviousSetup
      ? structuredClone(prevSection.props)
      : structuredClone(nextSection.props);
    const merged = options.preservePreviousSetup
      ? baseFollowing
      : absorbSectionProps(baseFollowing, prevSection.props);

    writeParaSectionProps(ydoc, terminatorBlockId, null);
    writeSectionByDescriptor(ydoc, nextSection, merged, origin);

    if (options.removeEmptyTerminatorParagraph) {
      const blocksMap = getStoryBlocksMap(ydoc, BODY_STORY_ID);
      const blk = getStoryBlock(ydoc, BODY_STORY_ID, terminatorBlockId);
      if (
        blocksMap &&
        blocksMap.size > 1 &&
        blk &&
        blk.kind === "para" &&
        blk.text.length === 0
      ) {
        blocksMap.delete(terminatorBlockId);
      }
    }

    if (options.pruneOrphanHeaderFooterStories) {
      const candidates: string[] = [];
      for (const slot of ["default", "first", "even"] as const) {
        if (prevSection.props.headers[slot]) {
          candidates.push(prevSection.props.headers[slot]!);
        }
        if (prevSection.props.footers[slot]) {
          candidates.push(prevSection.props.footers[slot]!);
        }
      }
      pruneUnreferencedHeaderFooterStories(ydoc, candidates);
    }
  }, origin);

  return true;
}

function rotateOrientation(
  props: WordDocSectionModel,
  landscape: boolean,
): void {
  if (landscape === props.landscape) return;
  props.landscape = landscape;
  const oldW = props.pageW;
  props.pageW = props.pageH;
  props.pageH = oldW;
  const t = props.marginTop;
  const b = props.marginBottom;
  const l = props.marginLeft;
  const r = props.marginRight;
  if (landscape) {
    props.marginTop = l;
    props.marginBottom = r;
    props.marginLeft = b;
    props.marginRight = t;
  } else {
    props.marginLeft = t;
    props.marginRight = b;
    props.marginBottom = l;
    props.marginTop = r;
  }
}

function readSettingsObject(ydoc: Y.Doc): Record<string, unknown> {
  const meta = getWordDocMeta(ydoc);
  if (!meta) return {};
  return toPlainObject(meta.get("settings")) ?? {};
}

function writeSettingsObject(
  ydoc: Y.Doc,
  settings: Record<string, unknown>,
): void {
  const meta = getWordDocMeta(ydoc);
  if (!meta) return;
  meta.set("settings", structuredClone(settings));
}

/**
 * Update Page Setup properties on a specific section (and document-wide
 * `mirrorMargins` / `gutterAtTop` / `evenOddHeaders` on `meta.settings` when given).
 */
export function updateSectionPageSetup(
  ydoc: Y.Doc,
  sectionIndex: number,
  patch: WordDocPageSetupPatch,
  origin?: unknown,
): WordDocSectionModel {
  ensureWordDocRoot(ydoc, origin);
  const sections = listDocumentSections(ydoc);
  const target = sections[sectionIndex];
  if (!target) {
    throw new Error(`Section not found at index ${sectionIndex}`);
  }

  const next = structuredClone(target.props);

  if (patch.start !== undefined) {
    next.start = patch.start;
  }

  if (patch.paperSize !== undefined) {
    let baseW: number;
    let baseH: number;
    if (typeof patch.paperSize === "string") {
      const dims = WORD_DOC_PAPER_SIZES[patch.paperSize];
      if (!dims) {
        throw new Error(`Unknown paper size: ${patch.paperSize}`);
      }
      [baseW, baseH] = dims;
    } else {
      baseW = clampPageDim(patch.paperSize.widthPt, next.pageW);
      baseH = clampPageDim(patch.paperSize.heightPt, next.pageH);
    }
    const targetLandscape =
      patch.landscape !== undefined ? patch.landscape : next.landscape;
    next.landscape = targetLandscape;
    if (targetLandscape) {
      next.pageW = Math.max(baseW, baseH);
      next.pageH = Math.min(baseW, baseH);
    } else {
      next.pageW = Math.min(baseW, baseH);
      next.pageH = Math.max(baseW, baseH);
    }
  } else {
    if (patch.pageW !== undefined) {
      next.pageW = clampPageDim(patch.pageW, next.pageW);
    }
    if (patch.pageH !== undefined) {
      next.pageH = clampPageDim(patch.pageH, next.pageH);
    }
    if (patch.landscape !== undefined) {
      rotateOrientation(next, patch.landscape);
    }
  }

  const mTop = patch.marginTop ?? patch.margins?.top;
  const mBottom = patch.marginBottom ?? patch.margins?.bottom;
  const mLeft = patch.marginLeft ?? patch.margins?.left;
  const mRight = patch.marginRight ?? patch.margins?.right;
  if (mTop !== undefined)
    next.marginTop = nonNegativeFinite(mTop, next.marginTop);
  if (mBottom !== undefined) {
    next.marginBottom = nonNegativeFinite(mBottom, next.marginBottom);
  }
  if (mLeft !== undefined) {
    next.marginLeft = nonNegativeFinite(mLeft, next.marginLeft);
  }
  if (mRight !== undefined) {
    next.marginRight = nonNegativeFinite(mRight, next.marginRight);
  }
  if (patch.header !== undefined) {
    next.header = nonNegativeFinite(patch.header, next.header);
  }
  if (patch.footer !== undefined) {
    next.footer = nonNegativeFinite(patch.footer, next.footer);
  }
  if (patch.gutter !== undefined) {
    next.gutter = nonNegativeFinite(patch.gutter, next.gutter);
  }

  if (patch.columns !== undefined) {
    const mergedCols: Record<string, unknown> = {
      ...next.columns,
      ...patch.columns,
    };
    if (
      patch.columns.count !== undefined &&
      patch.columns.widths === undefined &&
      next.columns.widths.length !== patch.columns.count
    ) {
      mergedCols.widths = [];
    }
    next.columns = normalizeColumns(mergedCols);
  }

  if (patch.valign !== undefined) {
    next.valign = patch.valign;
  }

  if (patch.lineNumbers !== undefined) {
    if (patch.lineNumbers === null) {
      next.lineNumbers = null;
    } else {
      next.lineNumbers = normalizeLineNumbering({
        ...next.lineNumbers,
        ...patch.lineNumbers,
      });
    }
  }

  if (patch.pageBorders !== undefined) {
    next.pageBorders =
      patch.pageBorders === null
        ? null
        : (normalizeBorders(patch.pageBorders) ?? null);
  }

  if (patch.titlePage !== undefined) {
    next.titlePage = patch.titlePage;
  }
  if (patch.pageNumStart !== undefined) {
    next.pageNumStart =
      patch.pageNumStart === null
        ? null
        : Math.max(0, Math.floor(finiteOr(patch.pageNumStart, 1)));
  }
  if (patch.pageNumFormat !== undefined) {
    next.pageNumFormat = patch.pageNumFormat;
  }
  if (patch.rtl !== undefined) {
    next.rtl = patch.rtl;
  }

  ydoc.transact(() => {
    writeSectionByDescriptor(ydoc, target, next, origin);
    if (
      patch.mirrorMargins !== undefined ||
      patch.gutterAtTop !== undefined ||
      patch.evenOddHeaders !== undefined
    ) {
      const settings = readSettingsObject(ydoc);
      if (patch.mirrorMargins !== undefined) {
        settings.mirrorMargins = patch.mirrorMargins;
      }
      if (patch.gutterAtTop !== undefined) {
        settings.gutterAtTop = patch.gutterAtTop;
      }
      if (patch.evenOddHeaders !== undefined) {
        settings.evenOddHeaders = patch.evenOddHeaders;
      }
      writeSettingsObject(ydoc, settings);
    }
  }, origin);

  return next;
}

function validateRgbTuple(
  raw: readonly [number, number, number],
  label: string,
): [number, number, number] {
  if (!Array.isArray(raw) || raw.length !== 3) {
    throw new Error(`Invalid RGB tuple for ${label}`);
  }
  return [
    Math.max(0, Math.min(255, Math.round(finiteOr(raw[0], 0)))),
    Math.max(0, Math.min(255, Math.round(finiteOr(raw[1], 0)))),
    Math.max(0, Math.min(255, Math.round(finiteOr(raw[2], 0)))),
  ];
}

function sanitizeMediaKeyOrUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw new Error("Page background media key must be non-empty");
  }
  for (let i = 0; i < trimmed.length; i++) {
    const code = trimmed.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) {
      throw new Error("Page background media key contains control characters");
    }
  }
  if (
    trimmed.startsWith("\\\\") ||
    trimmed.startsWith("//") ||
    trimmed.startsWith("/\\")
  ) {
    throw new Error(`Unsafe network path for page background media: ${raw}`);
  }
  if (trimmed.includes(":")) {
    const checked = sanitizeWordUrl(trimmed);
    if (!checked.ok || checked.href.startsWith("#")) {
      throw new Error(
        `Disallowed URL scheme for page background media: ${raw}`,
      );
    }
    return checked.href;
  }
  return trimmed;
}

export function getPageBackground(ydoc: Y.Doc): WordDocPageBackground {
  const settings = readSettingsObject(ydoc);
  const pageColor =
    Array.isArray(settings.pageColor) && settings.pageColor.length === 3
      ? ([
          Number(settings.pageColor[0]),
          Number(settings.pageColor[1]),
          Number(settings.pageColor[2]),
        ] as const)
      : null;
  const rawPic = toPlainObject(settings.pagePicture);
  const pagePicture =
    rawPic && typeof rawPic.media === "string"
      ? {
          media: rawPic.media,
          fillType:
            typeof rawPic.fillType === "string" ? rawPic.fillType : "stretch",
          title: typeof rawPic.title === "string" ? rawPic.title : "",
        }
      : null;
  return { pageColor, pagePicture };
}

/**
 * Update document page background (`meta.settings.pageColor` / `pagePicture`),
 * enforcing safe media keys / URLs.
 */
export function updatePageBackground(
  ydoc: Y.Doc,
  background: WordDocPageBackground,
  origin?: unknown,
): WordDocPageBackground {
  ensureWordDocRoot(ydoc, origin);
  const settings = readSettingsObject(ydoc);

  if (background.pageColor !== undefined) {
    settings.pageColor =
      background.pageColor === null
        ? null
        : validateRgbTuple(background.pageColor, "pageColor");
  }

  if (background.pagePicture !== undefined) {
    if (background.pagePicture === null) {
      settings.pagePicture = null;
    } else {
      const safeMedia = sanitizeMediaKeyOrUrl(background.pagePicture.media);
      settings.pagePicture = {
        media: safeMedia,
        fillType: background.pagePicture.fillType.trim() || "stretch",
        title: background.pagePicture.title ?? "",
      };
    }
  }

  ydoc.transact(() => {
    writeSettingsObject(ydoc, settings);
  }, origin);

  return getPageBackground(ydoc);
}

export function getWatermark(ydoc: Y.Doc): WordDocWatermark | null {
  const settings = readSettingsObject(ydoc);
  const raw = toPlainObject(settings.watermark);
  if (!raw || typeof raw.text !== "string") return null;
  const color =
    Array.isArray(raw.color) && raw.color.length === 3
      ? ([
          Number(raw.color[0]),
          Number(raw.color[1]),
          Number(raw.color[2]),
        ] as const)
      : ([0xc0, 0xc0, 0xc0] as const);
  const size =
    Array.isArray(raw.size) &&
    raw.size.length === 2 &&
    typeof raw.size[0] === "number" &&
    typeof raw.size[1] === "number"
      ? ([raw.size[0], raw.size[1]] as const)
      : null;
  return {
    text: raw.text,
    font: typeof raw.font === "string" ? raw.font : "Aptos",
    color,
    diagonal: typeof raw.diagonal === "boolean" ? raw.diagonal : true,
    semitransparent:
      typeof raw.semitransparent === "boolean" ? raw.semitransparent : true,
    size,
  };
}

/**
 * Set or update the document watermark (`meta.settings.watermark`), sanitizing
 * the watermark font name via `sanitizeWordFontName`.
 */
export function updateWatermark(
  ydoc: Y.Doc,
  input: WordDocWatermarkInput,
  origin?: unknown,
): WordDocWatermark {
  ensureWordDocRoot(ydoc, origin);
  const text = input.text.trim().slice(0, 200);
  if (!text) {
    throw new Error("Watermark text must be non-empty");
  }
  const rawFont = input.font ?? "Aptos";
  const cleanFont = sanitizeWordFontName(rawFont);
  if (!cleanFont) {
    throw new Error(`Unsafe or invalid watermark font name: ${rawFont}`);
  }
  const color = validateRgbTuple(
    input.color ?? [0xc0, 0xc0, 0xc0],
    "watermark.color",
  );
  let size: [number, number] | null = null;
  if (input.size) {
    const [w, h] = input.size;
    if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) {
      throw new Error("Watermark size dimensions must be positive numbers");
    }
    size = [Math.min(4000, w), Math.min(4000, h)];
  }

  const payload: Record<string, unknown> = {
    text,
    font: cleanFont,
    color,
    diagonal: input.diagonal ?? true,
    semitransparent: input.semitransparent ?? true,
  };
  if (size) {
    payload.size = size;
  }

  ydoc.transact(() => {
    const settings = readSettingsObject(ydoc);
    settings.watermark = payload;
    writeSettingsObject(ydoc, settings);
  }, origin);

  return {
    text,
    font: cleanFont,
    color,
    diagonal: Boolean(payload.diagonal),
    semitransparent: Boolean(payload.semitransparent),
    size,
  };
}

export function clearWatermark(ydoc: Y.Doc, origin?: unknown): void {
  ensureWordDocRoot(ydoc, origin);
  ydoc.transact(() => {
    const settings = readSettingsObject(ydoc);
    settings.watermark = null;
    writeSettingsObject(ydoc, settings);
  }, origin);
}

/**
 * Create (if needed) and link a `header:*` or `footer:*` story to a section's
 * `default`, `first`, or `even` slot, matching `yjs_seed.rs` story invariants.
 */
export function linkSectionHeaderFooterStory(
  ydoc: Y.Doc,
  sectionIndex: number,
  kind: WordDocHeaderFooterKind,
  slot: WordDocHeaderFooterSlot,
  options: WordDocLinkHeaderFooterOptions = {},
  origin?: unknown,
): string {
  ensureWordDocRoot(ydoc, origin);
  const sections = listDocumentSections(ydoc);
  const target = sections[sectionIndex];
  if (!target) {
    throw new Error(`Section not found at index ${sectionIndex}`);
  }

  const prefix = kind === "header" ? HEADER_STORY_PREFIX : FOOTER_STORY_PREFIX;
  const storyId = options.storyId?.trim() || `${prefix}${createWordDocId()}`;
  if (!storyId.startsWith(prefix)) {
    throw new Error(
      `Invalid ${kind} storyId "${storyId}": must start with "${prefix}"`,
    );
  }

  const stories = getWordDocStories(ydoc);
  if (!stories) {
    throw new Error("Missing myoxus:word-doc.stories");
  }

  ydoc.transact(() => {
    if (!(stories.get(storyId) instanceof Y.Map)) {
      const storyMap = new Y.Map<unknown>();
      storyMap.set("kind", kind);
      const blocksMap = new Y.Map<unknown>();
      const paraMap = new Y.Map<unknown>();
      paraMap.set("order", generateWordOrderKeyBetween(null, null));
      paraMap.set("kind", "para");
      paraMap.set("text", new Y.Text(options.initialText ?? ""));
      blocksMap.set(createWordDocId(), paraMap);
      storyMap.set("blocks", blocksMap);
      stories.set(storyId, storyMap);
    }

    const nextProps = structuredClone(target.props);
    if (kind === "header") {
      nextProps.headers[slot] = storyId;
    } else {
      nextProps.footers[slot] = storyId;
    }
    if (slot === "first" && options.enableTitlePage !== false) {
      nextProps.titlePage = true;
    }
    writeSectionByDescriptor(ydoc, target, nextProps, origin);

    if (slot === "even" && options.enableEvenOddHeaders !== false) {
      const settings = readSettingsObject(ydoc);
      settings.evenOddHeaders = true;
      writeSettingsObject(ydoc, settings);
    }
  }, origin);

  return storyId;
}

/**
 * Unlink a `header:*` / `footer:*` slot on a section and optionally prune the
 * story from `stories` when no other section references it.
 */
export function unlinkSectionHeaderFooterStory(
  ydoc: Y.Doc,
  sectionIndex: number,
  kind: WordDocHeaderFooterKind,
  slot: WordDocHeaderFooterSlot,
  options: WordDocUnlinkHeaderFooterOptions = {},
  origin?: unknown,
): string | null {
  const sections = listDocumentSections(ydoc);
  const target = sections[sectionIndex];
  if (!target) return null;

  const currentStoryId =
    kind === "header" ? target.props.headers[slot] : target.props.footers[slot];
  if (!currentStoryId) return null;

  ydoc.transact(() => {
    const nextProps = structuredClone(target.props);
    if (kind === "header") {
      delete nextProps.headers[slot];
    } else {
      delete nextProps.footers[slot];
    }
    writeSectionByDescriptor(ydoc, target, nextProps, origin);

    if (options.pruneIfUnused !== false) {
      pruneUnreferencedHeaderFooterStories(ydoc, [currentStoryId]);
    }
  }, origin);

  return currentStoryId;
}

/**
 * Resolve the effective `header:*` or `footer:*` `storyId` for a section,
 * walking backwards across preceding sections for "Same as Previous" linked slots.
 */
export function resolveEffectiveHeaderFooterStoryId(
  ydoc: Y.Doc,
  sectionIndex: number,
  kind: WordDocHeaderFooterKind,
  slot: WordDocHeaderFooterSlot,
): string | null {
  const sections = listDocumentSections(ydoc);
  if (sectionIndex < 0 || sectionIndex >= sections.length) return null;
  for (let i = sectionIndex; i >= 0; i--) {
    const set =
      kind === "header" ? sections[i].props.headers : sections[i].props.footers;
    const candidate = set[slot];
    if (candidate) return candidate;
  }
  return null;
}
