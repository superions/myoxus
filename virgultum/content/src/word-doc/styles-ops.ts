// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import {
  WORD_HIGHLIGHT_BY_ID,
  type WordHighlightId,
  type WordRgbTuple,
  type WordTextColor,
  type WordUnderlineStyle,
} from "./palettes";
import { sanitizeWordFontName } from "./sanitize";
import {
  isCollapsedWordSelection,
  normalizeTextSelectionOrder,
  type WordDocSelection,
  type WordDocTextSelection,
} from "./selection";
import type { WordDocSession } from "./session";
import {
  clampUtf16Offset,
  CLEARABLE_CHAR_PROP_KEYS,
  clearParagraphRangeFormatting,
  ensureWordDocRoot,
  formatParagraphRange,
  getParagraphDelta,
  getParagraphYText,
  getStoryBlock,
  getStoryBlocksMap,
  getWordDocMeta,
  getWordNumberingLevel,
  listOrderedStoryBlocks,
  setParagraphMark,
  setParagraphProps,
  toPlainObject,
  type WordDocAlign,
  type WordDocCharProps,
  type WordDocLineSpacing,
  type WordDocNumberingData,
  type WordDocNumRef,
  type WordDocParaProps,
  type WordDocPropChange,
  type WordDocTabStop,
} from "./story-ops";
import {
  trackedFormatParagraphMark,
  trackedFormatParagraphProps,
  trackedFormatRange,
  type WordDocRevisionActor,
} from "./track-changes";

export const WORD_DOC_DEFAULT_BODY_FONT = "Aptos";
export const WORD_DOC_DEFAULT_HEADING_FONT = "Aptos Display";
export const WORD_DOC_DEFAULT_FONT_SIZE = 11;
export const WORD_DOC_AUTO_SPACING = 14;
export const WORD_DOC_MAX_INDENT = 1584;
export const WORD_DOC_TAB_POS_EPS = 0.5;
export const WORD_DOC_MAX_STYLE_CHAIN_DEPTH = 32;

export type WordDocStyleKind =
  "paragraph" | "character" | "table" | "numbering";

export type WordDocBorderStyle =
  | "none"
  | "single"
  | "double"
  | "dotted"
  | "dashed"
  | "thick"
  | "triple"
  | "dotDash"
  | "wave"
  | "thinThickSmallGap"
  | "thickThinSmallGap"
  | "thinThickThinSmallGap"
  | "thinThickMediumGap"
  | "thickThinMediumGap"
  | "thinThickThinMediumGap"
  | "thinThickLargeGap"
  | "thickThinLargeGap"
  | "thinThickThinLargeGap";

export interface WordDocBorder {
  style: WordDocBorderStyle;
  width: number;
  color?: [number, number, number] | null;
  space: number;
}

export interface WordDocBorders {
  top?: WordDocBorder | null;
  left?: WordDocBorder | null;
  bottom?: WordDocBorder | null;
  right?: WordDocBorder | null;
  between?: WordDocBorder | null;
  inside_v?: WordDocBorder | null;
  insideV?: WordDocBorder | null;
}

export type WordDocTablePart =
  | "wholeTable"
  | "firstRow"
  | "lastRow"
  | "firstCol"
  | "lastCol"
  | "band1Vert"
  | "band2Vert"
  | "band1Horz"
  | "band2Horz"
  | "neCell"
  | "nwCell"
  | "seCell"
  | "swCell";

export interface WordDocTablePartFormat {
  chr?: WordDocCharProps;
  fill?: [number, number, number] | null;
  borders?: WordDocBorders | null;
  align?: WordDocAlign | null;
  vAlign?: "top" | "center" | "bottom" | null;
}

export interface WordDocTableStyleParts {
  borders?: WordDocBorders | null;
  fill?: [number, number, number] | null;
  cellMargins?: [number, number, number, number] | null;
  indent?: number | null;
  headerFill?: [number, number, number] | null;
  headerChr?: WordDocCharProps;
  headerBorders?: WordDocBorders | null;
  bandFill?: [number, number, number] | null;
  bandChr?: WordDocCharProps;
  bandBorders?: WordDocBorders | null;
  bandSize?: number | null;
  colBandSize?: number | null;
  firstColChr?: WordDocCharProps;
  totalChr?: WordDocCharProps;
  totalBorderTop?: WordDocBorder | null;
  firstColFill?: [number, number, number] | null;
  firstColBorders?: WordDocBorders | null;
  lastColFill?: [number, number, number] | null;
  lastColChr?: WordDocCharProps;
  lastColBorders?: WordDocBorders | null;
  totalFill?: [number, number, number] | null;
  totalBorders?: WordDocBorders | null;
  colBandFill?: [number, number, number] | null;
  colBandChr?: WordDocCharProps;
  colBandBorders?: WordDocBorders | null;
  regions?: Partial<Record<WordDocTablePart, WordDocTablePartFormat>>;
}

export interface WordDocTableStyleProps {
  para: WordDocParaProps;
  chr: WordDocCharProps;
  parts: WordDocTableStyleParts;
}

export interface WordDocStyle {
  id: string;
  name: string;
  kind: WordDocStyleKind;
  basedOn?: string | null;
  next?: string | null;
  linked?: string | null;
  para?: WordDocParaProps;
  chr?: WordDocCharProps;
  priority?: number | null;
  quick?: boolean;
  hidden?: boolean;
  builtin?: boolean;
  locked?: boolean;
  default?: boolean;
  table?: WordDocTableStyleParts | null;
  paraChange?: WordDocPropChange<WordDocParaProps> | null;
  chrChange?: WordDocPropChange<WordDocCharProps> | null;
}

export interface WordDocStyleSheet {
  defaultChr: WordDocCharProps;
  defaultPara: WordDocParaProps;
  defaultParaPresent: boolean;
  styles: WordDocStyle[];
  latentStyles?: string | null;
}

export interface WordDocResolvedChar {
  font: string;
  size: number;
  bold: boolean;
  italic: boolean;
  underline: WordUnderlineStyle;
  underlineColor?: WordRgbTuple;
  strike: boolean;
  doubleStrike: boolean;
  color: WordTextColor;
  highlight?: WordRgbTuple;
  shading?: WordRgbTuple;
  border?: WordDocBorder;
  vertAlign: "baseline" | "superscript" | "subscript";
  caps: boolean;
  smallCaps: boolean;
  hidden: boolean;
  spacing: number;
  scale: number;
  position: number;
  kern: number;
  emphasis: string;
  ligatures?: Record<string, boolean>;
  outline: boolean;
  shadow: boolean;
  emboss: boolean;
  engrave: boolean;
  textEffects?: Record<string, unknown>;
  link?: string;
  ins?: string;
  del?: string;
  fmt?: string;
  noProof: boolean;
  lang?: string;
  rtl: boolean;
  cs: boolean;
  csOff: boolean;
  fontCs: string;
  fontEa?: string;
  sizeCs: number;
  boldCs: boolean;
  italicCs: boolean;
}

export interface WordDocResolvedPara {
  style: string;
  align: WordDocAlign;
  kashida: "none" | "short" | "medium" | "long";
  indentLeft: number;
  indentRight: number;
  indentFirst: number;
  spaceBefore: number;
  spaceAfter: number;
  beforeAuto: boolean;
  afterAuto: boolean;
  lineSpacing: WordDocLineSpacing;
  contextualSpacing: boolean;
  mirrorIndents: boolean;
  adjustRightIndent: boolean;
  keepNext: boolean;
  keepLines: boolean;
  pageBreakBefore: boolean;
  widowControl: boolean;
  outlineLevel?: number;
  numbering?: WordDocNumRef;
  tabs: WordDocTabStop[];
  shading?: WordRgbTuple;
  borders?: WordDocBorders;
  bidi: boolean;
  dropCap: number;
  dropCapMargin: boolean;
  dropCapDistance: number;
  dropCapFont?: string;
  suppressHyphens: boolean;
  suppressLineNumbers: boolean;
  kinsoku: boolean;
  wordWrap: boolean;
  overflowPunct: boolean;
  topLinePunct: boolean;
  autoSpaceDE: boolean;
  autoSpaceDN: boolean;
  snapToGrid: boolean;
  indentChars: [number, number, number];
}

export interface WordDocEffectiveCharResult {
  props: WordDocCharProps;
  resolved: WordDocResolvedChar;
}

export interface WordDocEffectiveParaResult {
  props: WordDocParaProps;
  resolved: WordDocResolvedPara;
}

export interface WordDocCreateStyleInput {
  id?: string;
  name: string;
  kind?: WordDocStyleKind;
  basedOn?: string | null;
  next?: string | null;
  linked?: string | null;
  para?: WordDocParaProps;
  chr?: WordDocCharProps;
  priority?: number | null;
  quick?: boolean;
  hidden?: boolean;
  locked?: boolean;
  default?: boolean;
  table?: WordDocTableStyleParts | null;
}

export interface WordDocUpdateStylePatch {
  name?: string;
  basedOn?: string | null;
  next?: string | null;
  linked?: string | null;
  para?: WordDocParaProps | null;
  chr?: WordDocCharProps | null;
  priority?: number | null;
  quick?: boolean;
  hidden?: boolean;
  locked?: boolean;
  default?: boolean;
  table?: WordDocTableStyleParts | null;
}

export interface WordDocFormatPainterSnapshot {
  readonly charProps: WordDocCharProps;
  readonly paraProps?: WordDocParaProps;
  readonly includePara: boolean;
  readonly sourceSelectionKind?: WordDocSelection["kind"];
}

export interface WordDocCaptureFormatPainterOptions {
  readonly includePara?: boolean;
  readonly resolveInherited?: boolean;
}

export interface WordDocAttachFormatPainterOptions {
  readonly locked?: boolean;
  readonly onApplied?: (selection: WordDocSelection) => void;
}

export interface WordDocFormatPainterBinding {
  isActive(): boolean;
  dispose(): void;
}

const PARA_FORMATTING_KEYS: ReadonlyArray<keyof WordDocParaProps> = [
  "style",
  "align",
  "kashida",
  "indentLeft",
  "indentRight",
  "indentFirst",
  "indentLeftChars",
  "indentRightChars",
  "indentFirstChars",
  "spaceBefore",
  "spaceAfter",
  "spaceBeforeAuto",
  "spaceAfterAuto",
  "lineSpacing",
  "contextualSpacing",
  "mirrorIndents",
  "adjustRightIndent",
  "keepNext",
  "keepLines",
  "pageBreakBefore",
  "widowControl",
  "outlineLevel",
  "numbering",
  "tabs",
  "borders",
  "shading",
  "suppressHyphens",
  "suppressLineNumbers",
  "bidi",
  "textDirection",
  "dropCap",
  "dropCapMargin",
  "dropCapDistance",
  "dropCapFont",
  "frame",
  "kinsoku",
  "wordWrap",
  "overflowPunct",
  "topLinePunct",
  "autoSpaceDE",
  "autoSpaceDN",
  "snapToGrid",
  "textAlignment",
];

const CHAR_NON_FORMATTING_KEYS = new Set<string>([
  "link",
  "linkTooltip",
  "linkHistory",
  "ins",
  "del",
  "fmtChange",
  "symFont",
]);

function clampNumber(
  value: number,
  min: number,
  max: number,
  fallback: number,
): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.max(min, Math.min(max, value));
}

function isStyleSheetInput(
  value: Y.Doc | WordDocStyleSheet,
): value is WordDocStyleSheet {
  return (
    typeof value === "object" &&
    value !== null &&
    Array.isArray((value as WordDocStyleSheet).styles)
  );
}

function normalizeStyleSheet(
  raw: Record<string, unknown> | undefined,
): WordDocStyleSheet {
  if (!raw) {
    return {
      defaultChr: {},
      defaultPara: {},
      defaultParaPresent: true,
      styles: [],
    };
  }
  const stylesRaw = Array.isArray(raw.styles) ? raw.styles : [];
  const styles: WordDocStyle[] = [];
  for (const item of stylesRaw) {
    if (typeof item === "object" && item !== null) {
      const s = structuredClone(item) as Record<string, unknown>;
      if (typeof s.id === "string" && s.id.length > 0) {
        styles.push({
          id: s.id,
          name: typeof s.name === "string" ? s.name : s.id,
          kind:
            s.kind === "character" ||
            s.kind === "table" ||
            s.kind === "numbering"
              ? s.kind
              : "paragraph",
          basedOn: typeof s.basedOn === "string" ? s.basedOn : null,
          next: typeof s.next === "string" ? s.next : null,
          linked: typeof s.linked === "string" ? s.linked : null,
          para:
            typeof s.para === "object" && s.para !== null
              ? (s.para as WordDocParaProps)
              : {},
          chr:
            typeof s.chr === "object" && s.chr !== null
              ? (s.chr as WordDocCharProps)
              : {},
          priority: typeof s.priority === "number" ? s.priority : null,
          quick: Boolean(s.quick),
          hidden: Boolean(s.hidden),
          builtin: Boolean(s.builtin),
          locked: Boolean(s.locked),
          default: Boolean(s.default),
          table:
            typeof s.table === "object" && s.table !== null
              ? (s.table as WordDocTableStyleParts)
              : null,
          paraChange:
            typeof s.paraChange === "object" && s.paraChange !== null
              ? (s.paraChange as WordDocPropChange<WordDocParaProps>)
              : null,
          chrChange:
            typeof s.chrChange === "object" && s.chrChange !== null
              ? (s.chrChange as WordDocPropChange<WordDocCharProps>)
              : null,
        });
      }
    }
  }
  return {
    defaultChr:
      typeof raw.defaultChr === "object" && raw.defaultChr !== null
        ? (structuredClone(raw.defaultChr) as WordDocCharProps)
        : {},
    defaultPara:
      typeof raw.defaultPara === "object" && raw.defaultPara !== null
        ? (structuredClone(raw.defaultPara) as WordDocParaProps)
        : {},
    defaultParaPresent:
      typeof raw.defaultParaPresent === "boolean"
        ? raw.defaultParaPresent
        : true,
    styles,
    latentStyles:
      typeof raw.latentStyles === "string" ? raw.latentStyles : null,
  };
}

export function getWordDocStyleSheet(ydoc: Y.Doc): WordDocStyleSheet {
  const meta = getWordDocMeta(ydoc);
  if (!meta) return normalizeStyleSheet(undefined);
  const raw = toPlainObject(meta.get("styles"));
  return normalizeStyleSheet(raw);
}

function asStyleSheet(source: Y.Doc | WordDocStyleSheet): WordDocStyleSheet {
  return isStyleSheetInput(source) ? source : getWordDocStyleSheet(source);
}

export function getStyleById(
  source: Y.Doc | WordDocStyleSheet,
  id: string,
): WordDocStyle | undefined {
  const sheet = asStyleSheet(source);
  return sheet.styles.find((s) => s.id === id);
}

export function findStyle(
  source: Y.Doc | WordDocStyleSheet,
  nameOrId: string,
): WordDocStyle | undefined {
  const sheet = asStyleSheet(source);
  const byId = sheet.styles.find((s) => s.id === nameOrId);
  if (byId) return byId;
  const lower = nameOrId.toLowerCase();
  return sheet.styles.find((s) => s.name.toLowerCase() === lower);
}

export function listGalleryStyles(
  source: Y.Doc | WordDocStyleSheet,
): WordDocStyle[] {
  const sheet = asStyleSheet(source);
  return sheet.styles
    .filter((s) => Boolean(s.quick) && !s.hidden && s.kind !== "table")
    .sort((a, b) => {
      const pa = a.priority ?? 99;
      const pb = b.priority ?? 99;
      if (pa !== pb) return pa - pb;
      return a.name.localeCompare(b.name);
    });
}

/**
 * Resolve the `basedOn` inheritance chain from root base style down to `styleId`,
 * bounded and guarded against cycles.
 */
export function resolveStyleChain(
  source: Y.Doc | WordDocStyleSheet,
  styleId: string,
  maxDepth = WORD_DOC_MAX_STYLE_CHAIN_DEPTH,
): WordDocStyle[] {
  const sheet = asStyleSheet(source);
  const byId = new Map<string, WordDocStyle>();
  for (const s of sheet.styles) {
    byId.set(s.id, s);
  }
  const visited = new Set<string>();
  const chain: WordDocStyle[] = [];
  let cur = byId.get(styleId);
  while (cur && chain.length < maxDepth && !visited.has(cur.id)) {
    visited.add(cur.id);
    chain.push(cur);
    cur = cur.basedOn ? byId.get(cur.basedOn) : undefined;
  }
  chain.reverse();
  return chain;
}

export function wouldCreateStyleCycle(
  source: Y.Doc | WordDocStyleSheet,
  styleId: string,
  candidateBasedOn: string | null | undefined,
  maxDepth = WORD_DOC_MAX_STYLE_CHAIN_DEPTH,
): boolean {
  if (!candidateBasedOn) return false;
  if (candidateBasedOn === styleId) return true;
  const sheet = asStyleSheet(source);
  const byId = new Map<string, WordDocStyle>();
  for (const s of sheet.styles) {
    byId.set(s.id, s);
  }
  const visited = new Set<string>([styleId]);
  let curId: string | null | undefined = candidateBasedOn;
  let steps = 0;
  while (curId && steps < maxDepth) {
    if (visited.has(curId)) return true;
    visited.add(curId);
    const nextStyle = byId.get(curId);
    curId = nextStyle?.basedOn ?? null;
    steps += 1;
  }
  return false;
}

export function normalizeBorders(
  borders: WordDocBorders | null | undefined,
): WordDocBorders | undefined {
  if (!borders) return undefined;
  const insideV = borders.inside_v ?? borders.insideV;
  const out: WordDocBorders = {};
  if (borders.top !== undefined && borders.top !== null) {
    out.top = structuredClone(borders.top);
  }
  if (borders.left !== undefined && borders.left !== null) {
    out.left = structuredClone(borders.left);
  }
  if (borders.bottom !== undefined && borders.bottom !== null) {
    out.bottom = structuredClone(borders.bottom);
  }
  if (borders.right !== undefined && borders.right !== null) {
    out.right = structuredClone(borders.right);
  }
  if (borders.between !== undefined && borders.between !== null) {
    out.between = structuredClone(borders.between);
  }
  if (insideV !== undefined && insideV !== null) {
    out.inside_v = structuredClone(insideV);
  }
  return Object.keys(out).length > 0 ? out : undefined;
}

export function overlayBorders(
  base: WordDocBorders | null | undefined,
  patch: WordDocBorders | null | undefined,
): WordDocBorders | undefined {
  const b = normalizeBorders(base);
  const p = normalizeBorders(patch);
  if (!b) return p;
  if (!p) return b;
  const out: WordDocBorders = { ...b };
  if (p.top !== undefined) out.top = p.top;
  if (p.left !== undefined) out.left = p.left;
  if (p.bottom !== undefined) out.bottom = p.bottom;
  if (p.right !== undefined) out.right = p.right;
  if (p.between !== undefined) out.between = p.between;
  if (p.inside_v !== undefined) out.inside_v = p.inside_v;
  return out;
}

export function isBorderDrawn(
  border: WordDocBorder | null | undefined,
): border is WordDocBorder {
  return (
    Boolean(border) &&
    border!.style !== "none" &&
    Number.isFinite(border!.width) &&
    border!.width >= 0
  );
}

export function anyBordersDrawn(borders: WordDocBorders | undefined): boolean {
  if (!borders) return false;
  return [
    borders.top,
    borders.left,
    borders.bottom,
    borders.right,
    borders.between,
    borders.inside_v ?? borders.insideV,
  ].some((b) => isBorderDrawn(b));
}

function mergeTabStops(
  base: readonly WordDocTabStop[] | undefined,
  add: readonly WordDocTabStop[] | undefined,
): WordDocTabStop[] | undefined {
  if (!add) return base ? structuredClone([...base]) : undefined;
  if (!base) return structuredClone([...add]);
  const merged = base.filter(
    (t) => !add.some((a) => Math.abs(a.pos - t.pos) < WORD_DOC_TAB_POS_EPS),
  );
  return structuredClone([...merged, ...add]);
}

export function overlayCharProps(
  base: WordDocCharProps,
  patch: WordDocCharProps,
): WordDocCharProps {
  const dst = structuredClone(base);
  const src = patch;

  if (src.font !== undefined) {
    dst.font = src.font;
    if (src.fontAsciiTheme !== undefined) {
      dst.fontAsciiTheme = src.fontAsciiTheme;
    } else {
      delete dst.fontAsciiTheme;
    }
    if (src.fontHansiTheme !== undefined) {
      dst.fontHansiTheme = src.fontHansiTheme;
    } else {
      delete dst.fontHansiTheme;
    }
  } else {
    if (src.fontAsciiTheme !== undefined) {
      dst.fontAsciiTheme = src.fontAsciiTheme;
    }
    if (src.fontHansiTheme !== undefined) {
      dst.fontHansiTheme = src.fontHansiTheme;
    }
  }

  if (src.fontEa !== undefined && src.fontEaTheme === undefined) {
    delete dst.fontEaTheme;
  }
  if (src.fontCs !== undefined && src.fontCsTheme === undefined) {
    delete dst.fontCsTheme;
  }

  for (const [key, val] of Object.entries(src)) {
    if (
      val === undefined ||
      key === "font" ||
      key === "fontAsciiTheme" ||
      key === "fontHansiTheme" ||
      key === "linkTooltip" ||
      key === "linkHistory" ||
      key === "textEffects"
    ) {
      continue;
    }
    dst[key] = structuredClone(val);
  }

  if (src.link !== undefined) {
    dst.link = src.link;
    if (src.linkTooltip !== undefined) {
      dst.linkTooltip = src.linkTooltip;
    } else {
      delete dst.linkTooltip;
    }
    if (src.linkHistory !== undefined) {
      dst.linkHistory = src.linkHistory;
    } else {
      delete dst.linkHistory;
    }
  }

  if (src.textEffects !== undefined) {
    dst.textEffects = {
      ...dst.textEffects,
      ...structuredClone(src.textEffects),
    };
  }

  return dst;
}

export function overlayParaProps(
  base: WordDocParaProps,
  patch: WordDocParaProps,
): WordDocParaProps {
  const dst = structuredClone(base);
  const src = structuredClone(patch);
  const mergedTabs = mergeTabStops(dst.tabs, src.tabs);

  for (const [key, val] of Object.entries(src)) {
    if (val === undefined || key === "tabs") continue;
    dst[key] = structuredClone(val);
  }

  if (mergedTabs !== undefined) {
    dst.tabs = mergedTabs;
  }
  return dst;
}

function overlayTablePartFormat(
  base: WordDocTablePartFormat | undefined,
  patch: WordDocTablePartFormat | undefined,
): WordDocTablePartFormat | undefined {
  if (!base) return patch ? structuredClone(patch) : undefined;
  if (!patch) return structuredClone(base);
  return {
    chr: overlayCharProps(base.chr ?? {}, patch.chr ?? {}),
    fill:
      patch.fill !== undefined && patch.fill !== null ? patch.fill : base.fill,
    borders: overlayBorders(base.borders, patch.borders) ?? null,
    align:
      patch.align !== undefined && patch.align !== null
        ? patch.align
        : base.align,
    vAlign:
      patch.vAlign !== undefined && patch.vAlign !== null
        ? patch.vAlign
        : base.vAlign,
  };
}

export function overlayTableStyleParts(
  base: WordDocTableStyleParts,
  patch: WordDocTableStyleParts,
): WordDocTableStyleParts {
  const out: WordDocTableStyleParts = structuredClone(base);
  out.borders = overlayBorders(base.borders, patch.borders) ?? null;
  out.headerBorders =
    overlayBorders(base.headerBorders, patch.headerBorders) ?? null;
  out.bandBorders = overlayBorders(base.bandBorders, patch.bandBorders) ?? null;
  out.firstColBorders =
    overlayBorders(base.firstColBorders, patch.firstColBorders) ?? null;
  out.lastColBorders =
    overlayBorders(base.lastColBorders, patch.lastColBorders) ?? null;
  out.totalBorders =
    overlayBorders(base.totalBorders, patch.totalBorders) ?? null;
  out.colBandBorders =
    overlayBorders(base.colBandBorders, patch.colBandBorders) ?? null;

  if (patch.bandSize !== undefined && patch.bandSize !== null) {
    out.bandSize = patch.bandSize;
  }
  if (patch.colBandSize !== undefined && patch.colBandSize !== null) {
    out.colBandSize = patch.colBandSize;
  }
  if (patch.fill !== undefined && patch.fill !== null) {
    out.fill = patch.fill;
  }
  if (patch.cellMargins !== undefined && patch.cellMargins !== null) {
    out.cellMargins = structuredClone(patch.cellMargins);
  }
  if (patch.indent !== undefined && patch.indent !== null) {
    out.indent = patch.indent;
  }
  if (patch.headerFill !== undefined && patch.headerFill !== null) {
    out.headerFill = patch.headerFill;
  }
  if (patch.bandFill !== undefined && patch.bandFill !== null) {
    out.bandFill = patch.bandFill;
  }
  if (patch.totalBorderTop !== undefined && patch.totalBorderTop !== null) {
    out.totalBorderTop = structuredClone(patch.totalBorderTop);
  }
  if (patch.firstColFill !== undefined && patch.firstColFill !== null) {
    out.firstColFill = patch.firstColFill;
  }
  if (patch.lastColFill !== undefined && patch.lastColFill !== null) {
    out.lastColFill = patch.lastColFill;
  }
  if (patch.totalFill !== undefined && patch.totalFill !== null) {
    out.totalFill = patch.totalFill;
  }
  if (patch.colBandFill !== undefined && patch.colBandFill !== null) {
    out.colBandFill = patch.colBandFill;
  }

  if (patch.bandChr) {
    out.bandChr = overlayCharProps(base.bandChr ?? {}, patch.bandChr);
  }
  if (patch.headerChr) {
    out.headerChr = overlayCharProps(base.headerChr ?? {}, patch.headerChr);
  }
  if (patch.firstColChr) {
    out.firstColChr = overlayCharProps(
      base.firstColChr ?? {},
      patch.firstColChr,
    );
  }
  if (patch.lastColChr) {
    out.lastColChr = overlayCharProps(base.lastColChr ?? {}, patch.lastColChr);
  }
  if (patch.totalChr) {
    out.totalChr = overlayCharProps(base.totalChr ?? {}, patch.totalChr);
  }
  if (patch.colBandChr) {
    out.colBandChr = overlayCharProps(base.colBandChr ?? {}, patch.colBandChr);
  }

  if (patch.regions) {
    const regions = { ...base.regions };
    for (const [part, fmt] of Object.entries(patch.regions) as Array<
      [WordDocTablePart, WordDocTablePartFormat | undefined]
    >) {
      if (fmt) {
        regions[part] = overlayTablePartFormat(regions[part], fmt);
      }
    }
    out.regions = regions;
  }
  return out;
}

function paraStylePropsOver(
  sheet: WordDocStyleSheet,
  styleId: string,
  basePara: WordDocParaProps,
  baseChr: WordDocCharProps,
): { para: WordDocParaProps; chr: WordDocCharProps } {
  const effectiveId = sheet.styles.some((s) => s.id === styleId)
    ? styleId
    : "Normal";
  let pp = structuredClone(basePara);
  let cp = structuredClone(baseChr);
  for (const s of resolveStyleChain(sheet, effectiveId)) {
    if (s.kind === "paragraph") {
      if (s.para) {
        pp = overlayParaProps(pp, s.para);
      }
      if (s.chr) {
        cp = overlayCharProps(cp, s.chr);
      }
    }
  }
  delete pp.style;
  return { para: pp, chr: cp };
}

function resolveColorTuple(
  color: WordTextColor | string | undefined,
): WordTextColor {
  if (color === "Auto" || color === "auto" || color === "Automatic") {
    return "Auto";
  }
  if (
    typeof color === "object" &&
    color !== null &&
    "Rgb" in color &&
    Array.isArray(color.Rgb) &&
    color.Rgb.length === 3
  ) {
    return { Rgb: [color.Rgb[0], color.Rgb[1], color.Rgb[2]] };
  }
  return "Auto";
}

function toResolvedChar(cp: WordDocCharProps): WordDocResolvedChar {
  const baseFont =
    typeof cp.font === "string" && cp.font.length > 0
      ? cp.font
      : WORD_DOC_DEFAULT_BODY_FONT;
  const shownFont =
    typeof cp.symFont === "string" && cp.symFont.trim().length > 0
      ? cp.symFont
      : cp.font;
  const font =
    typeof shownFont === "string" && shownFont.length > 0
      ? shownFont
      : WORD_DOC_DEFAULT_BODY_FONT;
  const size = clampNumber(
    cp.size ?? WORD_DOC_DEFAULT_FONT_SIZE,
    1,
    1638,
    WORD_DOC_DEFAULT_FONT_SIZE,
  );
  const highlightEntry = cp.highlight
    ? WORD_HIGHLIGHT_BY_ID.get(cp.highlight as WordHighlightId)
    : undefined;
  const highlight =
    highlightEntry && highlightEntry.id !== "none"
      ? highlightEntry.rgb
      : undefined;
  const border = cp.border as WordDocBorder | undefined;

  return {
    font,
    size,
    bold: cp.bold ?? false,
    italic: cp.italic ?? false,
    underline: cp.underline ?? "none",
    underlineColor: cp.underlineColor,
    strike: cp.strike ?? false,
    doubleStrike: cp.doubleStrike ?? false,
    color: resolveColorTuple(cp.color),
    highlight,
    shading: cp.shading,
    border: isBorderDrawn(border) ? border : undefined,
    vertAlign: cp.vertAlign ?? "baseline",
    caps: cp.caps ?? false,
    smallCaps: cp.smallCaps ?? false,
    hidden: cp.hidden ?? false,
    spacing: clampNumber(cp.spacing ?? 0, -100, 100, 0),
    scale: clampNumber(cp.scale ?? 100, 1, 600, 100),
    position: clampNumber(cp.position ?? 0, -800, 800, 0),
    kern: clampNumber(cp.kern ?? 0, 0, 1638, 0),
    emphasis: cp.emphasis ?? "none",
    ligatures: cp.ligatures,
    outline: cp.outline ?? false,
    shadow: cp.shadow ?? false,
    emboss: cp.emboss ?? false,
    engrave: cp.engrave ?? false,
    textEffects: cp.textEffects,
    link: cp.link,
    ins: cp.ins,
    del: cp.del,
    fmt: cp.fmtChange?.rev,
    noProof: cp.noProof ?? false,
    lang: cp.lang,
    rtl: cp.rtl ?? false,
    cs: cp.cs ?? false,
    csOff: cp.cs === false,
    fontCs:
      typeof cp.fontCs === "string" && cp.fontCs.length > 0
        ? cp.fontCs
        : baseFont,
    fontEa:
      typeof cp.fontEa === "string" && cp.fontEa.length > 0
        ? cp.fontEa
        : undefined,
    sizeCs: clampNumber(cp.sizeCs ?? size, 1, 1638, size),
    boldCs: cp.boldCs ?? cp.bold ?? false,
    italicCs: cp.italicCs ?? cp.italic ?? false,
  };
}

function toResolvedPara(
  p: WordDocParaProps,
  styleName: string,
  styleFontSize: number,
): WordDocResolvedPara {
  const indentLeft = clampNumber(
    p.indentLeft ?? 0,
    -WORD_DOC_MAX_INDENT,
    WORD_DOC_MAX_INDENT,
    0,
  );
  const indentRight = clampNumber(
    p.indentRight ?? 0,
    -WORD_DOC_MAX_INDENT,
    WORD_DOC_MAX_INDENT,
    0,
  );
  const indentFirst = clampNumber(
    p.indentFirst ?? 0,
    -WORD_DOC_MAX_INDENT,
    WORD_DOC_MAX_INDENT,
    0,
  );
  const indentChars: [number, number, number] = [
    clampNumber(
      p.indentLeftChars ?? 0,
      -WORD_DOC_MAX_INDENT,
      WORD_DOC_MAX_INDENT,
      0,
    ),
    clampNumber(
      p.indentRightChars ?? 0,
      -WORD_DOC_MAX_INDENT,
      WORD_DOC_MAX_INDENT,
      0,
    ),
    clampNumber(
      p.indentFirstChars ?? 0,
      -WORD_DOC_MAX_INDENT,
      WORD_DOC_MAX_INDENT,
      0,
    ),
  ];

  const charUnitSize = clampNumber(styleFontSize, 1, 1638, 12);
  const finalIndentLeft =
    indentChars[0] !== 0
      ? clampNumber(
          indentChars[0] * charUnitSize,
          -WORD_DOC_MAX_INDENT,
          WORD_DOC_MAX_INDENT,
          indentLeft,
        )
      : indentLeft;
  const finalIndentRight =
    indentChars[1] !== 0
      ? clampNumber(
          indentChars[1] * charUnitSize,
          -WORD_DOC_MAX_INDENT,
          WORD_DOC_MAX_INDENT,
          indentRight,
        )
      : indentRight;
  const finalIndentFirst =
    indentChars[2] !== 0
      ? clampNumber(
          indentChars[2] * charUnitSize,
          -WORD_DOC_MAX_INDENT,
          WORD_DOC_MAX_INDENT,
          indentFirst,
        )
      : indentFirst;

  const rawLs = p.lineSpacing ?? { rule: "multiple", value: 1.0 };
  let lineSpacing: WordDocLineSpacing;
  if (rawLs.rule === "atLeast") {
    lineSpacing = {
      rule: "atLeast",
      value: clampNumber(rawLs.value, 0, WORD_DOC_MAX_INDENT, 0),
    };
  } else if (rawLs.rule === "exactly") {
    lineSpacing = {
      rule: "exactly",
      value: clampNumber(rawLs.value, 0.7, WORD_DOC_MAX_INDENT, 12),
    };
  } else {
    lineSpacing = {
      rule: "multiple",
      value: clampNumber(rawLs.value, 0.06, 132, 1.0),
    };
  }

  const tabs = (p.tabs ?? [])
    .filter((t) => t.align !== "clear" && Number.isFinite(t.pos))
    .slice()
    .sort((a, b) => a.pos - b.pos);

  const normalizedBorders = normalizeBorders(
    p.borders as WordDocBorders | undefined,
  );
  const outlineLevel =
    typeof p.outlineLevel === "number" && p.outlineLevel < 9
      ? p.outlineLevel
      : undefined;
  const numbering =
    p.numbering &&
    typeof p.numbering === "object" &&
    "num" in p.numbering &&
    typeof (p.numbering as WordDocNumRef).num === "number" &&
    (p.numbering as WordDocNumRef).num !== 0
      ? (p.numbering as WordDocNumRef)
      : undefined;

  return {
    style: styleName,
    align: p.align ?? "left",
    kashida: p.kashida ?? "none",
    indentLeft: finalIndentLeft,
    indentRight: finalIndentRight,
    indentFirst: finalIndentFirst,
    spaceBefore: p.spaceBeforeAuto
      ? WORD_DOC_AUTO_SPACING
      : clampNumber(p.spaceBefore ?? 0, 0, WORD_DOC_MAX_INDENT, 0),
    spaceAfter: p.spaceAfterAuto
      ? WORD_DOC_AUTO_SPACING
      : clampNumber(p.spaceAfter ?? 0, 0, WORD_DOC_MAX_INDENT, 0),
    beforeAuto: Boolean(p.spaceBeforeAuto),
    afterAuto: Boolean(p.spaceAfterAuto),
    lineSpacing,
    contextualSpacing: Boolean(p.contextualSpacing),
    mirrorIndents: Boolean(p.mirrorIndents),
    adjustRightIndent:
      typeof p.adjustRightIndent === "boolean" ? p.adjustRightIndent : true,
    keepNext: Boolean(p.keepNext),
    keepLines: Boolean(p.keepLines),
    pageBreakBefore: Boolean(p.pageBreakBefore),
    widowControl: typeof p.widowControl === "boolean" ? p.widowControl : true,
    outlineLevel,
    numbering,
    tabs,
    shading: p.shading,
    borders: anyBordersDrawn(normalizedBorders) ? normalizedBorders : undefined,
    bidi: Boolean(p.bidi),
    dropCap:
      typeof p.dropCap === "number"
        ? Math.max(0, Math.min(10, Math.floor(p.dropCap)))
        : 0,
    dropCapMargin: Boolean(p.dropCapMargin),
    dropCapDistance: clampNumber(
      typeof p.dropCapDistance === "number" ? p.dropCapDistance : 0,
      0,
      WORD_DOC_MAX_INDENT,
      0,
    ),
    dropCapFont:
      typeof p.dropCapFont === "string" && p.dropCapFont.trim().length > 0
        ? p.dropCapFont
        : undefined,
    suppressHyphens: Boolean(p.suppressHyphens),
    suppressLineNumbers: Boolean(p.suppressLineNumbers),
    kinsoku: typeof p.kinsoku === "boolean" ? p.kinsoku : true,
    wordWrap: typeof p.wordWrap === "boolean" ? p.wordWrap : true,
    overflowPunct:
      typeof p.overflowPunct === "boolean" ? p.overflowPunct : true,
    topLinePunct: Boolean(p.topLinePunct),
    autoSpaceDE: typeof p.autoSpaceDE === "boolean" ? p.autoSpaceDE : true,
    autoSpaceDN: typeof p.autoSpaceDN === "boolean" ? p.autoSpaceDN : true,
    snapToGrid: typeof p.snapToGrid === "boolean" ? p.snapToGrid : true,
    indentChars,
  };
}

/**
 * Resolve effective character properties following ECMA-376 §17.7.2 precedence:
 * document defaults -> table style -> paragraph style chain -> character style chain -> direct formatting.
 */
export function resolveEffectiveCharProps(
  source: Y.Doc | WordDocStyleSheet,
  paraStyleId?: string | null,
  directCharProps?: WordDocCharProps | null,
  tableCharProps?: WordDocCharProps | null,
): WordDocEffectiveCharResult {
  const sheet = asStyleSheet(source);
  let defaults = structuredClone(sheet.defaultChr);
  if (tableCharProps) {
    const tPatch = structuredClone(tableCharProps);
    delete tPatch.style;
    defaults = overlayCharProps(defaults, tPatch);
  }
  const { chr: afterPara } = paraStylePropsOver(
    sheet,
    paraStyleId ?? "Normal",
    {},
    defaults,
  );
  let cp = afterPara;

  const charStyleId = directCharProps?.style;
  if (charStyleId) {
    for (const s of resolveStyleChain(sheet, charStyleId)) {
      if ((s.kind === "character" || s.kind === "paragraph") && s.chr) {
        cp = overlayCharProps(cp, s.chr);
      }
    }
  }

  // Only direct run formatting owns a symbol font (`w:sym`).
  delete cp.symFont;

  if (directCharProps) {
    const direct = structuredClone(directCharProps);
    delete direct.style;
    cp = overlayCharProps(cp, direct);
  }

  return {
    props: cp,
    resolved: toResolvedChar(cp),
  };
}

/**
 * Resolve effective paragraph properties following ECMA-376 §17.7.2 precedence:
 * document defaults -> table style -> paragraph style chain -> direct formatting.
 */
export function resolveEffectiveParaProps(
  source: Y.Doc | WordDocStyleSheet,
  directParaProps?: WordDocParaProps | null,
  tableParaProps?: WordDocParaProps | null,
): WordDocEffectiveParaResult {
  const sheet = asStyleSheet(source);
  const directNorm = directParaProps ? structuredClone(directParaProps) : {};
  const styleId = directNorm.style ?? "Normal";

  let defaults = structuredClone(sheet.defaultPara);
  if (tableParaProps) {
    const tPatch = structuredClone(tableParaProps);
    delete tPatch.style;
    defaults = overlayParaProps(defaults, tPatch);
  }

  const { para: basePara } = paraStylePropsOver(sheet, styleId, defaults, {});
  const merged = overlayParaProps(basePara, directNorm);
  const styleFontSize = resolveEffectiveCharProps(sheet, styleId).resolved.size;

  return {
    props: merged,
    resolved: toResolvedPara(merged, styleId, styleFontSize),
  };
}

function hasExplicitParaIndent(
  pt: number | null | undefined,
  chars: number | null | undefined,
): boolean {
  return (
    (typeof pt === "number" && Number.isFinite(pt)) ||
    (typeof chars === "number" && Number.isFinite(chars) && chars !== 0)
  );
}

/**
 * Determine whether the paragraph style chain for `styleId` sets indents over
 * a style-inherited list level (mirroring `wordmodel::StyleSheet::indents_over_list`).
 */
function styleIndentsOverList(
  sheet: WordDocStyleSheet,
  styleId: string,
): { readonly left: boolean; readonly first: boolean } {
  const chain = resolveStyleChain(sheet, styleId);
  let listIdx = -1;
  for (let i = chain.length - 1; i >= 0; i -= 1) {
    if (
      chain[i]?.para?.numbering !== undefined &&
      chain[i]?.para?.numbering !== null
    ) {
      listIdx = i;
      break;
    }
  }
  if (listIdx === -1) return { left: false, first: false };
  let left = false;
  let first = false;
  for (let i = listIdx; i < chain.length; i += 1) {
    const p = chain[i]?.para;
    if (!p) continue;
    if (hasExplicitParaIndent(p.indentLeft, p.indentLeftChars)) left = true;
    if (hasExplicitParaIndent(p.indentFirst, p.indentFirstChars)) first = true;
  }
  return { left, first };
}

/**
 * Compute effective `indentLeft` and `indentFirst` (in pt) for a paragraph,
 * matching `wordcraft-layout::para::paragraph::list_indents`:
 * - List level `indent` / `hanging` apply unless overridden by direct paragraph
 *   indents or (when numbering is inherited from a style) by that style or a
 *   style based on it (`indents_over_list`).
 * - Explicit OOXML list suppression (`directProps.numbering.num === 0`) drops
 *   inherited style indents to `0` unless the paragraph sets its own.
 */
export function resolveEffectiveListParaIndents(
  numberingSource: Y.Doc | WordDocNumberingData,
  styleSource: Y.Doc | WordDocStyleSheet,
  directProps: WordDocParaProps | null | undefined,
  resolved: Pick<
    WordDocResolvedPara,
    "indentLeft" | "indentFirst" | "numbering"
  >,
): { readonly indentLeft: number; readonly indentFirst: number } {
  const ownLeft = hasExplicitParaIndent(
    directProps?.indentLeft,
    directProps?.indentLeftChars,
  );
  const ownFirst = hasExplicitParaIndent(
    directProps?.indentFirst,
    directProps?.indentFirstChars,
  );
  const numbering = resolved.numbering;
  if (!numbering) {
    if (
      directProps?.numbering &&
      typeof directProps.numbering === "object" &&
      directProps.numbering.num === 0
    ) {
      return {
        indentLeft: ownLeft ? resolved.indentLeft : 0,
        indentFirst: ownFirst ? resolved.indentFirst : 0,
      };
    }
    return {
      indentLeft: resolved.indentLeft,
      indentFirst: resolved.indentFirst,
    };
  }

  const sheet = asStyleSheet(styleSource);
  const hasDirectNumbering =
    directProps?.numbering !== undefined && directProps?.numbering !== null;
  const styleOver = hasDirectNumbering
    ? { left: false, first: false }
    : styleIndentsOverList(sheet, directProps?.style ?? "Normal");

  const clampedLevel = Number.isFinite(numbering.level)
    ? Math.max(0, Math.min(8, Math.floor(numbering.level)))
    : 0;
  const lvl = getWordNumberingLevel(
    numberingSource,
    numbering.num,
    clampedLevel,
  );
  const lvlIndent =
    typeof lvl?.indent === "number" && Number.isFinite(lvl.indent)
      ? Math.min(WORD_DOC_MAX_INDENT, Math.max(0, lvl.indent))
      : 36 * (clampedLevel + 1);
  const rawHanging =
    typeof lvl?.hanging === "number" && Number.isFinite(lvl.hanging)
      ? lvl.hanging
      : 18;

  const indentLeft =
    ownLeft || styleOver.left ? resolved.indentLeft : lvlIndent;
  let indentFirst: number;
  if (ownFirst || styleOver.first) {
    indentFirst = resolved.indentFirst;
  } else if (rawHanging < 0) {
    indentFirst = Math.min(WORD_DOC_MAX_INDENT, -rawHanging);
  } else if (rawHanging > 0) {
    const hang = Math.min(Math.max(0, indentLeft), rawHanging);
    indentFirst = hang > 0 ? -hang : 0;
  } else {
    indentFirst = 0;
  }
  return { indentLeft, indentFirst };
}

/**
 * Resolve a table style with its cycle-safe `basedOn` chain merged.
 */
export function resolveEffectiveTableStyle(
  source: Y.Doc | WordDocStyleSheet,
  tableStyleId: string,
): WordDocTableStyleProps | null {
  const sheet = asStyleSheet(source);
  const chain = resolveStyleChain(sheet, tableStyleId).filter(
    (s) => s.kind === "table",
  );
  if (chain.length === 0 || chain[chain.length - 1].id !== tableStyleId) {
    return null;
  }
  let para: WordDocParaProps = {};
  let chr: WordDocCharProps = {};
  let parts: WordDocTableStyleParts = {};
  for (const s of chain) {
    if (s.para) para = overlayParaProps(para, s.para);
    if (s.chr) chr = overlayCharProps(chr, s.chr);
    if (s.table) parts = overlayTableStyleParts(parts, s.table);
  }
  delete para.style;
  delete chr.style;
  return { para, chr, parts };
}

function sanitizeOptionalFontName(
  raw: unknown,
  fieldPath: string,
): string | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (typeof raw !== "string") {
    throw new Error(`Invalid font name type for ${fieldPath}`);
  }
  if (!raw.trim()) return undefined;
  const sanitized = sanitizeWordFontName(raw);
  if (!sanitized) {
    throw new Error(`Unsafe or invalid font name for ${fieldPath}: ${raw}`);
  }
  return sanitized;
}

function sanitizeCharPropsFonts(
  chr: WordDocCharProps | undefined,
  prefix: string,
): WordDocCharProps | undefined {
  if (!chr) return undefined;
  const copy = structuredClone(chr);
  if (copy.font !== undefined) {
    const clean = sanitizeOptionalFontName(copy.font, `${prefix}.font`);
    if (clean) copy.font = clean;
    else delete copy.font;
  }
  if (copy.fontEa !== undefined) {
    const clean = sanitizeOptionalFontName(copy.fontEa, `${prefix}.fontEa`);
    if (clean) copy.fontEa = clean;
    else delete copy.fontEa;
  }
  if (copy.fontCs !== undefined) {
    const clean = sanitizeOptionalFontName(copy.fontCs, `${prefix}.fontCs`);
    if (clean) copy.fontCs = clean;
    else delete copy.fontCs;
  }
  if (copy.symFont !== undefined) {
    const clean = sanitizeOptionalFontName(copy.symFont, `${prefix}.symFont`);
    if (clean) copy.symFont = clean;
    else delete copy.symFont;
  }
  return copy;
}

function sanitizeParaPropsFonts(
  para: WordDocParaProps | undefined,
  prefix: string,
): WordDocParaProps | undefined {
  if (!para) return undefined;
  const copy = structuredClone(para);
  if (copy.dropCapFont !== undefined) {
    const clean = sanitizeOptionalFontName(
      copy.dropCapFont,
      `${prefix}.dropCapFont`,
    );
    if (clean) copy.dropCapFont = clean;
    else delete copy.dropCapFont;
  }
  return copy;
}

function sanitizeTablePartsFonts(
  table: WordDocTableStyleParts | null | undefined,
  prefix: string,
): WordDocTableStyleParts | null | undefined {
  if (!table) return table;
  const copy = structuredClone(table);
  if (copy.headerChr) {
    copy.headerChr = sanitizeCharPropsFonts(
      copy.headerChr,
      `${prefix}.headerChr`,
    );
  }
  if (copy.bandChr) {
    copy.bandChr = sanitizeCharPropsFonts(copy.bandChr, `${prefix}.bandChr`);
  }
  if (copy.firstColChr) {
    copy.firstColChr = sanitizeCharPropsFonts(
      copy.firstColChr,
      `${prefix}.firstColChr`,
    );
  }
  if (copy.lastColChr) {
    copy.lastColChr = sanitizeCharPropsFonts(
      copy.lastColChr,
      `${prefix}.lastColChr`,
    );
  }
  if (copy.totalChr) {
    copy.totalChr = sanitizeCharPropsFonts(copy.totalChr, `${prefix}.totalChr`);
  }
  if (copy.colBandChr) {
    copy.colBandChr = sanitizeCharPropsFonts(
      copy.colBandChr,
      `${prefix}.colBandChr`,
    );
  }
  if (copy.regions) {
    for (const [part, fmt] of Object.entries(copy.regions)) {
      if (fmt?.chr) {
        fmt.chr = sanitizeCharPropsFonts(
          fmt.chr,
          `${prefix}.regions.${part}.chr`,
        );
      }
    }
  }
  return copy;
}

function writeStyleSheet(
  ydoc: Y.Doc,
  sheet: WordDocStyleSheet,
  origin?: unknown,
): void {
  ensureWordDocRoot(ydoc, origin);
  const meta = getWordDocMeta(ydoc);
  if (!meta) return;

  ydoc.transact(() => {
    const payload: Record<string, unknown> = {
      defaultChr: structuredClone(sheet.defaultChr),
      defaultPara: structuredClone(sheet.defaultPara),
      defaultParaPresent: sheet.defaultParaPresent,
      styles: structuredClone(sheet.styles),
    };
    if (sheet.latentStyles !== undefined && sheet.latentStyles !== null) {
      payload.latentStyles = sheet.latentStyles;
    }
    meta.set("styles", payload);
  }, origin);
}

export function generateUniqueStyleId(
  sheet: WordDocStyleSheet,
  name: string,
): string {
  const existing = new Set(sheet.styles.map((s) => s.id));
  const alphanumeric = name.replace(/[^A-Za-z0-9]/g, "");
  const base = alphanumeric.length > 0 ? alphanumeric : "Style";
  if (!existing.has(base)) return base;
  for (let i = 1; i < 10_000; i++) {
    const candidate = `${base}${i}`;
    if (!existing.has(candidate)) return candidate;
  }
  return `${base}${Date.now()}`;
}

/**
 * Create a custom style in `meta.styles`, sanitizing all font names and
 * validating against `basedOn` cycles.
 */
export function createCustomStyle(
  ydoc: Y.Doc,
  input: WordDocCreateStyleInput,
  origin?: unknown,
): WordDocStyle {
  const trimmedName = input.name.trim();
  if (!trimmedName) {
    throw new Error("Style name must be non-empty");
  }
  const sheet = getWordDocStyleSheet(ydoc);
  const id = input.id?.trim() || generateUniqueStyleId(sheet, trimmedName);
  if (sheet.styles.some((s) => s.id === id)) {
    throw new Error(`Style already exists: ${id}`);
  }
  if (wouldCreateStyleCycle(sheet, id, input.basedOn)) {
    throw new Error(`Style basedOn cycle detected for ${id}`);
  }

  const style: WordDocStyle = {
    id,
    name: trimmedName,
    kind: input.kind ?? "paragraph",
    basedOn: input.basedOn ?? null,
    next: input.next ?? null,
    linked: input.linked ?? null,
    para: sanitizeParaPropsFonts(input.para, `style(${id}).para`) ?? {},
    chr: sanitizeCharPropsFonts(input.chr, `style(${id}).chr`) ?? {},
    priority: input.priority ?? null,
    quick: Boolean(input.quick),
    hidden: Boolean(input.hidden),
    builtin: false,
    locked: Boolean(input.locked),
    default: Boolean(input.default),
    table: sanitizeTablePartsFonts(input.table, `style(${id}).table`) ?? null,
  };

  sheet.styles.push(style);
  writeStyleSheet(ydoc, sheet, origin);
  return structuredClone(style);
}

/**
 * Update an existing style in `meta.styles`, sanitizing font names and
 * guarding against `basedOn` cycles.
 */
export function updateStyle(
  ydoc: Y.Doc,
  styleId: string,
  patch: WordDocUpdateStylePatch,
  origin?: unknown,
): WordDocStyle {
  const sheet = getWordDocStyleSheet(ydoc);
  const idx = sheet.styles.findIndex((s) => s.id === styleId);
  if (idx === -1) {
    throw new Error(`Style not found: ${styleId}`);
  }

  if (
    patch.basedOn !== undefined &&
    wouldCreateStyleCycle(sheet, styleId, patch.basedOn)
  ) {
    throw new Error(`Style basedOn cycle detected for ${styleId}`);
  }

  const current = sheet.styles[idx];
  const updated: WordDocStyle = structuredClone(current);

  if (patch.name !== undefined) {
    const trimmed = patch.name.trim();
    if (!trimmed) throw new Error("Style name must be non-empty");
    updated.name = trimmed;
  }
  if (patch.basedOn !== undefined) updated.basedOn = patch.basedOn;
  if (patch.next !== undefined) updated.next = patch.next;
  if (patch.linked !== undefined) updated.linked = patch.linked;
  if (patch.para !== undefined) {
    updated.para =
      patch.para === null
        ? {}
        : (sanitizeParaPropsFonts(patch.para, `style(${styleId}).para`) ?? {});
  }
  if (patch.chr !== undefined) {
    updated.chr =
      patch.chr === null
        ? {}
        : (sanitizeCharPropsFonts(patch.chr, `style(${styleId}).chr`) ?? {});
  }
  if (patch.priority !== undefined) updated.priority = patch.priority;
  if (patch.quick !== undefined) updated.quick = patch.quick;
  if (patch.hidden !== undefined) updated.hidden = patch.hidden;
  if (patch.locked !== undefined) updated.locked = patch.locked;
  if (patch.default !== undefined) updated.default = patch.default;
  if (patch.table !== undefined) {
    updated.table = sanitizeTablePartsFonts(
      patch.table,
      `style(${styleId}).table`,
    );
  }

  sheet.styles[idx] = updated;
  writeStyleSheet(ydoc, sheet, origin);
  return structuredClone(updated);
}

/**
 * Remove a non-builtin custom style and cleanly rebase dependent styles onto
 * the removed style's `basedOn`.
 */
export function deleteCustomStyle(
  ydoc: Y.Doc,
  styleId: string,
  origin?: unknown,
): WordDocStyle | null {
  const sheet = getWordDocStyleSheet(ydoc);
  const idx = sheet.styles.findIndex((s) => s.id === styleId);
  if (idx === -1) return null;
  const target = sheet.styles[idx];
  if (target.builtin) {
    throw new Error(`Cannot delete built-in style: ${styleId}`);
  }

  const [removed] = sheet.styles.splice(idx, 1);
  for (const s of sheet.styles) {
    if (s.basedOn === styleId) {
      s.basedOn =
        removed.basedOn && removed.basedOn !== s.id ? removed.basedOn : null;
    }
    if (s.next === styleId) s.next = null;
    if (s.linked === styleId) s.linked = null;
  }

  writeStyleSheet(ydoc, sheet, origin);
  return removed;
}

export function updateDocumentStyleDefaults(
  ydoc: Y.Doc,
  defaults: {
    readonly defaultChr?: WordDocCharProps;
    readonly defaultPara?: WordDocParaProps;
  },
  origin?: unknown,
): WordDocStyleSheet {
  const sheet = getWordDocStyleSheet(ydoc);
  if (defaults.defaultChr !== undefined) {
    sheet.defaultChr =
      sanitizeCharPropsFonts(defaults.defaultChr, "defaultChr") ?? {};
  }
  if (defaults.defaultPara !== undefined) {
    sheet.defaultPara =
      sanitizeParaPropsFonts(defaults.defaultPara, "defaultPara") ?? {};
    sheet.defaultParaPresent = true;
  }
  writeStyleSheet(ydoc, sheet, origin);
  return sheet;
}

/**
 * Apply a paragraph or character style ID to a paragraph.
 */
export function applyStyleToParagraph(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  styleId: string | null,
  origin?: unknown,
): void {
  if (styleId !== null) {
    const sheet = getWordDocStyleSheet(ydoc);
    const style = sheet.styles.find((s) => s.id === styleId);
    if (!style) {
      throw new Error(`Style not found: ${styleId}`);
    }
    if (style.kind === "character") {
      const ytext = getParagraphYText(ydoc, storyId, blockId);
      if (ytext && ytext.length > 0) {
        formatParagraphRange(
          ydoc,
          storyId,
          blockId,
          0,
          ytext.length,
          { style: styleId },
          origin,
        );
      } else {
        setParagraphMark(ydoc, storyId, blockId, { style: styleId }, origin);
      }
      return;
    }
  }
  setParagraphProps(ydoc, storyId, blockId, { style: styleId }, origin);
}

function stripNonFormattingCharProps(
  raw: WordDocCharProps | undefined,
): WordDocCharProps {
  if (!raw) return {};
  const out: WordDocCharProps = {};
  for (const [key, val] of Object.entries(raw)) {
    if (val === undefined || val === null) continue;
    if (CHAR_NON_FORMATTING_KEYS.has(key)) continue;
    out[key] = structuredClone(val);
  }
  return out;
}

function stripNonFormattingParaProps(
  raw: WordDocParaProps | undefined,
): WordDocParaProps {
  if (!raw) return {};
  const out: WordDocParaProps = {};
  for (const key of PARA_FORMATTING_KEYS) {
    const val = raw[key];
    if (val !== undefined && val !== null) {
      out[key] = structuredClone(val);
    }
  }
  return out;
}

function readCharPropsAtOffset(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
): WordDocCharProps {
  const block = getStoryBlock(ydoc, storyId, blockId);
  if (!block || block.kind !== "para") return {};
  const ops = getParagraphDelta(ydoc, storyId, blockId);
  if (ops.length === 0) {
    return stripNonFormattingCharProps(block.mark);
  }
  const clamped = clampUtf16Offset(block.text, utf16Offset);
  let cursor = 0;
  let lastAttrs: WordDocCharProps | undefined;
  for (const op of ops) {
    const len = typeof op.insert === "string" ? op.insert.length : 1;
    const opEnd = cursor + len;
    if (
      clamped < opEnd ||
      (clamped === opEnd && clamped === block.text.length)
    ) {
      if (
        clamped === cursor &&
        lastAttrs &&
        clamped > 0 &&
        cursor === block.text.length
      ) {
        return stripNonFormattingCharProps(lastAttrs);
      }
      if (op.attributes) {
        return stripNonFormattingCharProps(op.attributes);
      }
      return {};
    }
    lastAttrs = op.attributes;
    cursor = opEnd;
  }
  return stripNonFormattingCharProps(lastAttrs ?? block.mark);
}

function getSelectedParagraphIds(
  ydoc: Y.Doc,
  selection: WordDocTextSelection,
): string[] {
  const ordered = listOrderedStoryBlocks(ydoc, selection.storyId);
  const { start, end } = normalizeTextSelectionOrder(ydoc, selection);
  const startIdx = ordered.findIndex((b) => b.blockId === start.blockId);
  const endIdx = ordered.findIndex((b) => b.blockId === end.blockId);
  if (startIdx === -1 || endIdx === -1) return [];
  const lo = Math.min(startIdx, endIdx);
  const hi = Math.max(startIdx, endIdx);
  const ids: string[] = [];
  for (let i = lo; i <= hi; i++) {
    if (ordered[i].kind === "para") {
      ids.push(ordered[i].blockId);
    }
  }
  return ids;
}

function listTableCellParagraphs(
  ydoc: Y.Doc,
  storyId: string,
  tableBlockId: string,
  startRowId: string,
  startColId: string,
  endRowId: string,
  endColId: string,
): Array<{ storyId: string; blockId: string }> {
  const tableBlock = getStoryBlock(ydoc, storyId, tableBlockId);
  if (!tableBlock || tableBlock.kind !== "table") return [];
  const gridColsMap = tableBlock.map.get("gridCols");
  const rowsMap = tableBlock.map.get("rows");
  const cellsMap = tableBlock.map.get("cells");
  if (
    !(gridColsMap instanceof Y.Map) ||
    !(rowsMap instanceof Y.Map) ||
    !(cellsMap instanceof Y.Map)
  ) {
    return [];
  }

  const orderedCols: string[] = [];
  gridColsMap.forEach((raw, id) => {
    const obj = toPlainObject(raw);
    if (typeof obj?.order === "string") orderedCols.push(id);
  });
  orderedCols.sort((a, b) => {
    const oa = String(toPlainObject(gridColsMap.get(a))?.order ?? "");
    const ob = String(toPlainObject(gridColsMap.get(b))?.order ?? "");
    return oa === ob ? a.localeCompare(b) : oa < ob ? -1 : 1;
  });

  const orderedRows: string[] = [];
  rowsMap.forEach((raw, id) => {
    const obj = toPlainObject(raw);
    if (typeof obj?.order === "string") orderedRows.push(id);
  });
  orderedRows.sort((a, b) => {
    const oa = String(toPlainObject(rowsMap.get(a))?.order ?? "");
    const ob = String(toPlainObject(rowsMap.get(b))?.order ?? "");
    return oa === ob ? a.localeCompare(b) : oa < ob ? -1 : 1;
  });

  const r1 = orderedRows.indexOf(startRowId);
  const r2 = orderedRows.indexOf(endRowId);
  const c1 = orderedCols.indexOf(startColId);
  const c2 = orderedCols.indexOf(endColId);
  if (r1 === -1 || r2 === -1 || c1 === -1 || c2 === -1) return [];

  const rowLo = Math.min(r1, r2);
  const rowHi = Math.max(r1, r2);
  const colLo = Math.min(c1, c2);
  const colHi = Math.max(c1, c2);
  const rowSet = new Set(orderedRows.slice(rowLo, rowHi + 1));
  const colSet = new Set(orderedCols.slice(colLo, colHi + 1));

  const seenStories = new Set<string>();
  const targets: Array<{ storyId: string; blockId: string }> = [];

  cellsMap.forEach((rawCell) => {
    const cell = toPlainObject(rawCell);
    if (!cell) return;
    const rowId = typeof cell.rowId === "string" ? cell.rowId : "";
    const startCol = typeof cell.startColId === "string" ? cell.startColId : "";
    const endCol = typeof cell.endColId === "string" ? cell.endColId : startCol;
    const cellStoryId = typeof cell.storyId === "string" ? cell.storyId : "";
    if (!rowSet.has(rowId) || !cellStoryId || seenStories.has(cellStoryId)) {
      return;
    }
    const scIdx = orderedCols.indexOf(startCol);
    const ecIdx = orderedCols.indexOf(endCol);
    if (scIdx === -1 || ecIdx === -1) return;
    const overlaps = orderedCols
      .slice(Math.min(scIdx, ecIdx), Math.max(scIdx, ecIdx) + 1)
      .some((cid) => colSet.has(cid));
    if (!overlaps) return;

    seenStories.add(cellStoryId);
    for (const blk of listOrderedStoryBlocks(ydoc, cellStoryId)) {
      if (blk.kind === "para") {
        targets.push({ storyId: cellStoryId, blockId: blk.blockId });
      }
    }
  });

  return targets;
}

/**
 * Capture formatting (character + optionally paragraph props) from a live
 * selection, stripping links, tracked-change markers, and symbol-font identity.
 */
export function captureFormatPainterSnapshot(
  ydoc: Y.Doc,
  selection: WordDocSelection,
  options: WordDocCaptureFormatPainterOptions = {},
): WordDocFormatPainterSnapshot | null {
  const includePara = options.includePara ?? true;
  const resolveInherited = options.resolveInherited ?? false;

  if (selection.kind === "text") {
    const { start } = normalizeTextSelectionOrder(ydoc, selection);
    const block = getStoryBlock(ydoc, selection.storyId, start.blockId);
    if (!block || block.kind !== "para") return null;

    let charProps = readCharPropsAtOffset(
      ydoc,
      selection.storyId,
      start.blockId,
      start.offset,
    );
    let paraProps = includePara
      ? stripNonFormattingParaProps(block.props)
      : undefined;

    if (resolveInherited) {
      const sheet = getWordDocStyleSheet(ydoc);
      const paraStyle = block.props?.style ?? undefined;
      charProps = stripNonFormattingCharProps(
        resolveEffectiveCharProps(sheet, paraStyle, charProps).props,
      );
      if (includePara) {
        paraProps = stripNonFormattingParaProps(
          resolveEffectiveParaProps(sheet, block.props).props,
        );
      }
    }

    return {
      charProps,
      ...(includePara ? { paraProps } : {}),
      includePara,
      sourceSelectionKind: selection.kind,
    };
  }

  if (selection.kind === "object") {
    const block = getStoryBlock(ydoc, selection.storyId, selection.blockId);
    if (!block || block.kind !== "para") return null;
    const charProps = readCharPropsAtOffset(
      ydoc,
      selection.storyId,
      selection.blockId,
      selection.offset,
    );
    return {
      charProps,
      ...(includePara
        ? { paraProps: stripNonFormattingParaProps(block.props) }
        : {}),
      includePara,
      sourceSelectionKind: selection.kind,
    };
  }

  if (selection.kind === "tableCells") {
    const targets = listTableCellParagraphs(
      ydoc,
      selection.storyId,
      selection.tableBlockId,
      selection.startRowId,
      selection.startColId,
      selection.endRowId,
      selection.endColId,
    );
    if (targets.length === 0) return null;
    const first = targets[0];
    const block = getStoryBlock(ydoc, first.storyId, first.blockId);
    if (!block || block.kind !== "para") return null;
    const charProps = readCharPropsAtOffset(
      ydoc,
      first.storyId,
      first.blockId,
      0,
    );
    return {
      charProps,
      ...(includePara
        ? { paraProps: stripNonFormattingParaProps(block.props) }
        : {}),
      includePara,
      sourceSelectionKind: selection.kind,
    };
  }

  return null;
}

export interface WordDocFormatPainterTrackContext {
  readonly actor: WordDocRevisionActor;
  readonly trackChanges: boolean;
}

function replaceParaFormattingProps(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  nextParaProps: WordDocParaProps | undefined,
  origin?: unknown,
  trackCtx?: WordDocFormatPainterTrackContext,
): void {
  const clearPatch: Partial<Record<keyof WordDocParaProps, unknown>> = {};
  for (const key of PARA_FORMATTING_KEYS) {
    clearPatch[key] = null;
  }
  const cleanNext = stripNonFormattingParaProps(nextParaProps);
  const patch = { ...clearPatch, ...cleanNext };
  if (trackCtx?.trackChanges) {
    trackedFormatParagraphProps(ydoc, storyId, blockId, patch, trackCtx.actor, {
      origin,
      trackChanges: true,
    });
    return;
  }
  setParagraphProps(ydoc, storyId, blockId, patch, origin);
}

function replaceParagraphMarkFormatting(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  cleanChar: WordDocCharProps,
  origin?: unknown,
  trackCtx?: WordDocFormatPainterTrackContext,
): void {
  const block = getStoryBlock(ydoc, storyId, blockId);
  if (!block || block.kind !== "para") return;
  const clearPatch: Partial<Record<keyof WordDocCharProps, unknown>> = {};
  if (block.mark) {
    for (const key of Object.keys(block.mark)) {
      if (!CHAR_NON_FORMATTING_KEYS.has(key)) {
        clearPatch[key] = null;
      }
    }
  }
  const patch = { ...clearPatch, ...cleanChar };
  if (trackCtx?.trackChanges) {
    trackedFormatParagraphMark(ydoc, storyId, blockId, patch, trackCtx.actor, {
      origin,
      trackChanges: true,
    });
    return;
  }
  setParagraphMark(ydoc, storyId, blockId, patch, origin);
}

function applyCharSnapshotToParagraphRange(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  startOffset: number,
  endOffset: number,
  charProps: WordDocCharProps,
  origin?: unknown,
  trackCtx?: WordDocFormatPainterTrackContext,
): void {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return;
  const start = clampUtf16Offset(ytext, startOffset);
  const end = clampUtf16Offset(ytext, endOffset);
  const len = end - start;
  if (len <= 0) return;

  const cleanChar = stripNonFormattingCharProps(charProps);
  if (trackCtx?.trackChanges) {
    const combinedPatch: Partial<Record<keyof WordDocCharProps, unknown>> = {};
    for (const key of CLEARABLE_CHAR_PROP_KEYS) {
      combinedPatch[key] = null;
    }
    for (const [key, val] of Object.entries(cleanChar)) {
      combinedPatch[key as keyof WordDocCharProps] = val;
    }
    trackedFormatRange(
      ydoc,
      storyId,
      blockId,
      start,
      len,
      combinedPatch,
      trackCtx.actor,
      { origin, trackChanges: true },
    );
    return;
  }

  clearParagraphRangeFormatting(ydoc, storyId, blockId, start, len, origin);
  if (Object.keys(cleanChar).length > 0) {
    formatParagraphRange(
      ydoc,
      storyId,
      blockId,
      start,
      len,
      cleanChar as Record<string, unknown>,
      origin,
    );
  }
}

/**
 * Apply a captured Format Painter snapshot atomically to a target selection
 * (`text`, `object`, or `tableCells`).
 */
export function applyFormatPainterSnapshot(
  ydoc: Y.Doc,
  selection: WordDocSelection,
  snapshot: WordDocFormatPainterSnapshot,
  origin?: unknown,
  trackCtx?: WordDocFormatPainterTrackContext,
): boolean {
  const cleanChar = stripNonFormattingCharProps(snapshot.charProps);

  if (selection.kind === "text") {
    const blocksMap = getStoryBlocksMap(ydoc, selection.storyId);
    if (!blocksMap) return false;

    const { start, end } = normalizeTextSelectionOrder(ydoc, selection);
    const paraIds = getSelectedParagraphIds(ydoc, selection);
    if (paraIds.length === 0) return false;

    ydoc.transact(() => {
      if (isCollapsedWordSelection(selection)) {
        const block = getStoryBlock(ydoc, selection.storyId, start.blockId);
        if (!block || block.kind !== "para") return;
        if (block.text.length === 0) {
          replaceParagraphMarkFormatting(
            ydoc,
            selection.storyId,
            start.blockId,
            cleanChar,
            origin,
            trackCtx,
          );
        }
        if (snapshot.includePara) {
          replaceParaFormattingProps(
            ydoc,
            selection.storyId,
            start.blockId,
            snapshot.paraProps,
            origin,
            trackCtx,
          );
        }
        return;
      }

      if (paraIds.length === 1) {
        applyCharSnapshotToParagraphRange(
          ydoc,
          selection.storyId,
          paraIds[0],
          start.offset,
          end.offset,
          cleanChar,
          origin,
          trackCtx,
        );
        if (snapshot.includePara) {
          replaceParaFormattingProps(
            ydoc,
            selection.storyId,
            paraIds[0],
            snapshot.paraProps,
            origin,
            trackCtx,
          );
        }
        return;
      }

      for (let i = 0; i < paraIds.length; i++) {
        const pid = paraIds[i];
        const ytext = getParagraphYText(ydoc, selection.storyId, pid);
        if (!ytext) continue;
        const rangeStart = i === 0 ? start.offset : 0;
        const rangeEnd = i === paraIds.length - 1 ? end.offset : ytext.length;
        applyCharSnapshotToParagraphRange(
          ydoc,
          selection.storyId,
          pid,
          rangeStart,
          rangeEnd,
          cleanChar,
          origin,
          trackCtx,
        );
        if (snapshot.includePara) {
          replaceParaFormattingProps(
            ydoc,
            selection.storyId,
            pid,
            snapshot.paraProps,
            origin,
            trackCtx,
          );
        }
      }
    }, origin);
    return true;
  }

  if (selection.kind === "object") {
    const block = getStoryBlock(ydoc, selection.storyId, selection.blockId);
    if (!block || block.kind !== "para") return false;
    ydoc.transact(() => {
      applyCharSnapshotToParagraphRange(
        ydoc,
        selection.storyId,
        selection.blockId,
        selection.offset,
        selection.offset + 1,
        cleanChar,
        origin,
        trackCtx,
      );
      if (snapshot.includePara) {
        replaceParaFormattingProps(
          ydoc,
          selection.storyId,
          selection.blockId,
          snapshot.paraProps,
          origin,
          trackCtx,
        );
      }
    }, origin);
    return true;
  }

  if (selection.kind === "tableCells") {
    const targets = listTableCellParagraphs(
      ydoc,
      selection.storyId,
      selection.tableBlockId,
      selection.startRowId,
      selection.startColId,
      selection.endRowId,
      selection.endColId,
    );
    if (targets.length === 0) return false;
    ydoc.transact(() => {
      for (const target of targets) {
        const ytext = getParagraphYText(ydoc, target.storyId, target.blockId);
        if (ytext && ytext.length > 0) {
          applyCharSnapshotToParagraphRange(
            ydoc,
            target.storyId,
            target.blockId,
            0,
            ytext.length,
            cleanChar,
            origin,
            trackCtx,
          );
        } else {
          replaceParagraphMarkFormatting(
            ydoc,
            target.storyId,
            target.blockId,
            cleanChar,
            origin,
            trackCtx,
          );
        }
        if (snapshot.includePara) {
          replaceParaFormattingProps(
            ydoc,
            target.storyId,
            target.blockId,
            snapshot.paraProps,
            origin,
            trackCtx,
          );
        }
      }
    }, origin);
    return true;
  }

  return false;
}

/**
 * Bind a Format Painter snapshot to `WordDocSession.onSelectionCommit`, applying
 * formatting on the next committed selection (and disarming automatically unless
 * `options.locked` is true).
 */
export function attachFormatPainterOneShot(
  session: WordDocSession,
  snapshot: WordDocFormatPainterSnapshot,
  options: WordDocAttachFormatPainterOptions = {},
): WordDocFormatPainterBinding {
  let active = true;
  let unsubscribe: (() => void) | null = null;

  const dispose = () => {
    if (!active) return;
    active = false;
    unsubscribe?.();
    unsubscribe = null;
  };

  unsubscribe = session.registerSelectionCommitHook(({ selection }) => {
    if (!active || session.readonly) return;
    const applied = applyFormatPainterSnapshot(
      session.ydoc,
      selection,
      snapshot,
      session.localOrigin,
      session.isTrackingChanges()
        ? { actor: session.getRevisionActor(), trackChanges: true }
        : undefined,
    );
    if (applied) {
      options.onApplied?.(selection);
      if (!options.locked) {
        dispose();
      }
    }
  });

  return {
    isActive: () => active,
    dispose,
  };
}
