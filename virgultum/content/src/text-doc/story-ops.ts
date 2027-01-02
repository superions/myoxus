// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { generateFractionalIndexingKeyBetween } from "@virgultum/core/utils";
import * as Y from "yjs";

import type {
  WordHighlightId,
  WordTextColor,
  WordUnderlineStyle,
} from "./palettes";

export const TEXT_DOC_ROOT_KEY = "myoxus:text-doc";
export const TEXT_DOC_SCHEMA_VERSION = 1;

export const BODY_STORY_ID = "body";
export const HEADER_STORY_PREFIX = "header:";
export const FOOTER_STORY_PREFIX = "footer:";
export const FOOTNOTE_STORY_PREFIX = "footnote:";
export const ENDNOTE_STORY_PREFIX = "endnote:";
export const TEXTBOX_STORY_PREFIX = "textbox:";
export const CELL_STORY_PREFIX = "cell:";

export const TEXT_DOC_MAX_STORIES = 8_192;
export const TEXT_DOC_MAX_BLOCKS_PER_STORY = 65_536;
export const TEXT_DOC_MAX_TOTAL_BLOCKS = 131_072;
export const TEXT_DOC_MAX_OBJECTS = 131_072;
export const TEXT_DOC_MAX_REVISIONS = 65_536;
export const TEXT_DOC_MAX_TEXT_BYTES = 16 * 1024 * 1024;
export const TEXT_DOC_MAX_TABLE_ROWS = 32_767;
export const TEXT_DOC_MAX_TABLE_COLS = 63;
export const TEXT_DOC_MAX_TABLE_DEPTH = 18;

export type TextDocStoryKind =
  "body" | "header" | "footer" | "footnote" | "endnote" | "textbox" | "cell";

export type TextDocVMerge = "none" | "restart" | "continue";

export type TextDocRevisionKind = "insert" | "delete" | "format";

export interface TextDocRevisionMeta {
  kind: TextDocRevisionKind;
  author: string;
  date: string;
  moveName?: string;
  dateUtc?: string;
}

export interface TextDocPropChange<T> {
  rev: string;
  author?: string;
  date?: string;
  old: T;
}

export interface TextDocNumChange {
  rev: string;
  original?: string;
}

export interface TextDocCharProps {
  style?: string;
  font?: string;
  fontAsciiTheme?: string;
  fontHansiTheme?: string;
  symFont?: string;
  size?: number;
  bold?: boolean;
  italic?: boolean;
  underline?: WordUnderlineStyle;
  underlineColor?: [number, number, number];
  strike?: boolean;
  doubleStrike?: boolean;
  color?: WordTextColor;
  highlight?: WordHighlightId;
  shading?: [number, number, number];
  border?: Record<string, unknown>;
  vertAlign?: "baseline" | "superscript" | "subscript";
  caps?: boolean;
  smallCaps?: boolean;
  hidden?: boolean;
  webHidden?: boolean;
  snapToGrid?: boolean;
  spacing?: number;
  scale?: number;
  position?: number;
  kern?: number;
  outline?: boolean;
  shadow?: boolean;
  emboss?: boolean;
  engrave?: boolean;
  lang?: string;
  noProof?: boolean;
  rtl?: boolean;
  cs?: boolean;
  fontCs?: string;
  fontEa?: string;
  fontEaTheme?: string;
  fontCsTheme?: string;
  sizeCs?: number;
  boldCs?: boolean;
  italicCs?: boolean;
  langBidi?: string;
  langEa?: string;
  eastAsianLayout?: Record<string, unknown>;
  ligatures?: Record<string, boolean>;
  textEffects?: Record<string, unknown>;
  emphasis?: string;
  link?: string;
  linkTooltip?: string;
  linkHistory?: "off" | "omitted";
  ins?: string;
  del?: string;
  fmtChange?: TextDocPropChange<TextDocCharProps>;
  [key: string]: unknown;
}

export type TextDocAlign =
  "left" | "center" | "right" | "justify" | "distribute";

export interface TextDocLineSpacing {
  rule: "multiple" | "atLeast" | "exactly";
  value: number;
}

export interface TextDocNumRef {
  num: number;
  level: number;
}

export interface TextDocTabStop {
  pos: number;
  align?: "left" | "center" | "right" | "decimal" | "bar" | "clear";
  leader?: "none" | "dot" | "hyphen" | "underscore" | "middleDot";
}

export interface TextDocParaProps {
  style?: string;
  align?: TextDocAlign;
  kashida?: "none" | "short" | "medium" | "long";
  indentLeft?: number;
  indentRight?: number;
  indentFirst?: number;
  indentLeftChars?: number;
  indentRightChars?: number;
  indentFirstChars?: number;
  spaceBefore?: number;
  spaceAfter?: number;
  spaceBeforeAuto?: boolean;
  spaceAfterAuto?: boolean;
  lineSpacing?: TextDocLineSpacing;
  contextualSpacing?: boolean;
  mirrorIndents?: boolean;
  adjustRightIndent?: boolean;
  keepNext?: boolean;
  keepLines?: boolean;
  pageBreakBefore?: boolean;
  widowControl?: boolean;
  outlineLevel?: number;
  numbering?: TextDocNumRef;
  tabs?: TextDocTabStop[];
  shading?: [number, number, number];
  borders?: Record<string, unknown>;
  suppressHyphens?: boolean;
  suppressLineNumbers?: boolean;
  bidi?: boolean;
  textDirection?: string;
  dropCap?: number;
  dropCapMargin?: boolean;
  dropCapDistance?: number;
  dropCapFont?: string;
  frame?: Record<string, unknown>;
  kinsoku?: boolean;
  wordWrap?: boolean;
  overflowPunct?: boolean;
  topLinePunct?: boolean;
  autoSpaceDE?: boolean;
  autoSpaceDN?: boolean;
  numChange?: TextDocNumChange;
  fmtChange?: TextDocPropChange<TextDocParaProps>;
  snapToGrid?: boolean;
  textAlignment?: "auto" | "top" | "center" | "baseline" | "bottom";
  listItem?: number;
  ins?: string;
  del?: string;
  [key: string]: unknown;
}

export interface TextDocHeaderSet {
  default?: string;
  first?: string;
  even?: string;
}

export interface TextDocSectionProps {
  start?: "nextPage" | "continuous" | "evenPage" | "oddPage" | "nextColumn";
  pageW?: number;
  pageH?: number;
  landscape?: boolean;
  marginTop?: number;
  marginBottom?: number;
  marginLeft?: number;
  marginRight?: number;
  header?: number;
  footer?: number;
  headerGap?: number;
  footerGap?: number;
  gutter?: number;
  columns?: {
    count: number;
    space: number;
    separator: boolean;
    widths: Array<[number, number]>;
  };
  headers?: TextDocHeaderSet;
  footers?: TextDocHeaderSet;
  titlePage?: boolean;
  pageNumStart?: number | null;
  pageNumFormat?: string;
  chapterStyle?: number | null;
  chapterSep?: string | null;
  pageNumSet?: boolean;
  lineNumbers?: {
    countBy: number;
    start: number;
    distance: number;
    restart: "page" | "section" | "continuous";
  } | null;
  valign?: "top" | "center" | "justify" | "bottom";
  formProt?: boolean | null;
  pageBorders?: Record<string, unknown> | null;
  rtl?: boolean;
  textDirection?: "horizontal" | "down" | "up";
  textDirectionSet?: boolean;
  fmtChange?: TextDocPropChange<TextDocSectionProps> | null;
  docGrid?: {
    type: "default" | "lines" | "linesAndChars" | "snapToChars";
    linePitch: number;
    charSpace: number;
  } | null;
  footnotePr?: {
    pos?: "pageBottom" | "beneathText" | "sectEnd" | "docEnd";
    numFmt?: string;
    numStart?: number;
    numRestart?: "continuous" | "eachSect" | "eachPage";
  };
  endnotePr?: {
    pos?: "pageBottom" | "beneathText" | "sectEnd" | "docEnd";
    numFmt?: string;
    numStart?: number;
    numRestart?: "continuous" | "eachSect" | "eachPage";
  };
  paperSrcFirst?: number | null;
  paperSrcOther?: number | null;
  noEndnote?: boolean | null;
  footnoteColumns?: number | null;
  balanceColumns?: boolean | null;
  [key: string]: unknown;
}

export interface TextDocBreakEmbed {
  kind: "break";
  breakType: "page" | "column";
}

export interface TextDocObjectEmbed {
  objId: string;
}

export type TextDocTextEmbed = TextDocBreakEmbed | TextDocObjectEmbed;

export interface TextDocInlineObject {
  type:
    | "image"
    | "graphic"
    | "shape"
    | "group"
    | "equation"
    | "field"
    | "fieldStart"
    | "fieldEnd"
    | "controlStart"
    | "controlEnd"
    | "noteRef"
    | "bookmarkStart"
    | "bookmarkEnd"
    | "commentStart"
    | "commentEnd"
    | "permStart"
    | "permEnd"
    | "ruby"
    | "positionalTab"
    | "opaque";
  pairId?: string;
  blobKey?: string;
  packageMediaKey?: string;
  oleRef?: string;
  opaqueRef?: string;
  storyId?: string;
  [key: string]: unknown;
}

export interface TextDocTextDeltaOp {
  readonly insert: string | TextDocTextEmbed;
  readonly attributes?: Readonly<TextDocCharProps>;
}

export interface TextDocParaBlock {
  readonly kind: "para";
  readonly blockId: string;
  readonly order: string;
  readonly props?: TextDocParaProps;
  readonly mark?: TextDocCharProps;
  readonly section?: TextDocSectionProps;
  readonly text: Y.Text;
}

export interface TextDocTableBlock {
  readonly kind: "table";
  readonly blockId: string;
  readonly order: string;
  readonly props?: Record<string, unknown>;
  readonly controls?: Record<string, unknown>;
  readonly map: Y.Map<unknown>;
}

export type TextDocBlock = TextDocParaBlock | TextDocTableBlock;

export interface TextDocNumberingLevel {
  start: number;
  format: string;
  text: string;
  align: TextDocAlign;
  indent: number;
  hanging: number;
  suffix: "tab" | "space" | "nothing";
  chr: TextDocCharProps;
  restart: boolean;
  restartAfter?: number;
  tab?: number;
  legal: boolean;
  style?: string | null;
}

export interface TextDocAbstractNum {
  id: number;
  name?: string | null;
  levels: TextDocNumberingLevel[];
  nsid?: string;
  tmpl?: string;
  multiLevelType?: string;
  restartAfterSectionBreak?: boolean;
}

export interface TextDocNumInstance {
  id: number;
  abstractId: number;
  startOverrides?: Array<[number, number]>;
  levelOverrides?: unknown[];
}

export interface TextDocNumberingData {
  abstracts: TextDocAbstractNum[];
  nums: TextDocNumInstance[];
}

export function createTextDocId(): string {
  return crypto.randomUUID();
}

export function compareOrderAndId(
  aOrder: string,
  aId: string,
  bOrder: string,
  bId: string,
): number {
  if (aOrder !== bOrder) return aOrder < bOrder ? -1 : 1;
  if (aId !== bId) return aId < bId ? -1 : 1;
  return 0;
}

export function generateWordOrderKeyBetween(
  lower: string | null,
  upper: string | null,
): string {
  if (lower !== null && upper !== null && lower >= upper) {
    return generateFractionalIndexingKeyBetween(lower, null);
  }
  return generateFractionalIndexingKeyBetween(lower, upper);
}

/**
 * Clamp a UTF-16 code-unit offset inside a `Y.Text` without splitting a
 * surrogate pair.
 */
export function clampUtf16Offset(ytext: Y.Text, offset: number): number {
  const len = ytext.length;
  if (!Number.isFinite(offset) || offset <= 0) return 0;
  const target = Math.min(len, Math.floor(offset));
  if (target === 0 || target === len) return target;

  let cursor = 0;
  let prevTailCode: number | undefined;
  for (const op of ytext.toDelta() as TextDocTextDeltaOp[]) {
    if (typeof op.insert === "string") {
      const opLen = op.insert.length;
      const opEnd = cursor + opLen;
      if (target < opEnd) {
        const local = target - cursor;
        const prev = local > 0 ? op.insert.charCodeAt(local - 1) : prevTailCode;
        const curr = op.insert.charCodeAt(local);
        if (
          prev !== undefined &&
          prev >= 0xd800 &&
          prev <= 0xdbff &&
          curr >= 0xdc00 &&
          curr <= 0xdfff
        ) {
          return target - 1;
        }
        return target;
      }
      prevTailCode = opLen > 0 ? op.insert.charCodeAt(opLen - 1) : prevTailCode;
      cursor = opEnd;
    } else {
      prevTailCode = undefined;
      cursor += 1;
      if (target < cursor) {
        return cursor - 1;
      }
    }
  }
  return len;
}

export function toPlainObject(
  value: unknown,
): Record<string, unknown> | undefined {
  if (value instanceof Y.Map) {
    const out: Record<string, unknown> = {};
    value.forEach((v, k) => {
      out[k] =
        v instanceof Y.Map
          ? toPlainObject(v)
          : v instanceof Y.Array
            ? v.toJSON()
            : v;
    });
    return out;
  }
  if (typeof value === "object" && value !== null && !Array.isArray(value)) {
    return structuredClone(value) as Record<string, unknown>;
  }
  return undefined;
}

export function readMapField(
  container: Y.Map<unknown> | Record<string, unknown> | undefined,
  key: string,
): unknown {
  if (!container) return undefined;
  if (container instanceof Y.Map) {
    return container.get(key);
  }
  return container[key];
}

export function getTextDocRoot(ydoc: Y.Doc): Y.Map<unknown> | undefined {
  if (!ydoc.share.has(TEXT_DOC_ROOT_KEY)) return undefined;
  return ydoc.getMap<unknown>(TEXT_DOC_ROOT_KEY);
}

export function getTextDocMeta(ydoc: Y.Doc): Y.Map<unknown> | undefined {
  const root = getTextDocRoot(ydoc);
  const meta = root?.get("meta");
  return meta instanceof Y.Map ? meta : undefined;
}

export function getTextDocRevisions(ydoc: Y.Doc): Y.Map<unknown> | undefined {
  const root = getTextDocRoot(ydoc);
  const revisions = root?.get("revisions");
  return revisions instanceof Y.Map ? revisions : undefined;
}

export function getTextDocStories(ydoc: Y.Doc): Y.Map<unknown> | undefined {
  const root = getTextDocRoot(ydoc);
  const stories = root?.get("stories");
  return stories instanceof Y.Map ? stories : undefined;
}

export function getTextDocObjects(ydoc: Y.Doc): Y.Map<unknown> | undefined {
  const root = getTextDocRoot(ydoc);
  const objects = root?.get("objects");
  return objects instanceof Y.Map ? objects : undefined;
}

/**
 * Initialize a minimal valid `myoxus:text-doc` root structure if absent.
 */
export function ensureTextDocRoot(
  ydoc: Y.Doc,
  origin?: unknown,
): Y.Map<unknown> {
  const root = ydoc.getMap<unknown>(TEXT_DOC_ROOT_KEY);
  if (
    root.get("schemaVersion") === TEXT_DOC_SCHEMA_VERSION &&
    root.get("meta") instanceof Y.Map &&
    root.get("revisions") instanceof Y.Map &&
    root.get("stories") instanceof Y.Map &&
    root.get("objects") instanceof Y.Map
  ) {
    return root;
  }

  ydoc.transact(() => {
    if (root.get("schemaVersion") !== TEXT_DOC_SCHEMA_VERSION) {
      root.set("schemaVersion", TEXT_DOC_SCHEMA_VERSION);
    }
    let meta = root.get("meta");
    if (!(meta instanceof Y.Map)) {
      meta = new Y.Map();
      root.set("meta", meta);
    }
    const metaMap = meta as Y.Map<unknown>;
    if (!(metaMap.get("svgImages") instanceof Y.Map)) {
      metaMap.set("svgImages", new Y.Map());
    }
    if (!(root.get("revisions") instanceof Y.Map)) {
      root.set("revisions", new Y.Map());
    }
    if (!(root.get("objects") instanceof Y.Map)) {
      root.set("objects", new Y.Map());
    }
    let stories = root.get("stories");
    if (!(stories instanceof Y.Map)) {
      stories = new Y.Map();
      root.set("stories", stories);
    }
    const storiesMap = stories as Y.Map<unknown>;
    if (!(storiesMap.get(BODY_STORY_ID) instanceof Y.Map)) {
      const bodyStory = new Y.Map<unknown>();
      bodyStory.set("kind", "body");
      const blocks = new Y.Map<unknown>();
      const firstPara = new Y.Map<unknown>();
      firstPara.set("order", generateWordOrderKeyBetween(null, null));
      firstPara.set("kind", "para");
      firstPara.set("text", new Y.Text(""));
      blocks.set(createTextDocId(), firstPara);
      bodyStory.set("blocks", blocks);
      storiesMap.set(BODY_STORY_ID, bodyStory);
    }
  }, origin);

  return root;
}

export function getStoryMap(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
): Y.Map<unknown> | undefined {
  const stories = getTextDocStories(ydoc);
  const story = stories?.get(storyId);
  return story instanceof Y.Map ? story : undefined;
}

export function getStoryBlocksMap(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
): Y.Map<unknown> | undefined {
  const story = getStoryMap(ydoc, storyId);
  const blocks = story?.get("blocks");
  return blocks instanceof Y.Map ? blocks : undefined;
}

export function listOrderedStoryBlocks(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
): TextDocBlock[] {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  if (!blocksMap) return [];

  const result: TextDocBlock[] = [];
  blocksMap.forEach((rawBlock, blockId) => {
    if (!(rawBlock instanceof Y.Map)) return;
    const order = rawBlock.get("order");
    const kind = rawBlock.get("kind");
    if (typeof order !== "string") return;
    if (kind === "para") {
      const text = rawBlock.get("text");
      if (!(text instanceof Y.Text)) return;
      result.push({
        kind: "para",
        blockId,
        order,
        props: toPlainObject(rawBlock.get("props")) as
          TextDocParaProps | undefined,
        mark: toPlainObject(rawBlock.get("mark")) as
          TextDocCharProps | undefined,
        section: toPlainObject(rawBlock.get("section")) as
          TextDocSectionProps | undefined,
        text,
      });
    } else if (kind === "table") {
      result.push({
        kind: "table",
        blockId,
        order,
        props: toPlainObject(rawBlock.get("props")),
        controls: toPlainObject(rawBlock.get("controls")),
        map: rawBlock,
      });
    }
  });

  result.sort((a, b) =>
    compareOrderAndId(a.order, a.blockId, b.order, b.blockId),
  );
  return result;
}

export function getStoryBlock(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
): TextDocBlock | undefined {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const rawBlock = blocksMap?.get(blockId);
  if (!(rawBlock instanceof Y.Map)) return undefined;
  const order = rawBlock.get("order");
  const kind = rawBlock.get("kind");
  if (typeof order !== "string") return undefined;
  if (kind === "para") {
    const text = rawBlock.get("text");
    if (!(text instanceof Y.Text)) return undefined;
    return {
      kind: "para",
      blockId,
      order,
      props: toPlainObject(rawBlock.get("props")) as
        TextDocParaProps | undefined,
      mark: toPlainObject(rawBlock.get("mark")) as TextDocCharProps | undefined,
      section: toPlainObject(rawBlock.get("section")) as
        TextDocSectionProps | undefined,
      text,
    };
  }
  if (kind === "table") {
    return {
      kind: "table",
      blockId,
      order,
      props: toPlainObject(rawBlock.get("props")),
      controls: toPlainObject(rawBlock.get("controls")),
      map: rawBlock,
    };
  }
  return undefined;
}

export function getParagraphYText(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
): Y.Text | undefined {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const blockMap = blocksMap?.get(blockId);
  if (!(blockMap instanceof Y.Map)) return undefined;
  if (blockMap.get("kind") !== "para") return undefined;
  const text = blockMap.get("text");
  return text instanceof Y.Text ? text : undefined;
}

export function getParagraphDelta(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
): TextDocTextDeltaOp[] {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return [];
  return ytext.toDelta() as TextDocTextDeltaOp[];
}

function getInlineObjectStringField(
  objMap: Y.Map<unknown> | Record<string, unknown>,
  field: string,
): string {
  const val = readMapField(objMap, field);
  return typeof val === "string" ? val : "";
}

export function extractParagraphText(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  mode: "plain" | "final" = "plain",
): string {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return "";
  const objects = getTextDocObjects(ydoc);
  let out = "";
  for (const op of ytext.toDelta() as TextDocTextDeltaOp[]) {
    if (
      mode === "final" &&
      op.attributes &&
      op.attributes.del !== undefined &&
      op.attributes.del !== null
    ) {
      continue;
    }
    if (typeof op.insert === "string") {
      out += op.insert;
    } else if (op.insert && typeof op.insert === "object") {
      if ("objId" in op.insert && typeof op.insert.objId === "string") {
        const rawObj = objects?.get(op.insert.objId);
        if (
          rawObj instanceof Y.Map ||
          (typeof rawObj === "object" && rawObj !== null)
        ) {
          const objType = getInlineObjectStringField(
            rawObj as Y.Map<unknown> | Record<string, unknown>,
            "type",
          );
          if (objType === "field") {
            out += getInlineObjectStringField(
              rawObj as Y.Map<unknown> | Record<string, unknown>,
              "result",
            );
          } else if (objType === "equation") {
            out += getInlineObjectStringField(
              rawObj as Y.Map<unknown> | Record<string, unknown>,
              "linear",
            );
          } else if (objType === "ruby") {
            out += getInlineObjectStringField(
              rawObj as Y.Map<unknown> | Record<string, unknown>,
              "base",
            );
          } else if (objType === "positionalTab") {
            out += "\t";
          } else if (objType === "opaque") {
            out += getInlineObjectStringField(
              rawObj as Y.Map<unknown> | Record<string, unknown>,
              "text",
            );
          }
        }
      } else if ("kind" in op.insert && op.insert.kind === "break") {
        out += "\n";
      }
    }
  }
  return out;
}

export function extractTableText(
  ydoc: Y.Doc,
  tableMap: Y.Map<unknown>,
  mode: "plain" | "final" = "plain",
  depth = 0,
): string {
  if (depth > TEXT_DOC_MAX_TABLE_DEPTH) return "";
  const gridCols = tableMap.get("gridCols");
  const rows = tableMap.get("rows");
  const cells = tableMap.get("cells");
  if (
    !(gridCols instanceof Y.Map) ||
    !(rows instanceof Y.Map) ||
    !(cells instanceof Y.Map)
  ) {
    return "";
  }

  const colOrders = new Map<string, [string, string]>();
  gridCols.forEach((rawCol, colId) => {
    const colObj = rawCol as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const ord = readMapField(colObj, "order");
    colOrders.set(colId, [typeof ord === "string" ? ord : "", colId]);
  });

  const orderedRows: Array<{ order: string; rowId: string; deleted: boolean }> =
    [];
  rows.forEach((rawRow, rowId) => {
    const rowObj = rawRow as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const ord = readMapField(rowObj, "order");
    const props = readMapField(rowObj, "props");
    const deleted =
      props instanceof Y.Map
        ? props.get("del") !== undefined
        : typeof props === "object" && props !== null && "del" in props;
    orderedRows.push({
      order: typeof ord === "string" ? ord : "",
      rowId,
      deleted,
    });
  });
  orderedRows.sort((a, b) =>
    compareOrderAndId(a.order, a.rowId, b.order, b.rowId),
  );

  const rowCells = new Map<
    string,
    Array<{ colOrder: [string, string]; storyId: string }>
  >();
  cells.forEach((rawCell) => {
    const cellObj = rawCell as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const rowId = readMapField(cellObj, "rowId");
    const startColId = readMapField(cellObj, "startColId");
    const storyId = readMapField(cellObj, "storyId");
    if (
      typeof rowId === "string" &&
      typeof startColId === "string" &&
      typeof storyId === "string"
    ) {
      const colOrder = colOrders.get(startColId) ?? ["", startColId];
      const list = rowCells.get(rowId) ?? [];
      list.push({ colOrder, storyId });
      rowCells.set(rowId, list);
    }
  });

  const rowTexts: string[] = [];
  for (const row of orderedRows) {
    if (mode === "final" && row.deleted) continue;
    const cellsInRow = rowCells.get(row.rowId);
    if (!cellsInRow) continue;
    cellsInRow.sort((a, b) =>
      compareOrderAndId(
        a.colOrder[0],
        a.colOrder[1],
        b.colOrder[0],
        b.colOrder[1],
      ),
    );
    const cellTexts = cellsInRow.map((entry) =>
      extractStoryText(ydoc, entry.storyId, mode, depth + 1),
    );
    rowTexts.push(cellTexts.join("\t"));
  }
  return rowTexts.join("\n");
}

export function extractStoryText(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
  mode: "plain" | "final" = "plain",
  depth = 0,
): string {
  const blocks = listOrderedStoryBlocks(ydoc, storyId);
  const lines: string[] = [];
  for (const block of blocks) {
    const text =
      block.kind === "para"
        ? extractParagraphText(ydoc, storyId, block.blockId, mode)
        : extractTableText(ydoc, block.map, mode, depth);
    if (text.length > 0) {
      lines.push(text);
    }
  }
  return lines.join("\n");
}

/** Collect all inline object IDs referenced by any paragraph across all stories. */
export function collectReferencedObjectIds(ydoc: Y.Doc): Set<string> {
  const referenced = new Set<string>();
  const stories = getTextDocStories(ydoc);
  if (!stories) return referenced;

  stories.forEach((rawStory) => {
    if (!(rawStory instanceof Y.Map)) return;
    const blocks = rawStory.get("blocks");
    if (!(blocks instanceof Y.Map)) return;
    blocks.forEach((rawBlock) => {
      if (!(rawBlock instanceof Y.Map)) return;
      if (rawBlock.get("kind") !== "para") return;
      const ytext = rawBlock.get("text");
      if (!(ytext instanceof Y.Text)) return;
      for (const op of ytext.toDelta() as TextDocTextDeltaOp[]) {
        if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          referenced.add(op.insert.objId);
        }
      }
    });
  });

  return referenced;
}

function pruneUnreferencedObjects(
  ydoc: Y.Doc,
  candidateIds: readonly string[],
): void {
  if (candidateIds.length === 0) return;
  const objects = getTextDocObjects(ydoc);
  if (!objects) return;
  const stillReferenced = collectReferencedObjectIds(ydoc);
  for (const objId of candidateIds) {
    if (!stillReferenced.has(objId)) {
      objects.delete(objId);
    }
  }
}

export interface InsertParagraphOptions {
  readonly blockId?: string;
  readonly afterBlockId?: string;
  readonly beforeBlockId?: string;
  readonly text?: string;
  readonly props?: TextDocParaProps;
  readonly mark?: TextDocCharProps;
  readonly section?: TextDocSectionProps;
  readonly origin?: unknown;
}

export interface InsertParagraphResult {
  readonly blockId: string;
  readonly order: string;
}

export function insertParagraph(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
  options: InsertParagraphOptions = {},
): InsertParagraphResult {
  ensureTextDocRoot(ydoc, options.origin);
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  if (!blocksMap) {
    throw new Error(`Missing TextDoc story: ${storyId}`);
  }

  const ordered = listOrderedStoryBlocks(ydoc, storyId);
  let lower: string | null = null;
  let upper: string | null = null;

  if (options.afterBlockId) {
    const idx = ordered.findIndex((b) => b.blockId === options.afterBlockId);
    if (idx === -1) {
      throw new Error(`Unknown afterBlockId: ${options.afterBlockId}`);
    }
    lower = ordered[idx].order;
    upper = idx + 1 < ordered.length ? ordered[idx + 1].order : null;
  } else if (options.beforeBlockId) {
    const idx = ordered.findIndex((b) => b.blockId === options.beforeBlockId);
    if (idx === -1) {
      throw new Error(`Unknown beforeBlockId: ${options.beforeBlockId}`);
    }
    lower = idx > 0 ? ordered[idx - 1].order : null;
    upper = ordered[idx].order;
  } else {
    lower = ordered.length > 0 ? ordered[ordered.length - 1].order : null;
  }

  const blockId = options.blockId ?? createTextDocId();
  const order = generateWordOrderKeyBetween(lower, upper);

  ydoc.transact(() => {
    const blockMap = new Y.Map<unknown>();
    blockMap.set("order", order);
    blockMap.set("kind", "para");
    if (options.props && Object.keys(options.props).length > 0) {
      blockMap.set("props", structuredClone(options.props));
    }
    if (options.mark && Object.keys(options.mark).length > 0) {
      blockMap.set("mark", structuredClone(options.mark));
    }
    if (options.section && Object.keys(options.section).length > 0) {
      blockMap.set("section", structuredClone(options.section));
    }
    const ytext = new Y.Text();
    if (options.text) {
      const clean = options.text.replaceAll("\uFFFC", "");
      if (clean) {
        ytext.insert(
          0,
          clean,
          options.mark && Object.keys(options.mark).length > 0
            ? (structuredClone(options.mark) as Record<string, unknown>)
            : undefined,
        );
      }
    }
    blockMap.set("text", ytext);
    blocksMap.set(blockId, blockMap);
  }, options.origin);

  return { blockId, order };
}

export interface SplitParagraphOptions {
  readonly rightBlockId?: string;
  /**
   * Optional OOXML following-paragraph style ID (`style.next`, e.g. `"Normal"`
   * when pressing Enter at the end of a `Heading 1` or `Title` paragraph).
   * Applied only when splitting at the end of the paragraph (empty right half).
   */
  readonly nextStyleId?: string;
  readonly origin?: unknown;
}

export interface SplitParagraphResult {
  readonly leftBlockId: string;
  readonly rightBlockId: string;
  readonly rightOrder: string;
}

/**
 * Split a paragraph at `utf16Offset`, preserving formatting runs, atomic inline
 * embeds, and moving any trailing `section` property onto the right paragraph.
 */
export function splitParagraph(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  options: SplitParagraphOptions = {},
): SplitParagraphResult {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const rawLeft = blocksMap?.get(blockId);
  if (!(rawLeft instanceof Y.Map) || rawLeft.get("kind") !== "para") {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }
  const leftText = rawLeft.get("text");
  if (!(leftText instanceof Y.Text)) {
    throw new Error(`Paragraph missing Y.Text: ${storyId}/${blockId}`);
  }

  const ordered = listOrderedStoryBlocks(ydoc, storyId);
  const idx = ordered.findIndex((b) => b.blockId === blockId);
  if (idx === -1) {
    throw new Error(`Paragraph not indexed: ${storyId}/${blockId}`);
  }
  const lowerOrder = ordered[idx].order;
  const upperOrder = idx + 1 < ordered.length ? ordered[idx + 1].order : null;
  const rightOrder = generateWordOrderKeyBetween(lowerOrder, upperOrder);
  const rightBlockId = options.rightBlockId ?? createTextDocId();

  ydoc.transact(() => {
    const splitAt = clampUtf16Offset(leftText, utf16Offset);
    const totalLen = leftText.length;
    const deltas = leftText.toDelta() as TextDocTextDeltaOp[];

    const rightDeltas: Array<{
      insert: string | TextDocTextEmbed;
      attributes?: Record<string, unknown>;
    }> = [];

    let cursor = 0;
    for (const op of deltas) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const opEnd = cursor + len;
      if (opEnd <= splitAt) {
        cursor = opEnd;
        continue;
      }
      if (cursor >= splitAt) {
        rightDeltas.push({
          insert:
            typeof op.insert === "string"
              ? op.insert
              : (structuredClone(op.insert) as TextDocTextEmbed),
          ...(op.attributes
            ? {
                attributes: structuredClone(op.attributes) as Record<
                  string,
                  unknown
                >,
              }
            : {}),
        });
      } else if (typeof op.insert === "string") {
        const suffix = op.insert.slice(splitAt - cursor);
        if (suffix.length > 0) {
          rightDeltas.push({
            insert: suffix,
            ...(op.attributes
              ? {
                  attributes: structuredClone(op.attributes) as Record<
                    string,
                    unknown
                  >,
                }
              : {}),
          });
        }
      }
      cursor = opEnd;
    }

    if (totalLen > splitAt) {
      leftText.delete(splitAt, totalLen - splitAt);
    }

    const rightBlock = new Y.Map<unknown>();
    rightBlock.set("order", rightOrder);
    rightBlock.set("kind", "para");

    const leftProps = toPlainObject(rawLeft.get("props"));
    const applyNextStyle = Boolean(
      options.nextStyleId && rightDeltas.length === 0,
    );
    if (applyNextStyle) {
      // Start a clean following paragraph under `nextStyleId`, preserving only
      // directional writing traits (`bidi`, `textDirection`) and avoiding
      // leakage of heading direct overrides (`pageBreakBefore`, borders,
      // shading, alignment, or `fmtChange`/`numChange` revision metadata).
      const nextProps: Record<string, unknown> = {
        style: options.nextStyleId,
      };
      if (leftProps && typeof leftProps.bidi === "boolean") {
        nextProps.bidi = leftProps.bidi;
      }
      if (leftProps && typeof leftProps.textDirection === "string") {
        nextProps.textDirection = leftProps.textDirection;
      }
      rightBlock.set("props", nextProps);
    } else if (leftProps && Object.keys(leftProps).length > 0) {
      rightBlock.set("props", leftProps);
    }
    const leftMark = toPlainObject(rawLeft.get("mark"));
    if (leftMark && Object.keys(leftMark).length > 0) {
      if (applyNextStyle) {
        const preservedMark: Record<string, unknown> = {};
        if (typeof leftMark.del === "string") preservedMark.del = leftMark.del;
        if (typeof leftMark.ins === "string") preservedMark.ins = leftMark.ins;
        if (Object.keys(preservedMark).length > 0) {
          rightBlock.set("mark", preservedMark);
        }
      } else {
        rightBlock.set("mark", leftMark);
      }
    }
    const leftSection = toPlainObject(rawLeft.get("section"));
    if (leftSection && Object.keys(leftSection).length > 0) {
      rightBlock.set("section", leftSection);
      rawLeft.delete("section");
    }

    const rightText = new Y.Text();
    if (rightDeltas.length > 0) {
      rightText.applyDelta(rightDeltas);
    }
    rightBlock.set("text", rightText);
    blocksMap!.set(rightBlockId, rightBlock);
  }, options.origin);

  return {
    leftBlockId: blockId,
    rightBlockId,
    rightOrder,
  };
}

export interface MergeParagraphResult {
  readonly mergedBlockId: string;
  readonly removedBlockId: string;
  readonly joinOffset: number;
}

/**
 * Merge a paragraph with its immediately following sibling paragraph in the same
 * story, preserving formatting runs, atomic embeds, and any trailing `section`.
 */
export function mergeParagraphWithNext(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  origin?: unknown,
): MergeParagraphResult | null {
  const ordered = listOrderedStoryBlocks(ydoc, storyId);
  const idx = ordered.findIndex((b) => b.blockId === blockId);
  if (idx === -1 || idx + 1 >= ordered.length) return null;

  const target = ordered[idx];
  const next = ordered[idx + 1];
  if (target.kind !== "para" || next.kind !== "para") return null;

  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const rawTarget = blocksMap?.get(target.blockId);
  const rawNext = blocksMap?.get(next.blockId);
  if (!(rawTarget instanceof Y.Map) || !(rawNext instanceof Y.Map)) return null;

  let joinOffset = 0;
  ydoc.transact(() => {
    joinOffset = target.text.length;
    const nextDeltas = next.text.toDelta() as TextDocTextDeltaOp[];
    if (nextDeltas.length > 0) {
      const ops: Array<Record<string, unknown>> = [];
      if (joinOffset > 0) {
        ops.push({ retain: joinOffset });
      }
      for (const op of nextDeltas) {
        ops.push({
          insert:
            typeof op.insert === "string"
              ? op.insert
              : structuredClone(op.insert),
          ...(op.attributes
            ? { attributes: structuredClone(op.attributes) }
            : {}),
        });
      }
      target.text.applyDelta(ops);
    }

    const nextSection = toPlainObject(rawNext.get("section"));
    if (nextSection) {
      rawTarget.set("section", nextSection);
    }

    blocksMap!.delete(next.blockId);
  }, origin);

  return {
    mergedBlockId: target.blockId,
    removedBlockId: next.blockId,
    joinOffset,
  };
}

function collectTableCellSubtree(
  ydoc: Y.Doc,
  tableMap: Y.Map<unknown>,
  outCellStoryIds: Set<string>,
  outObjectIds: string[],
  depth = 0,
): void {
  if (depth > TEXT_DOC_MAX_TABLE_DEPTH) return;
  const cellsMap = tableMap.get("cells");
  if (!(cellsMap instanceof Y.Map)) return;
  const stories = getTextDocStories(ydoc);
  cellsMap.forEach((rawCell) => {
    const cellStoryId = readMapField(
      rawCell as Y.Map<unknown> | Record<string, unknown> | undefined,
      "storyId",
    );
    if (
      typeof cellStoryId !== "string" ||
      !cellStoryId.startsWith(CELL_STORY_PREFIX) ||
      outCellStoryIds.has(cellStoryId)
    ) {
      return;
    }
    outCellStoryIds.add(cellStoryId);
    const rawStory = stories?.get(cellStoryId);
    if (!(rawStory instanceof Y.Map)) return;
    const cellBlocks = rawStory.get("blocks");
    if (!(cellBlocks instanceof Y.Map)) return;
    cellBlocks.forEach((rawChildBlock) => {
      if (!(rawChildBlock instanceof Y.Map)) return;
      const kind = rawChildBlock.get("kind");
      if (kind === "para") {
        const ytext = rawChildBlock.get("text");
        if (ytext instanceof Y.Text) {
          for (const op of ytext.toDelta() as TextDocTextDeltaOp[]) {
            if (
              op.insert &&
              typeof op.insert === "object" &&
              "objId" in op.insert &&
              typeof op.insert.objId === "string"
            ) {
              outObjectIds.push(op.insert.objId);
            }
          }
        }
      } else if (kind === "table") {
        collectTableCellSubtree(
          ydoc,
          rawChildBlock,
          outCellStoryIds,
          outObjectIds,
          depth + 1,
        );
      }
    });
  });
}

function collectReachableCellStories(stories: Y.Map<unknown>): Set<string> {
  const reachable = new Set<string>();
  const scanTable = (tableMap: Y.Map<unknown>, depth: number): void => {
    if (depth > TEXT_DOC_MAX_TABLE_DEPTH) return;
    const cellsMap = tableMap.get("cells");
    if (!(cellsMap instanceof Y.Map)) return;
    cellsMap.forEach((rawCell) => {
      const sid = readMapField(
        rawCell as Y.Map<unknown> | Record<string, unknown> | undefined,
        "storyId",
      );
      if (
        typeof sid === "string" &&
        sid.startsWith(CELL_STORY_PREFIX) &&
        !reachable.has(sid)
      ) {
        reachable.add(sid);
        const rawStory = stories.get(sid);
        const blocks =
          rawStory instanceof Y.Map ? rawStory.get("blocks") : null;
        if (blocks instanceof Y.Map) {
          blocks.forEach((blk) => {
            if (blk instanceof Y.Map && blk.get("kind") === "table") {
              scanTable(blk, depth + 1);
            }
          });
        }
      }
    });
  };
  stories.forEach((rawStory, sid) => {
    if (sid.startsWith(CELL_STORY_PREFIX) || !(rawStory instanceof Y.Map)) {
      return;
    }
    const blocks = rawStory.get("blocks");
    if (!(blocks instanceof Y.Map)) return;
    blocks.forEach((blk) => {
      if (blk instanceof Y.Map && blk.get("kind") === "table") {
        scanTable(blk, 0);
      }
    });
  });
  return reachable;
}

export function deleteStoryBlock(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  origin?: unknown,
): boolean {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const rawBlock = blocksMap?.get(blockId);
  if (!(rawBlock instanceof Y.Map)) return false;

  ydoc.transact(() => {
    const candidateObjects: string[] = [];
    const candidateCellStories = new Set<string>();
    const kind = rawBlock.get("kind");
    if (kind === "para") {
      const ytext = rawBlock.get("text");
      if (ytext instanceof Y.Text) {
        for (const op of ytext.toDelta() as TextDocTextDeltaOp[]) {
          if (
            op.insert &&
            typeof op.insert === "object" &&
            "objId" in op.insert &&
            typeof op.insert.objId === "string"
          ) {
            candidateObjects.push(op.insert.objId);
          }
        }
      }
    } else if (kind === "table") {
      collectTableCellSubtree(
        ydoc,
        rawBlock,
        candidateCellStories,
        candidateObjects,
      );
    }
    blocksMap!.delete(blockId);
    if (candidateCellStories.size > 0) {
      const stories = getTextDocStories(ydoc);
      if (stories) {
        const stillReachable = collectReachableCellStories(stories);
        for (const cellStoryId of candidateCellStories) {
          if (!stillReachable.has(cellStoryId)) {
            stories.delete(cellStoryId);
          }
        }
      }
    }
    pruneUnreferencedObjects(ydoc, candidateObjects);
  }, origin);

  return true;
}

export function insertTextInParagraph(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  text: string,
  attrs?: TextDocCharProps,
  origin?: unknown,
): number {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }
  const clean = text.replaceAll("\uFFFC", "");
  if (!clean) return clampUtf16Offset(ytext, utf16Offset);

  let insertedAt = 0;
  ydoc.transact(() => {
    insertedAt = clampUtf16Offset(ytext, utf16Offset);
    ytext.insert(
      insertedAt,
      clean,
      attrs && Object.keys(attrs).length > 0
        ? (structuredClone(attrs) as Record<string, unknown>)
        : undefined,
    );
  }, origin);
  return insertedAt + clean.length;
}

/**
 * Compute the UTF-16 range `[start, end)` deleting `length` code units while
 * avoiding splitting surrogate pairs or partial atomic embeds.
 */
export function deleteRangeInParagraph(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  length: number,
  origin?: unknown,
): void {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext || length <= 0) return;

  ydoc.transact(() => {
    const start = clampUtf16Offset(ytext, utf16Offset);
    const end = clampUtf16Offset(ytext, start + length);
    const actualLength = end - start;
    if (actualLength <= 0) return;

    const removedObjIds: string[] = [];
    let cursor = 0;
    for (const op of ytext.toDelta() as TextDocTextDeltaOp[]) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const opEnd = cursor + len;
      if (
        opEnd > start &&
        cursor < end &&
        typeof op.insert === "object" &&
        op.insert !== null &&
        "objId" in op.insert &&
        typeof op.insert.objId === "string"
      ) {
        removedObjIds.push(op.insert.objId);
      }
      cursor = opEnd;
    }

    ytext.delete(start, actualLength);
    pruneUnreferencedObjects(ydoc, removedObjIds);
  }, origin);
}

export function formatParagraphRange(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  length: number,
  attrs: Record<string, unknown>,
  origin?: unknown,
): void {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext || length <= 0) return;

  ydoc.transact(() => {
    const start = clampUtf16Offset(ytext, utf16Offset);
    const end = clampUtf16Offset(ytext, start + length);
    if (end > start) {
      ytext.format(start, end - start, structuredClone(attrs));
    }
  }, origin);
}

export const CLEARABLE_CHAR_PROP_KEYS = [
  "style",
  "font",
  "fontAsciiTheme",
  "fontHansiTheme",
  "size",
  "bold",
  "italic",
  "underline",
  "underlineColor",
  "strike",
  "doubleStrike",
  "color",
  "highlight",
  "shading",
  "border",
  "vertAlign",
  "caps",
  "smallCaps",
  "hidden",
  "webHidden",
  "snapToGrid",
  "spacing",
  "scale",
  "position",
  "kern",
  "outline",
  "shadow",
  "emboss",
  "engrave",
  "lang",
  "noProof",
  "rtl",
  "cs",
  "fontCs",
  "fontEa",
  "fontEaTheme",
  "fontCsTheme",
  "sizeCs",
  "boldCs",
  "italicCs",
  "langBidi",
  "langEa",
  "eastAsianLayout",
  "ligatures",
  "textEffects",
  "emphasis",
] as const;

/**
 * Clear direct character formatting while preserving semantic links, revision
 * marks (`ins`, `del`, `fmtChange`), and symbol-font identity (`symFont`).
 */
export function clearParagraphRangeFormatting(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  length: number,
  origin?: unknown,
): void {
  const clearPatch: Record<string, null> = {};
  for (const key of CLEARABLE_CHAR_PROP_KEYS) {
    clearPatch[key] = null;
  }
  formatParagraphRange(
    ydoc,
    storyId,
    blockId,
    utf16Offset,
    length,
    clearPatch,
    origin,
  );
}

export function setParagraphProps(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  patch: Partial<Record<keyof TextDocParaProps, unknown>>,
  origin?: unknown,
): void {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const blockMap = blocksMap?.get(blockId);
  if (!(blockMap instanceof Y.Map) || blockMap.get("kind") !== "para") {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  ydoc.transact(() => {
    const current = toPlainObject(blockMap.get("props")) ?? {};
    for (const [key, val] of Object.entries(patch)) {
      if (val === undefined || val === null) {
        delete current[key];
      } else {
        current[key] = structuredClone(val);
      }
    }
    if (Object.keys(current).length === 0) {
      blockMap.delete("props");
    } else {
      blockMap.set("props", current);
    }
  }, origin);
}

export function setParagraphMark(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  patch: Partial<Record<keyof TextDocCharProps, unknown>>,
  origin?: unknown,
): void {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const blockMap = blocksMap?.get(blockId);
  if (!(blockMap instanceof Y.Map) || blockMap.get("kind") !== "para") {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  ydoc.transact(() => {
    const current = toPlainObject(blockMap.get("mark")) ?? {};
    for (const [key, val] of Object.entries(patch)) {
      if (val === undefined || val === null) {
        delete current[key];
      } else {
        current[key] = structuredClone(val);
      }
    }
    if (Object.keys(current).length === 0) {
      blockMap.delete("mark");
    } else {
      blockMap.set("mark", current);
    }
  }, origin);
}

function readNumberingData(meta: Y.Map<unknown>): TextDocNumberingData {
  const raw = toPlainObject(meta.get("numbering"));
  const abstracts = Array.isArray(raw?.abstracts)
    ? (structuredClone(raw.abstracts) as TextDocAbstractNum[])
    : [];
  const nums = Array.isArray(raw?.nums)
    ? (structuredClone(raw.nums) as TextDocNumInstance[])
    : [];
  return { abstracts, nums };
}

function isNumberingDataInput(
  source: Y.Doc | TextDocNumberingData,
): source is TextDocNumberingData {
  return (
    typeof source === "object" &&
    source !== null &&
    Array.isArray((source as TextDocNumberingData).abstracts) &&
    Array.isArray((source as TextDocNumberingData).nums)
  );
}

/**
 * Lightweight read-only snapshot of `meta.numbering` without deep cloning,
 * suitable for memoized editor rendering and ruler computation.
 */
export function readWordNumberingData(ydoc: Y.Doc): TextDocNumberingData {
  const meta = getTextDocMeta(ydoc);
  const raw = meta ? toPlainObject(meta.get("numbering")) : undefined;
  return {
    abstracts: Array.isArray(raw?.abstracts)
      ? (raw.abstracts as TextDocAbstractNum[])
      : [],
    nums: Array.isArray(raw?.nums) ? (raw.nums as TextDocNumInstance[]) : [],
  };
}

/**
 * Resolve the OOXML numbering level definition (`num.levelOverrides` or
 * `abstract.levels[level]`) for a `(numId, level)` reference.
 */
export function getWordNumberingLevel(
  source: Y.Doc | TextDocNumberingData,
  numId: number,
  level: number,
): TextDocNumberingLevel | undefined {
  const numbering = isNumberingDataInput(source)
    ? source
    : readWordNumberingData(source);
  const clamped = Number.isFinite(level)
    ? Math.max(0, Math.min(8, Math.floor(level)))
    : 0;
  const numEntry = numbering.nums.find((entry) => Number(entry.id) === numId);
  if (Array.isArray(numEntry?.levelOverrides)) {
    for (const entry of numEntry.levelOverrides) {
      if (
        Array.isArray(entry) &&
        Number(entry[0]) === clamped &&
        entry[1] &&
        typeof entry[1] === "object"
      ) {
        return entry[1] as TextDocNumberingLevel;
      }
    }
  }
  const abstractId = numEntry ? Number(numEntry.abstractId) : numId;
  const abstractEntry = numbering.abstracts.find(
    (entry) => Number(entry.id) === abstractId,
  );
  const levels = Array.isArray(abstractEntry?.levels)
    ? abstractEntry.levels
    : [];
  return levels[clamped] ?? levels[0];
}

function createDefaultListLevels(
  kind: "bullet" | "decimal",
): TextDocNumberingLevel[] {
  const levels: TextDocNumberingLevel[] = [];
  for (let lvl = 0; lvl < 9; lvl++) {
    const indent = 36 * (lvl + 1);
    levels.push({
      start: 1,
      format: kind === "bullet" ? "bullet" : "decimal",
      text:
        kind === "bullet"
          ? lvl % 2 === 0
            ? "\u2022"
            : "\u25E6"
          : `%${lvl + 1}.`,
      align: "left",
      indent,
      hanging: 18,
      suffix: "tab",
      chr: {},
      restart: true,
      legal: false,
      style: null,
    });
  }
  return levels;
}

/**
 * Resolve or lazily create a `meta.numbering` num ID for `"bullet"` or
 * `"decimal"` list formatting inside a Yjs transaction.
 */
export function ensureListNumIdForKind(
  ydoc: Y.Doc,
  listKind: "bullet" | "decimal",
  origin?: unknown,
): number | undefined {
  ensureTextDocRoot(ydoc, origin);
  const meta = getTextDocMeta(ydoc);
  if (!meta) return undefined;

  let targetNumId: number | undefined;
  ydoc.transact(() => {
    const numbering = readNumberingData(meta);
    for (const num of numbering.nums) {
      const abs = numbering.abstracts.find((a) => a.id === num.abstractId);
      const fmt = abs?.levels?.[0]?.format;
      if (
        (listKind === "bullet" && fmt === "bullet") ||
        (listKind === "decimal" && fmt === "decimal")
      ) {
        targetNumId = num.id;
        return;
      }
    }

    const nextAbsId =
      numbering.abstracts.reduce((max, a) => Math.max(max, a.id), 0) + 1;
    const nextNumId =
      numbering.nums.reduce((max, n) => Math.max(max, n.id), 0) + 1;
    numbering.abstracts.push({
      id: nextAbsId,
      name: listKind === "bullet" ? "BulletList" : "NumberedList",
      levels: createDefaultListLevels(listKind),
      multiLevelType: "hybridMultilevel",
    });
    numbering.nums.push({
      id: nextNumId,
      abstractId: nextAbsId,
      startOverrides: [],
      levelOverrides: [],
    });
    meta.set("numbering", numbering);
    targetNumId = nextNumId;
  }, origin);

  return targetNumId;
}

export function toggleParagraphList(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  listKind: "bullet" | "decimal" | "none",
  level = 0,
  origin?: unknown,
): void {
  ensureTextDocRoot(ydoc, origin);
  const meta = getTextDocMeta(ydoc);
  if (!meta) return;

  const clampedLevel = Math.max(0, Math.min(8, Math.floor(level)));
  ydoc.transact(() => {
    if (listKind === "none") {
      setParagraphProps(ydoc, storyId, blockId, { numbering: null }, origin);
      return;
    }

    const targetNumId = ensureListNumIdForKind(ydoc, listKind, origin);
    if (targetNumId === undefined) return;

    setParagraphProps(
      ydoc,
      storyId,
      blockId,
      { numbering: { num: targetNumId, level: clampedLevel } },
      origin,
    );
  }, origin);
}

export interface InsertInlineObjectOptions {
  readonly objId?: string;
  readonly attrs?: TextDocCharProps;
  readonly origin?: unknown;
}

/**
 * Insert an inline object into `objects[objId]` and embed `{ objId }` atomically
 * inside `para.text` at `utf16Offset`.
 */
export function insertInlineObjectInParagraph(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  objectPayload: TextDocInlineObject,
  options: InsertInlineObjectOptions = {},
): string {
  ensureTextDocRoot(ydoc, options.origin);
  const objects = getTextDocObjects(ydoc);
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!objects || !ytext) {
    throw new Error(`Cannot insert inline object in ${storyId}/${blockId}`);
  }

  const objId = options.objId ?? createTextDocId();
  ydoc.transact(() => {
    const objMap = new Y.Map<unknown>();
    for (const [key, val] of Object.entries(objectPayload)) {
      if (val !== undefined && val !== null) {
        objMap.set(key, structuredClone(val));
      }
    }
    objects.set(objId, objMap);

    const pos = clampUtf16Offset(ytext, utf16Offset);
    ytext.insertEmbed(
      pos,
      { objId },
      options.attrs && Object.keys(options.attrs).length > 0
        ? (structuredClone(options.attrs) as Record<string, unknown>)
        : undefined,
    );
  }, options.origin);

  return objId;
}

export function insertBreakInParagraph(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  breakType: "page" | "column",
  attrs?: TextDocCharProps,
  origin?: unknown,
): number {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }
  let pos = 0;
  ydoc.transact(() => {
    pos = clampUtf16Offset(ytext, utf16Offset);
    ytext.insertEmbed(
      pos,
      { kind: "break", breakType },
      attrs && Object.keys(attrs).length > 0
        ? (structuredClone(attrs) as Record<string, unknown>)
        : undefined,
    );
  }, origin);
  return pos + 1;
}

export function deleteInlineEmbedAtOffset(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  origin?: unknown,
): boolean {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return false;

  let removed = false;
  ydoc.transact(() => {
    let cursor = 0;
    for (const op of ytext.toDelta() as TextDocTextDeltaOp[]) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      if (
        cursor === utf16Offset &&
        typeof op.insert === "object" &&
        op.insert !== null
      ) {
        const objId =
          "objId" in op.insert && typeof op.insert.objId === "string"
            ? op.insert.objId
            : undefined;
        ytext.delete(cursor, 1);
        if (objId) {
          pruneUnreferencedObjects(ydoc, [objId]);
        }
        removed = true;
        break;
      }
      cursor += len;
    }
  }, origin);

  return removed;
}
