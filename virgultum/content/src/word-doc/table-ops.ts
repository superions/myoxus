// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import type { WordDocSession } from "./session";
import {
  BODY_STORY_ID,
  CELL_STORY_PREFIX,
  compareOrderAndId,
  createWordDocId,
  ensureWordDocRoot,
  generateWordOrderKeyBetween,
  getStoryBlocksMap,
  getWordDocStories,
  listOrderedStoryBlocks,
  readMapField,
  toPlainObject,
  WORD_DOC_MAX_TABLE_COLS,
  WORD_DOC_MAX_TABLE_DEPTH,
  WORD_DOC_MAX_TABLE_ROWS,
  type WordDocAlign,
  type WordDocPropChange,
  type WordDocVMerge,
} from "./story-ops";
import {
  trackedDeleteTableRow,
  trackedFormatCellProps,
  trackedFormatRowProps,
  trackedFormatTableProps,
} from "./track-changes";
import { WORD_DOC_LOCAL_ORIGIN } from "./undo";

export type WordDocTableTarget = Y.Doc | WordDocSession;

export type WordDocRgb = [number, number, number];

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
  style?: WordDocBorderStyle;
  width?: number;
  color?: WordDocRgb | null;
  space?: number;
}

export interface WordDocBorders {
  top?: WordDocBorder | null;
  left?: WordDocBorder | null;
  bottom?: WordDocBorder | null;
  right?: WordDocBorder | null;
  between?: WordDocBorder | null;
  inside_v?: WordDocBorder | null;
}

export interface WordDocBordersInput extends WordDocBorders {
  insideV?: WordDocBorder | null;
}

export type WordDocCellMargins = [number, number, number, number];
export type WordDocPartialCellMargins = [
  number | null,
  number | null,
  number | null,
  number | null,
];

export interface WordDocTableLook {
  headerRow?: boolean;
  totalRow?: boolean;
  bandedRows?: boolean;
  firstColumn?: boolean;
  lastColumn?: boolean;
  bandedColumns?: boolean;
}

export interface WordDocTableProps {
  style?: string | null;
  width?: number | null;
  widthPct?: number | null;
  align?: WordDocAlign | null;
  indent?: number | null;
  borders?: WordDocBorders | null;
  cellMargins?: WordDocCellMargins | null;
  fixed?: boolean;
  look?: WordDocTableLook;
  shading?: WordDocRgb | null;
  caption?: string | null;
  description?: string | null;
  float?: Record<string, unknown> | null;
  fmtChange?: WordDocPropChange<WordDocTableProps>;
  bidiVisual?: boolean;
  spaceBefore?: number | null;
  spaceAfter?: number | null;
  [key: string]: unknown;
}

export type WordDocRowHeightRule = "auto" | "atLeast" | "exact";

export interface WordDocRowProps {
  height?: number | null;
  heightRule?: WordDocRowHeightRule;
  header?: boolean;
  cantSplit?: boolean;
  exceptions?: WordDocTableProps | null;
  gridBefore?: number;
  wBefore?: number | null;
  gridAfter?: number;
  wAfter?: number | null;
  del?: string;
  fmtChange?: WordDocPropChange<WordDocRowProps>;
  [key: string]: unknown;
}

export interface WordDocRowPropsPatch extends Partial<WordDocRowProps> {
  tblHeader?: boolean;
}

export type WordDocCellVAlign = "top" | "center" | "bottom";
export type WordDocCellTextDirection = "horizontal" | "down" | "up";

export interface WordDocCellProps {
  width?: number | null;
  widthPct?: number | null;
  shading?: WordDocRgb | null;
  borders?: WordDocBorders | null;
  valign?: WordDocCellVAlign | null;
  margins?: WordDocCellMargins | null;
  partialMargins?: WordDocPartialCellMargins | null;
  textDirection?: WordDocCellTextDirection;
  textDirectionSet?: boolean;
  noWrap?: boolean;
  hideMark?: boolean;
  fmtChange?: WordDocPropChange<WordDocCellProps>;
  picture?: Record<string, unknown> | null;
  [key: string]: unknown;
}

export interface WordDocGridCol {
  readonly colId: string;
  readonly order: string;
  readonly width: number;
}

export interface WordDocTableRow {
  readonly rowId: string;
  readonly order: string;
  readonly props?: WordDocRowProps;
  readonly controls?: Record<string, unknown>;
}

export interface WordDocTableCell {
  readonly key: string;
  readonly rowId: string;
  readonly startColId: string;
  readonly endColId: string;
  readonly vmerge: WordDocVMerge;
  readonly storyId: string;
  readonly props?: WordDocCellProps;
  readonly controls?: Record<string, unknown>;
  readonly startColIndex: number;
  readonly endColIndex: number;
  readonly colSpan: number;
}

export interface WordDocTableSnapshot {
  readonly storyId: string;
  readonly blockId: string;
  readonly order: string;
  readonly props?: WordDocTableProps;
  readonly controls?: Record<string, unknown>;
  readonly gridCols: readonly WordDocGridCol[];
  readonly rows: readonly WordDocTableRow[];
  readonly cellsByKey: ReadonlyMap<string, WordDocTableCell>;
  readonly cellsByRow: ReadonlyMap<string, readonly WordDocTableCell[]>;
  readonly grid: readonly (readonly (WordDocTableCell | null)[])[];
}

export interface InsertTableOptions {
  readonly blockId?: string;
  readonly afterBlockId?: string;
  readonly beforeBlockId?: string;
  readonly rows?: number;
  readonly cols?: number;
  readonly width?: number;
  readonly colWidths?: readonly number[];
  readonly props?: WordDocTableProps;
  readonly defaultCellProps?: WordDocCellProps;
  readonly origin?: unknown;
}

export interface InsertTableResult {
  readonly blockId: string;
  readonly order: string;
  readonly colIds: readonly string[];
  readonly rowIds: readonly string[];
  readonly cellKeys: readonly string[];
  readonly cellStoryIds: readonly string[];
}

export interface InsertTableRowOptions {
  readonly rowId?: string;
  readonly atIndex?: number;
  readonly afterRowId?: string;
  readonly beforeRowId?: string;
  readonly likeRowId?: string;
  readonly props?: WordDocRowPropsPatch;
  readonly origin?: unknown;
}

export interface InsertTableRowResult {
  readonly rowId: string;
  readonly order: string;
  readonly cellKeys: readonly string[];
  readonly cellStoryIds: readonly string[];
}

export interface InsertTableColumnOptions {
  readonly colId?: string;
  readonly atIndex?: number;
  readonly afterColId?: string;
  readonly beforeColId?: string;
  readonly width?: number;
  readonly origin?: unknown;
}

export interface InsertTableColumnResult {
  readonly colId: string;
  readonly order: string;
  readonly width: number;
  readonly createdCellKeys: readonly string[];
}

export interface WordDocCellRange {
  readonly startRowId: string;
  readonly endRowId: string;
  readonly startColId: string;
  readonly endColId: string;
}

export interface MergeTableCellsResult {
  readonly anchorKey: string;
  readonly rowId: string;
  readonly startColId: string;
  readonly endColId: string;
  readonly vmerge: WordDocVMerge;
  readonly storyId: string;
  readonly removedCellKeys: readonly string[];
}

export interface SplitTableCellOptions {
  readonly cols?: number;
  readonly rows?: number;
  readonly origin?: unknown;
}

export interface SplitTableCellResult {
  readonly createdColIds: readonly string[];
  readonly createdRowIds: readonly string[];
  readonly cellKeys: readonly string[];
  readonly spans: readonly number[];
}

export interface ReconcileTableGridResult {
  readonly repaired: boolean;
}

const DEFAULT_TABLE_WIDTH = 468;
const DEFAULT_COL_WIDTH = 72;
const MIN_COL_WIDTH = 6;
const GRID_SPLIT_EPS = 0.01;

function isWordDocSession(
  target: WordDocTableTarget,
): target is WordDocSession {
  return (
    typeof target === "object" &&
    target !== null &&
    "ydoc" in target &&
    target.ydoc instanceof Y.Doc
  );
}

function resolveReadDoc(target: WordDocTableTarget): Y.Doc {
  return isWordDocSession(target) ? target.ydoc : target;
}

function resolveWriteContext(
  target: WordDocTableTarget,
  explicitOrigin?: unknown,
): { ydoc: Y.Doc; origin: unknown } {
  if (isWordDocSession(target)) {
    if (target.readonly) {
      throw new Error("WordDocSession is readonly");
    }
    return {
      ydoc: target.ydoc,
      origin:
        explicitOrigin !== undefined ? explicitOrigin : target.localOrigin,
    };
  }
  return {
    ydoc: target,
    origin:
      explicitOrigin !== undefined ? explicitOrigin : WORD_DOC_LOCAL_ORIGIN,
  };
}

/**
 * Canonical cell key matching `yjs_seed.rs` and `word_doc_guard.rs` (`"{rowId}:{startColId}"`).
 */
export function makeTableCellKey(rowId: string, startColId: string): string {
  return `${rowId}:${startColId}`;
}

function clampInt(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.max(min, Math.min(max, Math.floor(value)));
}

function sanitizeFinitePositive(value: unknown, fallback: number): number {
  if (typeof value === "number" && Number.isFinite(value) && value > 0) {
    return value;
  }
  return fallback;
}

function sanitizeRgb(value: unknown): WordDocRgb | undefined {
  if (!Array.isArray(value) || value.length !== 3) return undefined;
  const r = clampInt(Number(value[0]), 0, 255);
  const g = clampInt(Number(value[1]), 0, 255);
  const b = clampInt(Number(value[2]), 0, 255);
  return [r, g, b];
}

function sanitizeMargins(value: unknown): WordDocCellMargins | undefined {
  if (!Array.isArray(value) || value.length !== 4) return undefined;
  return [
    Math.max(0, Number.isFinite(Number(value[0])) ? Number(value[0]) : 0),
    Math.max(0, Number.isFinite(Number(value[1])) ? Number(value[1]) : 0),
    Math.max(0, Number.isFinite(Number(value[2])) ? Number(value[2]) : 0),
    Math.max(0, Number.isFinite(Number(value[3])) ? Number(value[3]) : 0),
  ];
}

function sanitizePartialMargins(
  value: unknown,
): WordDocPartialCellMargins | undefined {
  if (!Array.isArray(value) || value.length !== 4) return undefined;
  const out: [number | null, number | null, number | null, number | null] = [
    null,
    null,
    null,
    null,
  ];
  for (let i = 0; i < 4; i++) {
    const v = value[i];
    if (v === null || v === undefined) {
      out[i] = null;
    } else if (typeof v === "number" && Number.isFinite(v) && v >= 0) {
      out[i] = v;
    }
  }
  return out;
}

function sanitizeBorderEdge(value: unknown): WordDocBorder | null | undefined {
  if (value === null) return null;
  if (typeof value !== "object" || value === undefined) return undefined;
  const src = value as Record<string, unknown>;
  const out: WordDocBorder = {};
  if (typeof src.style === "string" && src.style.length > 0) {
    out.style = src.style as WordDocBorderStyle;
  }
  if (
    typeof src.width === "number" &&
    Number.isFinite(src.width) &&
    src.width >= 0
  ) {
    out.width = src.width;
  }
  if (src.color === null) {
    out.color = null;
  } else if (src.color !== undefined) {
    const rgb = sanitizeRgb(src.color);
    if (rgb) out.color = rgb;
  }
  if (
    typeof src.space === "number" &&
    Number.isFinite(src.space) &&
    src.space >= 0
  ) {
    out.space = src.space;
  }
  return out;
}

function normalizeBordersInput(
  borders: WordDocBordersInput | null | undefined,
): WordDocBorders | null | undefined {
  if (borders === null) return null;
  if (!borders || typeof borders !== "object") return undefined;
  const normalized: WordDocBorders = {};
  const keys: Array<keyof WordDocBorders> = [
    "top",
    "left",
    "bottom",
    "right",
    "between",
    "inside_v",
  ];
  for (const key of keys) {
    const raw =
      key === "inside_v"
        ? borders.inside_v !== undefined
          ? borders.inside_v
          : borders.insideV
        : borders[key];
    if (raw !== undefined) {
      const edge = sanitizeBorderEdge(raw);
      if (edge !== undefined) {
        normalized[key] = edge;
      }
    }
  }
  return normalized;
}

function normalizeTablePropsPatch(
  patch: Partial<WordDocTableProps> | Record<string, unknown>,
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, val] of Object.entries(patch)) {
    if (key === "borders") {
      out.borders = normalizeBordersInput(
        val as WordDocBordersInput | null | undefined,
      );
    } else if (key === "shading") {
      out.shading = val === null ? null : (sanitizeRgb(val) ?? val);
    } else if (key === "cellMargins") {
      out.cellMargins = val === null ? null : (sanitizeMargins(val) ?? val);
    } else {
      out[key] = val;
    }
  }
  return out;
}

function normalizeRowPropsPatch(
  patch: WordDocRowPropsPatch,
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, val] of Object.entries(patch)) {
    if (key === "tblHeader") {
      out.header = val;
      continue;
    }
    if (key === "gridBefore") {
      out.gridBefore =
        val === null || val === undefined
          ? null
          : clampInt(Number(val), 0, WORD_DOC_MAX_TABLE_COLS);
      continue;
    }
    if (key === "gridAfter") {
      out.gridAfter =
        val === null || val === undefined
          ? null
          : clampInt(Number(val), 0, WORD_DOC_MAX_TABLE_COLS);
      continue;
    }
    if (key === "exceptions") {
      out.exceptions =
        val && typeof val === "object"
          ? normalizeTablePropsPatch(val as WordDocTableProps)
          : val;
      continue;
    }
    out[key] = val;
  }
  return out;
}

function normalizeCellPropsPatch(
  patch: Partial<WordDocCellProps> | Record<string, unknown>,
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, val] of Object.entries(patch)) {
    if (key === "span" || key === "vmerge") {
      continue;
    }
    if (key === "borders") {
      out.borders = normalizeBordersInput(
        val as WordDocBordersInput | null | undefined,
      );
    } else if (key === "shading") {
      out.shading = val === null ? null : (sanitizeRgb(val) ?? val);
    } else if (key === "margins") {
      out.margins = val === null ? null : (sanitizeMargins(val) ?? val);
    } else if (key === "partialMargins") {
      out.partialMargins =
        val === null ? null : (sanitizePartialMargins(val) ?? val);
    } else {
      out[key] = val;
    }
  }
  return out;
}

function applyObjectPatch(
  current: Record<string, unknown> | undefined,
  patch: Record<string, unknown>,
): Record<string, unknown> | undefined {
  const next: Record<string, unknown> = current ? { ...current } : {};
  for (const [key, val] of Object.entries(patch)) {
    if (val === undefined || val === null) {
      delete next[key];
    } else {
      next[key] = structuredClone(val);
    }
  }
  return Object.keys(next).length === 0 ? undefined : next;
}

function deterministicUuidFromSeed(seed: string): string {
  // Deterministic 128-bit FNV-1a-derived UUIDv4-formatted identifier so
  // concurrent gap reconciliation yields identical `cell:<uuid>` IDs.
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  let h3 = 0x85ebca6b;
  let h4 = 0xc2b2ae35;
  for (let i = 0; i < seed.length; i++) {
    const ch = seed.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ ((ch << 5) | i), 0x85ebca6b) >>> 0;
    h3 = Math.imul(h3 ^ (ch + (i << 3)), 0xc2b2ae35) >>> 0;
    h4 = Math.imul(h4 ^ (ch * 31 + i), 0x27d4eb2f) >>> 0;
  }
  const hex = (n: number) => n.toString(16).padStart(8, "0");
  const raw = `${hex(h1)}${hex(h2)}${hex(h3)}${hex(h4)}`;
  const variantNibble = (
    (parseInt(raw.slice(16, 17), 16) & 0x3) |
    0x8
  ).toString(16);
  return `${raw.slice(0, 8)}-${raw.slice(8, 12)}-4${raw.slice(13, 16)}-${variantNibble}${raw.slice(17, 20)}-${raw.slice(20, 32)}`;
}

function makeCellStoryId(seed?: string): string {
  return `${CELL_STORY_PREFIX}${seed ? deterministicUuidFromSeed(seed) : createWordDocId()}`;
}

export function getTableBlockMap(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
): Y.Map<unknown> | undefined {
  const ydoc = resolveReadDoc(target);
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const raw = blocksMap?.get(blockId);
  if (!(raw instanceof Y.Map)) return undefined;
  if (raw.get("kind") !== "table") return undefined;
  return raw;
}

/**
 * Compute how many enclosing tables wrap `storyId`.
 * Top-level stories (`body`, `header:*`, `footer:*`, `footnote:*`, `endnote:*`,
 * `textbox:*`) have depth `0`; cells of a top-level table have depth `1`, etc.
 */
export function getTableNestingDepth(
  target: WordDocTableTarget,
  storyId: string,
): number {
  const ydoc = resolveReadDoc(target);
  const stories = getWordDocStories(ydoc);
  if (!stories || !storyId.startsWith(CELL_STORY_PREFIX)) {
    return 0;
  }

  const parentByCellStory = new Map<string, string>();
  stories.forEach((rawStory, parentStoryId) => {
    if (!(rawStory instanceof Y.Map)) return;
    const blocks = rawStory.get("blocks");
    if (!(blocks instanceof Y.Map)) return;
    blocks.forEach((rawBlock) => {
      if (!(rawBlock instanceof Y.Map) || rawBlock.get("kind") !== "table") {
        return;
      }
      const cells = rawBlock.get("cells");
      if (!(cells instanceof Y.Map)) return;
      cells.forEach((rawCell) => {
        const cellStory = readMapField(
          rawCell as Y.Map<unknown> | Record<string, unknown>,
          "storyId",
        );
        if (typeof cellStory === "string" && cellStory.length > 0) {
          parentByCellStory.set(cellStory, parentStoryId);
        }
      });
    });
  });

  let depth = 0;
  let cursor: string | undefined = storyId;
  const visited = new Set<string>();
  while (cursor && cursor.startsWith(CELL_STORY_PREFIX)) {
    if (visited.has(cursor)) {
      return WORD_DOC_MAX_TABLE_DEPTH + 1;
    }
    visited.add(cursor);
    const parent = parentByCellStory.get(cursor);
    if (!parent) break;
    depth += 1;
    if (depth > WORD_DOC_MAX_TABLE_DEPTH) {
      return depth;
    }
    cursor = parent;
  }
  return depth;
}

function writeParagraphBlockIntoStory(
  blocksMap: Y.Map<unknown>,
  order: string,
  blockId?: string,
): string {
  const id = blockId ?? createWordDocId();
  const blockMap = new Y.Map<unknown>();
  blockMap.set("order", order);
  blockMap.set("kind", "para");
  blockMap.set("text", new Y.Text(""));
  blocksMap.set(id, blockMap);
  return id;
}

function ensureCellStoryTrailingParagraphInTxn(
  ydoc: Y.Doc,
  stories: Y.Map<unknown>,
  storyId: string,
  deterministicSeed?: string,
): boolean {
  let repaired = false;
  const rawStory = stories.get(storyId);
  let storyMap: Y.Map<unknown>;
  if (rawStory instanceof Y.Map) {
    storyMap = rawStory;
  } else {
    storyMap = new Y.Map<unknown>();
    storyMap.set("kind", "cell");
    storyMap.set("blocks", new Y.Map<unknown>());
    stories.set(storyId, storyMap);
    repaired = true;
  }
  const rawBlocks = storyMap.get("blocks");
  let blocksMap: Y.Map<unknown>;
  if (rawBlocks instanceof Y.Map) {
    blocksMap = rawBlocks;
  } else {
    blocksMap = new Y.Map<unknown>();
    storyMap.set("blocks", blocksMap);
    repaired = true;
  }
  const ordered = listOrderedStoryBlocks(ydoc, storyId);
  const last = ordered[ordered.length - 1];
  if (!last || last.kind !== "para") {
    const order = generateWordOrderKeyBetween(last ? last.order : null, null);
    const blockId = deterministicSeed
      ? deterministicUuidFromSeed(
          `${deterministicSeed}:trailing:${storyId}:${ordered.length}`,
        )
      : undefined;
    writeParagraphBlockIntoStory(blocksMap, order, blockId);
    repaired = true;
  }
  return repaired;
}

/**
 * Enforce the OOXML invariant that every cell story contains at least one
 * paragraph and ends with a paragraph (e.g. after inserting a nested table).
 */
export function ensureCellStoryTrailingParagraph(
  target: WordDocTableTarget,
  storyId: string,
  origin?: unknown,
): boolean {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const stories = getWordDocStories(ydoc);
  if (!stories) return false;

  const orderedBefore = listOrderedStoryBlocks(ydoc, storyId);
  const lastBefore = orderedBefore[orderedBefore.length - 1];
  if (
    stories.get(storyId) instanceof Y.Map &&
    (stories.get(storyId) as Y.Map<unknown>).get("blocks") instanceof Y.Map &&
    lastBefore &&
    lastBefore.kind === "para"
  ) {
    return false;
  }

  let added = false;
  ydoc.transact(() => {
    added = ensureCellStoryTrailingParagraphInTxn(ydoc, stories, storyId);
  }, resolvedOrigin);

  return added;
}

function createCellStoryInTxn(
  stories: Y.Map<unknown>,
  storyId: string,
  blockId?: string,
): void {
  if (stories.get(storyId) instanceof Y.Map) return;
  const storyMap = new Y.Map<unknown>();
  stories.set(storyId, storyMap);
  storyMap.set("kind", "cell");
  const blocks = new Y.Map<unknown>();
  storyMap.set("blocks", blocks);
  writeParagraphBlockIntoStory(
    blocks,
    generateWordOrderKeyBetween(null, null),
    blockId,
  );
}

function collectReachableCellStoryIds(stories: Y.Map<unknown>): Set<string> {
  const reachable = new Set<string>();
  const queue: string[] = [];
  stories.forEach((_rawStory, storyId) => {
    if (!storyId.startsWith(CELL_STORY_PREFIX)) {
      queue.push(storyId);
    }
  });
  const visited = new Set<string>();
  while (queue.length > 0) {
    const sid = queue.pop()!;
    if (visited.has(sid)) continue;
    visited.add(sid);
    const rawStory = stories.get(sid);
    if (!(rawStory instanceof Y.Map)) continue;
    const blocks = rawStory.get("blocks");
    if (!(blocks instanceof Y.Map)) continue;
    blocks.forEach((rawBlock) => {
      if (!(rawBlock instanceof Y.Map) || rawBlock.get("kind") !== "table") {
        return;
      }
      const cells = rawBlock.get("cells");
      if (!(cells instanceof Y.Map)) return;
      cells.forEach((rawCell) => {
        const cellStoryId = readMapField(
          rawCell as Y.Map<unknown> | Record<string, unknown>,
          "storyId",
        );
        if (typeof cellStoryId === "string" && cellStoryId.length > 0) {
          reachable.add(cellStoryId);
          if (!visited.has(cellStoryId)) {
            queue.push(cellStoryId);
          }
        }
      });
    });
  }
  return reachable;
}

function collectNestedCellStoriesInStory(
  stories: Y.Map<unknown>,
  storyId: string,
  acc: Set<string>,
  visited: Set<string>,
): void {
  if (visited.has(storyId)) return;
  visited.add(storyId);
  const storyMap = stories.get(storyId);
  if (!(storyMap instanceof Y.Map)) return;
  const blocks = storyMap.get("blocks");
  if (!(blocks instanceof Y.Map)) return;
  blocks.forEach((rawBlock) => {
    if (!(rawBlock instanceof Y.Map) || rawBlock.get("kind") !== "table") {
      return;
    }
    const cells = rawBlock.get("cells");
    if (!(cells instanceof Y.Map)) return;
    cells.forEach((rawCell) => {
      const sid = readMapField(
        rawCell as Y.Map<unknown> | Record<string, unknown>,
        "storyId",
      );
      if (typeof sid === "string" && sid.startsWith(CELL_STORY_PREFIX)) {
        acc.add(sid);
        collectNestedCellStoriesInStory(stories, sid, acc, visited);
      }
    });
  });
}

function pruneUnreferencedCellStories(
  ydoc: Y.Doc,
  candidateStoryIds: readonly string[],
): void {
  if (candidateStoryIds.length === 0) return;
  const stories = getWordDocStories(ydoc);
  if (!stories) return;

  const expanded = new Set<string>();
  const visited = new Set<string>();
  for (const sid of candidateStoryIds) {
    if (sid.startsWith(CELL_STORY_PREFIX)) {
      expanded.add(sid);
      collectNestedCellStoriesInStory(stories, sid, expanded, visited);
    }
  }

  const stillReferenced = collectReachableCellStoryIds(stories);
  for (const sid of expanded) {
    if (!stillReferenced.has(sid)) {
      stories.delete(sid);
    }
  }
}

function readGridCols(tableMap: Y.Map<unknown>): WordDocGridCol[] {
  const rawCols = tableMap.get("gridCols");
  if (!(rawCols instanceof Y.Map)) return [];
  const cols: WordDocGridCol[] = [];
  rawCols.forEach((rawCol, colId) => {
    const colObj = rawCol as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const order = readMapField(colObj, "order");
    const width = readMapField(colObj, "width");
    if (typeof order !== "string" || order.length === 0) return;
    cols.push({
      colId,
      order,
      width: sanitizeFinitePositive(width, DEFAULT_COL_WIDTH),
    });
  });
  cols.sort((a, b) => compareOrderAndId(a.order, a.colId, b.order, b.colId));
  return cols;
}

function readTableRows(tableMap: Y.Map<unknown>): WordDocTableRow[] {
  const rawRows = tableMap.get("rows");
  if (!(rawRows instanceof Y.Map)) return [];
  const rows: WordDocTableRow[] = [];
  rawRows.forEach((rawRow, rowId) => {
    const rowObj = rawRow as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const order = readMapField(rowObj, "order");
    if (typeof order !== "string" || order.length === 0) return;
    const props = toPlainObject(readMapField(rowObj, "props")) as
      WordDocRowProps | undefined;
    const controls = toPlainObject(readMapField(rowObj, "controls"));
    rows.push({
      rowId,
      order,
      ...(props ? { props } : {}),
      ...(controls ? { controls } : {}),
    });
  });
  rows.sort((a, b) => compareOrderAndId(a.order, a.rowId, b.order, b.rowId));
  return rows;
}

function writeColEntry(
  gridColsMap: Y.Map<unknown>,
  colId: string,
  order: string,
  width: number,
): void {
  const existing = gridColsMap.get(colId);
  if (existing instanceof Y.Map) {
    existing.set("order", order);
    existing.set("width", width);
    return;
  }
  gridColsMap.set(colId, { order, width });
}

function writeRowEntry(
  rowsMap: Y.Map<unknown>,
  rowId: string,
  order: string,
  props?: WordDocRowProps,
  controls?: Record<string, unknown>,
): void {
  const entry: Record<string, unknown> = { order };
  if (props && Object.keys(props).length > 0) {
    entry.props = structuredClone(props);
  }
  if (controls && Object.keys(controls).length > 0) {
    entry.controls = structuredClone(controls);
  }
  rowsMap.set(rowId, entry);
}

function writeCellEntry(
  cellsMap: Y.Map<unknown>,
  key: string,
  data: {
    rowId: string;
    startColId: string;
    endColId: string;
    vmerge: WordDocVMerge;
    storyId: string;
    props?: WordDocCellProps;
    controls?: Record<string, unknown>;
  },
): Y.Map<unknown> {
  const cellMap = new Y.Map<unknown>();
  cellMap.set("rowId", data.rowId);
  cellMap.set("startColId", data.startColId);
  cellMap.set("endColId", data.endColId);
  cellMap.set("vmerge", data.vmerge);
  cellMap.set("storyId", data.storyId);
  if (data.props && Object.keys(data.props).length > 0) {
    cellMap.set("props", structuredClone(data.props));
  }
  if (data.controls && Object.keys(data.controls).length > 0) {
    cellMap.set("controls", structuredClone(data.controls));
  }
  cellsMap.set(key, cellMap);
  return cellMap;
}

function setCellField(
  cellsMap: Y.Map<unknown>,
  key: string,
  field: string,
  value: unknown,
): void {
  const existing = cellsMap.get(key);
  if (existing instanceof Y.Map) {
    if (value === undefined || value === null) {
      existing.delete(field);
    } else {
      existing.set(field, structuredClone(value));
    }
    return;
  }
  if (typeof existing === "object" && existing !== null) {
    const copy = structuredClone(existing) as Record<string, unknown>;
    if (value === undefined || value === null) {
      delete copy[field];
    } else {
      copy[field] = structuredClone(value);
    }
    cellsMap.set(key, copy);
  }
}

function readRawCellRecord(rawCell: unknown): {
  rowId: string;
  startColId: string;
  endColId: string;
  vmerge: WordDocVMerge;
  storyId: string;
  props?: WordDocCellProps;
  controls?: Record<string, unknown>;
} | null {
  const cellObj = rawCell as
    Y.Map<unknown> | Record<string, unknown> | undefined;
  if (!cellObj) return null;
  const rowId = readMapField(cellObj, "rowId");
  const startColId = readMapField(cellObj, "startColId");
  const endColId = readMapField(cellObj, "endColId");
  const vmerge = readMapField(cellObj, "vmerge");
  const storyId = readMapField(cellObj, "storyId");
  if (
    typeof rowId !== "string" ||
    typeof startColId !== "string" ||
    typeof endColId !== "string" ||
    typeof storyId !== "string"
  ) {
    return null;
  }
  const normalizedVMerge: WordDocVMerge =
    vmerge === "restart" || vmerge === "continue" ? vmerge : "none";
  const props = toPlainObject(readMapField(cellObj, "props")) as
    WordDocCellProps | undefined;
  const controls = toPlainObject(readMapField(cellObj, "controls"));
  return {
    rowId,
    startColId,
    endColId,
    vmerge: normalizedVMerge,
    storyId,
    ...(props ? { props } : {}),
    ...(controls ? { controls } : {}),
  };
}

function computeSpanWidth(
  cols: readonly WordDocGridCol[],
  startIdx: number,
  endIdx: number,
): number {
  let sum = 0;
  for (let i = startIdx; i <= endIdx && i < cols.length; i++) {
    sum += cols[i].width;
  }
  return sum;
}

function getRowGridBounds(
  row: WordDocTableRow,
  numCols: number,
): { gridBefore: number; gridAfter: number; activeEnd: number } {
  const rawBefore =
    typeof row.props?.gridBefore === "number" ? row.props.gridBefore : 0;
  const rawAfter =
    typeof row.props?.gridAfter === "number" ? row.props.gridAfter : 0;
  const gridBefore = clampInt(rawBefore, 0, numCols);
  const gridAfter = clampInt(rawAfter, 0, Math.max(0, numCols - gridBefore));
  return {
    gridBefore,
    gridAfter,
    activeEnd: Math.max(gridBefore, numCols - gridAfter),
  };
}

/**
 * Read an ordered, grid-resolved snapshot of a `myoxus:word-doc` table block.
 */
export function readTableSnapshot(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
): WordDocTableSnapshot | undefined {
  const tableMap = getTableBlockMap(target, storyId, blockId);
  if (!tableMap) return undefined;

  const order = tableMap.get("order");
  if (typeof order !== "string") return undefined;

  const gridCols = readGridCols(tableMap);
  const rows = readTableRows(tableMap);
  const colIndexById = new Map<string, number>();
  gridCols.forEach((c, idx) => colIndexById.set(c.colId, idx));
  const rowIndexById = new Map<string, number>();
  rows.forEach((r, idx) => rowIndexById.set(r.rowId, idx));

  const cellsByKey = new Map<string, WordDocTableCell>();
  const cellsByRowMut = new Map<string, WordDocTableCell[]>();
  const rawCells = tableMap.get("cells");
  if (rawCells instanceof Y.Map) {
    rawCells.forEach((rawCell, key) => {
      const rec = readRawCellRecord(rawCell);
      if (!rec || !rowIndexById.has(rec.rowId)) return;
      const startColIndex = colIndexById.get(rec.startColId);
      const endColIndex = colIndexById.get(rec.endColId);
      if (startColIndex === undefined || endColIndex === undefined) return;
      const lo = Math.min(startColIndex, endColIndex);
      const hi = Math.max(startColIndex, endColIndex);
      const cell: WordDocTableCell = {
        key,
        rowId: rec.rowId,
        startColId: gridCols[lo].colId,
        endColId: gridCols[hi].colId,
        vmerge: rec.vmerge,
        storyId: rec.storyId,
        ...(rec.props ? { props: rec.props } : {}),
        ...(rec.controls ? { controls: rec.controls } : {}),
        startColIndex: lo,
        endColIndex: hi,
        colSpan: hi - lo + 1,
      };
      cellsByKey.set(key, cell);
      const list = cellsByRowMut.get(rec.rowId) ?? [];
      list.push(cell);
      cellsByRowMut.set(rec.rowId, list);
    });
  }

  const cellsByRow = new Map<string, readonly WordDocTableCell[]>();
  const grid: (WordDocTableCell | null)[][] = rows.map(() =>
    Array.from(
      { length: gridCols.length },
      (): WordDocTableCell | null => null,
    ),
  );

  rows.forEach((row, rIdx) => {
    const list = cellsByRowMut.get(row.rowId) ?? [];
    list.sort((a, b) =>
      a.startColIndex !== b.startColIndex
        ? a.startColIndex - b.startColIndex
        : a.key.localeCompare(b.key),
    );
    cellsByRow.set(row.rowId, list);
    for (const cell of list) {
      for (let c = cell.startColIndex; c <= cell.endColIndex; c++) {
        if (grid[rIdx][c] === null) {
          grid[rIdx][c] = cell;
        }
      }
    }
  });

  const props = toPlainObject(tableMap.get("props")) as
    WordDocTableProps | undefined;
  const controls = toPlainObject(tableMap.get("controls"));

  return {
    storyId,
    blockId,
    order,
    ...(props ? { props } : {}),
    ...(controls ? { controls } : {}),
    gridCols,
    rows,
    cellsByKey,
    cellsByRow,
    grid,
  };
}

export function resolveVerticalMergeExtent(
  snapshot: WordDocTableSnapshot,
  rowIndex: number,
  colIndex: number,
): { topRowIndex: number; rowCount: number } | null {
  if (
    rowIndex < 0 ||
    rowIndex >= snapshot.rows.length ||
    colIndex < 0 ||
    colIndex >= snapshot.gridCols.length
  ) {
    return null;
  }
  const cell = snapshot.grid[rowIndex][colIndex];
  if (!cell) return null;
  const anchorCol = cell.startColIndex;

  const vmergeAt = (rr: number): WordDocVMerge | null => {
    const c = snapshot.grid[rr]?.[anchorCol];
    if (
      !c ||
      c.startColIndex !== anchorCol ||
      c.endColIndex !== cell.endColIndex
    ) {
      return null;
    }
    return c.vmerge;
  };

  let top = rowIndex;
  if (cell.vmerge === "continue") {
    while (top > 0) {
      const up = vmergeAt(top - 1);
      if (up === null || up === "none") break;
      top -= 1;
      if (up === "restart") break;
    }
  }

  let count = 1;
  if (vmergeAt(top) !== "none") {
    while (
      top + count < snapshot.rows.length &&
      vmergeAt(top + count) === "continue"
    ) {
      count += 1;
    }
  }
  return { topRowIndex: top, rowCount: count };
}

/**
 * Insert a new OOXML grid-faithful table block into `storyId`.
 */
export function insertTable(
  target: WordDocTableTarget,
  storyId: string = BODY_STORY_ID,
  options: InsertTableOptions = {},
): InsertTableResult {
  const { ydoc, origin } = resolveWriteContext(target, options.origin);
  ensureWordDocRoot(ydoc, origin);

  const depth = getTableNestingDepth(ydoc, storyId);
  if (depth >= WORD_DOC_MAX_TABLE_DEPTH) {
    throw new Error(
      `Table nesting depth cannot exceed ${WORD_DOC_MAX_TABLE_DEPTH}`,
    );
  }

  const stories = getWordDocStories(ydoc);
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  if (!stories || !blocksMap) {
    throw new Error(`Missing WordDoc story: ${storyId}`);
  }

  const rowCount = clampInt(options.rows ?? 2, 1, WORD_DOC_MAX_TABLE_ROWS);
  const colCount = clampInt(options.cols ?? 2, 1, WORD_DOC_MAX_TABLE_COLS);
  const totalWidth = sanitizeFinitePositive(options.width, DEFAULT_TABLE_WIDTH);
  const defaultWidth = Math.max(MIN_COL_WIDTH, totalWidth / colCount);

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

  const blockId = options.blockId ?? createWordDocId();
  const order = generateWordOrderKeyBetween(lower, upper);

  const colIds: string[] = [];
  const rowIds: string[] = [];
  const cellKeys: string[] = [];
  const cellStoryIds: string[] = [];

  ydoc.transact(() => {
    const blockMap = new Y.Map<unknown>();
    blocksMap.set(blockId, blockMap);
    blockMap.set("order", order);
    blockMap.set("kind", "table");

    const tablePropsPatch = options.props
      ? normalizeTablePropsPatch(options.props)
      : { style: "TableGrid" };
    const cleanProps = applyObjectPatch(undefined, tablePropsPatch);
    if (cleanProps) {
      blockMap.set("props", cleanProps);
    }

    const gridColsMap = new Y.Map<unknown>();
    blockMap.set("gridCols", gridColsMap);
    const rowsMap = new Y.Map<unknown>();
    blockMap.set("rows", rowsMap);
    const cellsMap = new Y.Map<unknown>();
    blockMap.set("cells", cellsMap);

    const colWidths: number[] = [];
    let prevColOrder: string | null = null;
    for (let c = 0; c < colCount; c++) {
      const colId = createWordDocId();
      const colOrder = generateWordOrderKeyBetween(prevColOrder, null);
      prevColOrder = colOrder;
      const w = sanitizeFinitePositive(options.colWidths?.[c], defaultWidth);
      colIds.push(colId);
      colWidths.push(w);
      writeColEntry(gridColsMap, colId, colOrder, w);
    }
    let prevRowOrder: string | null = null;
    const baseCellPatch = options.defaultCellProps
      ? normalizeCellPropsPatch(options.defaultCellProps)
      : undefined;

    for (let r = 0; r < rowCount; r++) {
      const rowId = createWordDocId();
      const rowOrder = generateWordOrderKeyBetween(prevRowOrder, null);
      prevRowOrder = rowOrder;
      rowIds.push(rowId);
      writeRowEntry(rowsMap, rowId, rowOrder);

      for (let c = 0; c < colCount; c++) {
        const colId = colIds[c];
        const cellKey = makeTableCellKey(rowId, colId);
        const cellStoryId = makeCellStoryId();
        cellKeys.push(cellKey);
        cellStoryIds.push(cellStoryId);

        const cellProps = baseCellPatch
          ? applyObjectPatch({ width: colWidths[c] }, baseCellPatch)
          : { width: colWidths[c] };
        createCellStoryInTxn(stories, cellStoryId);
        writeCellEntry(cellsMap, cellKey, {
          rowId,
          startColId: colId,
          endColId: colId,
          vmerge: "none",
          storyId: cellStoryId,
          ...(cellProps ? { props: cellProps as WordDocCellProps } : {}),
        });
      }
    }

    if (storyId.startsWith(CELL_STORY_PREFIX)) {
      ensureCellStoryTrailingParagraphInTxn(ydoc, stories, storyId);
    }
  }, origin);

  return {
    blockId,
    order,
    colIds,
    rowIds,
    cellKeys,
    cellStoryIds,
  };
}

/**
 * Delete a table block from `storyId` and prune all unreferenced `cell:*` stories.
 */
export function deleteTable(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  origin?: unknown,
): boolean {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const stories = getWordDocStories(ydoc);
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const tableMap = blocksMap?.get(blockId);
  if (
    !stories ||
    !(tableMap instanceof Y.Map) ||
    tableMap.get("kind") !== "table"
  ) {
    return false;
  }

  ydoc.transact(() => {
    const candidateStories: string[] = [];
    const cells = tableMap.get("cells");
    if (cells instanceof Y.Map) {
      cells.forEach((rawCell) => {
        const sid = readMapField(
          rawCell as Y.Map<unknown> | Record<string, unknown>,
          "storyId",
        );
        if (typeof sid === "string") {
          candidateStories.push(sid);
        }
      });
    }
    blocksMap!.delete(blockId);
    pruneUnreferencedCellStories(ydoc, candidateStories);
    if (storyId.startsWith(CELL_STORY_PREFIX)) {
      ensureCellStoryTrailingParagraphInTxn(ydoc, stories, storyId);
    }
  }, resolvedOrigin);

  return true;
}

/**
 * Insert a new row copied (borders, shading, widths, margins, ragged bounds;
 * clearing `header`, `del`, and `vmerge: "restart"`) at the requested position.
 */
export function insertTableRow(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  options: InsertTableRowOptions = {},
): InsertTableRowResult | null {
  const { ydoc, origin } = resolveWriteContext(target, options.origin);
  const snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const stories = getWordDocStories(ydoc);
  if (!snapshot || !tableMap || !stories) return null;
  if (snapshot.rows.length >= WORD_DOC_MAX_TABLE_ROWS) return null;

  const rowsMap = tableMap.get("rows");
  const cellsMap = tableMap.get("cells");
  if (!(rowsMap instanceof Y.Map) || !(cellsMap instanceof Y.Map)) return null;

  let insertIdx = snapshot.rows.length;
  if (options.afterRowId !== undefined) {
    const idx = snapshot.rows.findIndex((r) => r.rowId === options.afterRowId);
    if (idx === -1) return null;
    insertIdx = idx + 1;
  } else if (options.beforeRowId !== undefined) {
    const idx = snapshot.rows.findIndex((r) => r.rowId === options.beforeRowId);
    if (idx === -1) return null;
    insertIdx = idx;
  } else if (options.atIndex !== undefined) {
    insertIdx = clampInt(options.atIndex, 0, snapshot.rows.length);
  }

  const lowerOrder = insertIdx > 0 ? snapshot.rows[insertIdx - 1].order : null;
  const upperOrder =
    insertIdx < snapshot.rows.length ? snapshot.rows[insertIdx].order : null;
  const rowOrder = generateWordOrderKeyBetween(lowerOrder, upperOrder);
  const rowId = options.rowId ?? createWordDocId();

  const likeIdx =
    options.likeRowId !== undefined
      ? snapshot.rows.findIndex((r) => r.rowId === options.likeRowId)
      : Math.min(
          Math.max(0, insertIdx > 0 ? insertIdx - 1 : 0),
          Math.max(0, snapshot.rows.length - 1),
        );
  const likeRow = likeIdx >= 0 ? snapshot.rows[likeIdx] : undefined;

  const rowPropsPatch: Record<string, unknown> = likeRow?.props
    ? { ...structuredClone(likeRow.props), header: false, del: null }
    : {};
  if (options.props) {
    Object.assign(rowPropsPatch, normalizeRowPropsPatch(options.props));
  }
  const cleanRowProps = applyObjectPatch(undefined, rowPropsPatch) as
    WordDocRowProps | undefined;

  const cellKeys: string[] = [];
  const cellStoryIds: string[] = [];

  ydoc.transact(() => {
    writeRowEntry(rowsMap, rowId, rowOrder, cleanRowProps);

    const rowAbove = insertIdx > 0 ? snapshot.rows[insertIdx - 1] : undefined;
    const rowBelow =
      insertIdx < snapshot.rows.length ? snapshot.rows[insertIdx] : undefined;
    const likeCells = likeRow
      ? (snapshot.cellsByRow.get(likeRow.rowId) ?? [])
      : [];

    if (
      likeCells.length > 0 &&
      options.props?.gridBefore === undefined &&
      options.props?.gridAfter === undefined
    ) {
      for (const templateCell of likeCells) {
        let vmerge: WordDocVMerge = "none";
        if (rowAbove && rowBelow) {
          const aboveCell =
            snapshot.grid[insertIdx - 1]?.[templateCell.startColIndex];
          const belowCell =
            snapshot.grid[insertIdx]?.[templateCell.startColIndex];
          if (
            aboveCell &&
            belowCell &&
            aboveCell.startColId === templateCell.startColId &&
            belowCell.startColId === templateCell.startColId &&
            aboveCell.endColId === templateCell.endColId &&
            belowCell.endColId === templateCell.endColId &&
            (aboveCell.vmerge === "restart" ||
              aboveCell.vmerge === "continue") &&
            belowCell.vmerge === "continue"
          ) {
            vmerge = "continue";
          }
        }
        const cellKey = makeTableCellKey(rowId, templateCell.startColId);
        const cellStoryId = makeCellStoryId();
        cellKeys.push(cellKey);
        cellStoryIds.push(cellStoryId);
        createCellStoryInTxn(stories, cellStoryId);
        writeCellEntry(cellsMap, cellKey, {
          rowId,
          startColId: templateCell.startColId,
          endColId: templateCell.endColId,
          vmerge,
          storyId: cellStoryId,
          ...(templateCell.props
            ? { props: structuredClone(templateCell.props) }
            : {}),
        });
      }
    } else {
      const dummyRow: WordDocTableRow = {
        rowId,
        order: rowOrder,
        ...(cleanRowProps ? { props: cleanRowProps } : {}),
      };
      const { gridBefore, activeEnd } = getRowGridBounds(
        dummyRow,
        snapshot.gridCols.length,
      );
      for (let c = gridBefore; c < activeEnd; c++) {
        const col = snapshot.gridCols[c];
        const cellKey = makeTableCellKey(rowId, col.colId);
        const cellStoryId = makeCellStoryId();
        cellKeys.push(cellKey);
        cellStoryIds.push(cellStoryId);
        createCellStoryInTxn(stories, cellStoryId);
        writeCellEntry(cellsMap, cellKey, {
          rowId,
          startColId: col.colId,
          endColId: col.colId,
          vmerge: "none",
          storyId: cellStoryId,
          props: { width: col.width },
        });
      }
    }
  }, origin);

  return { rowId, order: rowOrder, cellKeys, cellStoryIds };
}

/**
 * Delete row `rowId` and promote any `vmerge: "continue"` cells directly below
 * a deleted `"restart"` cell so vertical merges stay valid.
 */
export function deleteTableRow(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  origin?: unknown,
): boolean {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  if (isWordDocSession(target) && target.isTrackingChanges()) {
    const res = trackedDeleteTableRow(
      ydoc,
      storyId,
      blockId,
      rowId,
      target.getRevisionActor(),
      { origin: resolvedOrigin, trackChanges: true },
    );
    return Boolean(res.revId || res.deletedPhysically);
  }
  const snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  if (!snapshot || !tableMap) return false;

  const rowIndex = snapshot.rows.findIndex((r) => r.rowId === rowId);
  if (rowIndex === -1) return false;

  const rowsMap = tableMap.get("rows");
  const cellsMap = tableMap.get("cells");
  if (!(rowsMap instanceof Y.Map) || !(cellsMap instanceof Y.Map)) return false;

  const rowCells = snapshot.cellsByRow.get(rowId) ?? [];
  const nextRow = snapshot.rows[rowIndex + 1];
  const nextNextRow = snapshot.rows[rowIndex + 2];

  ydoc.transact(() => {
    for (const cell of rowCells) {
      if (cell.vmerge === "restart" && nextRow) {
        const belowCell = snapshot.grid[rowIndex + 1]?.[cell.startColIndex];
        if (
          belowCell &&
          belowCell.startColIndex === cell.startColIndex &&
          belowCell.endColIndex === cell.endColIndex &&
          belowCell.vmerge === "continue"
        ) {
          const furtherCell = nextNextRow
            ? snapshot.grid[rowIndex + 2]?.[cell.startColIndex]
            : null;
          const continuesFurther =
            furtherCell !== null &&
            furtherCell !== undefined &&
            furtherCell.startColIndex === cell.startColIndex &&
            furtherCell.endColIndex === cell.endColIndex &&
            furtherCell.vmerge === "continue";
          setCellField(
            cellsMap,
            belowCell.key,
            "vmerge",
            continuesFurther ? "restart" : "none",
          );
        }
      }
    }

    const removedStories: string[] = [];
    for (const cell of rowCells) {
      removedStories.push(cell.storyId);
      cellsMap.delete(cell.key);
    }
    rowsMap.delete(rowId);
    pruneUnreferencedCellStories(ydoc, removedStories);
  }, resolvedOrigin);

  return true;
}

/**
 * Insert a grid column into `gridCols` using fractional order keys, widening
 * any cells whose `[startColId..endColId]` span strictly encloses the new slot.
 */
export function insertTableColumn(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  options: InsertTableColumnOptions = {},
): InsertTableColumnResult | null {
  const { ydoc, origin } = resolveWriteContext(target, options.origin);
  const snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const stories = getWordDocStories(ydoc);
  if (!snapshot || !tableMap || !stories) return null;
  if (snapshot.gridCols.length >= WORD_DOC_MAX_TABLE_COLS) return null;

  const gridColsMap = tableMap.get("gridCols");
  const rowsMap = tableMap.get("rows");
  const cellsMap = tableMap.get("cells");
  if (
    !(gridColsMap instanceof Y.Map) ||
    !(rowsMap instanceof Y.Map) ||
    !(cellsMap instanceof Y.Map)
  ) {
    return null;
  }

  let insertIdx = snapshot.gridCols.length;
  if (options.afterColId !== undefined) {
    const idx = snapshot.gridCols.findIndex(
      (c) => c.colId === options.afterColId,
    );
    if (idx === -1) return null;
    insertIdx = idx + 1;
  } else if (options.beforeColId !== undefined) {
    const idx = snapshot.gridCols.findIndex(
      (c) => c.colId === options.beforeColId,
    );
    if (idx === -1) return null;
    insertIdx = idx;
  } else if (options.atIndex !== undefined) {
    insertIdx = clampInt(options.atIndex, 0, snapshot.gridCols.length);
  }

  const lowerOrder =
    insertIdx > 0 ? snapshot.gridCols[insertIdx - 1].order : null;
  const upperOrder =
    insertIdx < snapshot.gridCols.length
      ? snapshot.gridCols[insertIdx].order
      : null;
  const colOrder = generateWordOrderKeyBetween(lowerOrder, upperOrder);
  const colId = options.colId ?? createWordDocId();
  const refWidth =
    snapshot.gridCols[
      Math.min(insertIdx, Math.max(0, snapshot.gridCols.length - 1))
    ]?.width ?? DEFAULT_COL_WIDTH;
  const width = sanitizeFinitePositive(options.width, refWidth);

  const createdCellKeys: string[] = [];

  ydoc.transact(() => {
    writeColEntry(gridColsMap, colId, colOrder, width);

    const oldCols = snapshot.gridCols.length;
    for (const row of snapshot.rows) {
      const { gridBefore, gridAfter, activeEnd } = getRowGridBounds(
        row,
        oldCols,
      );
      if (insertIdx < gridBefore) {
        const nextProps = applyObjectPatch(row.props, {
          gridBefore: gridBefore + 1,
        }) as WordDocRowProps | undefined;
        writeRowEntry(rowsMap, row.rowId, row.order, nextProps, row.controls);
        continue;
      }
      if (insertIdx > activeEnd) {
        const nextProps = applyObjectPatch(row.props, {
          gridAfter: gridAfter + 1,
        }) as WordDocRowProps | undefined;
        writeRowEntry(rowsMap, row.rowId, row.order, nextProps, row.controls);
        continue;
      }

      const rowCells = snapshot.cellsByRow.get(row.rowId) ?? [];
      const enclosing = rowCells.find(
        (c) => c.startColIndex < insertIdx && insertIdx <= c.endColIndex,
      );
      if (enclosing) {
        if (
          enclosing.props?.width !== undefined &&
          enclosing.props.width !== null
        ) {
          const nextProps = applyObjectPatch(enclosing.props, {
            width: enclosing.props.width + width,
          });
          setCellField(cellsMap, enclosing.key, "props", nextProps ?? null);
        }
        continue;
      }

      const cellKey = makeTableCellKey(row.rowId, colId);
      const cellStoryId = makeCellStoryId();
      createdCellKeys.push(cellKey);
      createCellStoryInTxn(stories, cellStoryId);
      writeCellEntry(cellsMap, cellKey, {
        rowId: row.rowId,
        startColId: colId,
        endColId: colId,
        vmerge: "none",
        storyId: cellStoryId,
        props: { width },
      });
    }
  }, origin);

  return { colId, order: colOrder, width, createdCellKeys };
}

/**
 * Delete grid column `colId` (retaining at least 1 grid column), shrinking
 * spanning cells and re-keying cells that started at `colId` to the next column.
 */
export function deleteTableColumn(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  colId: string,
  origin?: unknown,
): boolean {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  if (!snapshot || !tableMap) return false;
  if (snapshot.gridCols.length <= 1) return false;

  const delIdx = snapshot.gridCols.findIndex((c) => c.colId === colId);
  if (delIdx === -1) return false;

  const gridColsMap = tableMap.get("gridCols");
  const rowsMap = tableMap.get("rows");
  const cellsMap = tableMap.get("cells");
  if (
    !(gridColsMap instanceof Y.Map) ||
    !(rowsMap instanceof Y.Map) ||
    !(cellsMap instanceof Y.Map)
  ) {
    return false;
  }

  const prevColId =
    delIdx > 0 ? snapshot.gridCols[delIdx - 1].colId : undefined;
  const nextColId =
    delIdx + 1 < snapshot.gridCols.length
      ? snapshot.gridCols[delIdx + 1].colId
      : undefined;
  const delWidth = snapshot.gridCols[delIdx].width;

  ydoc.transact(() => {
    const removedStories: string[] = [];
    const oldCols = snapshot.gridCols.length;

    for (const row of snapshot.rows) {
      const { gridBefore, gridAfter, activeEnd } = getRowGridBounds(
        row,
        oldCols,
      );
      if (delIdx < gridBefore) {
        const nextProps = applyObjectPatch(row.props, {
          gridBefore: Math.max(0, gridBefore - 1),
        }) as WordDocRowProps | undefined;
        writeRowEntry(rowsMap, row.rowId, row.order, nextProps, row.controls);
        continue;
      }
      if (delIdx >= activeEnd && gridAfter > 0) {
        const nextProps = applyObjectPatch(row.props, {
          gridAfter: Math.max(0, gridAfter - 1),
        }) as WordDocRowProps | undefined;
        writeRowEntry(rowsMap, row.rowId, row.order, nextProps, row.controls);
        continue;
      }

      const rowCells = snapshot.cellsByRow.get(row.rowId) ?? [];
      const covering = rowCells.find(
        (c) => c.startColIndex <= delIdx && delIdx <= c.endColIndex,
      );
      if (!covering) continue;

      if (covering.colSpan === 1) {
        removedStories.push(covering.storyId);
        cellsMap.delete(covering.key);
        if (rowCells.length <= 1) {
          rowsMap.delete(row.rowId);
        }
        continue;
      }

      const newWidth =
        covering.props?.width !== undefined && covering.props.width !== null
          ? Math.max(MIN_COL_WIDTH, covering.props.width - delWidth)
          : undefined;
      const nextProps =
        newWidth !== undefined
          ? (applyObjectPatch(covering.props, { width: newWidth }) as
              WordDocCellProps | undefined)
          : covering.props;

      if (covering.startColId === colId && nextColId) {
        const newKey = makeTableCellKey(row.rowId, nextColId);
        cellsMap.delete(covering.key);
        writeCellEntry(cellsMap, newKey, {
          rowId: row.rowId,
          startColId: nextColId,
          endColId: covering.endColId,
          vmerge: covering.vmerge,
          storyId: covering.storyId,
          ...(nextProps ? { props: nextProps } : {}),
          ...(covering.controls ? { controls: covering.controls } : {}),
        });
      } else if (covering.endColId === colId && prevColId) {
        setCellField(cellsMap, covering.key, "endColId", prevColId);
        if (newWidth !== undefined) {
          setCellField(cellsMap, covering.key, "props", nextProps ?? null);
        }
      } else if (newWidth !== undefined) {
        setCellField(cellsMap, covering.key, "props", nextProps ?? null);
      }
    }

    gridColsMap.delete(colId);
    repairBrokenVMergeChainsInTxn(tableMap, cellsMap);
    pruneUnreferencedCellStories(ydoc, removedStories);
  }, resolvedOrigin);

  return true;
}

function isSingleEmptyParagraphStory(ydoc: Y.Doc, storyId: string): boolean {
  const blocks = listOrderedStoryBlocks(ydoc, storyId);
  if (blocks.length !== 1) return false;
  const blk = blocks[0];
  if (blk.kind !== "para") return false;
  if (blk.text.length > 0) return false;
  if (blk.section) return false;
  return true;
}

function repairBrokenVMergeChainsInTxn(
  tableMap: Y.Map<unknown>,
  cellsMap: Y.Map<unknown>,
): void {
  const cols = readGridCols(tableMap);
  const rows = readTableRows(tableMap);
  if (cols.length === 0 || rows.length === 0) return;

  const colIndexById = new Map<string, number>();
  cols.forEach((c, idx) => colIndexById.set(c.colId, idx));
  const rowIndexById = new Map<string, number>();
  rows.forEach((r, idx) => rowIndexById.set(r.rowId, idx));

  const cellsByRow = new Map<
    string,
    Array<{
      key: string;
      startIdx: number;
      endIdx: number;
      vmerge: WordDocVMerge;
    }>
  >();

  cellsMap.forEach((rawCell, key) => {
    const rec = readRawCellRecord(rawCell);
    if (!rec || !rowIndexById.has(rec.rowId)) return;
    const sIdx = colIndexById.get(rec.startColId);
    const eIdx = colIndexById.get(rec.endColId);
    if (sIdx === undefined || eIdx === undefined) return;
    const startIdx = Math.min(sIdx, eIdx);
    const endIdx = Math.max(sIdx, eIdx);
    const list = cellsByRow.get(rec.rowId) ?? [];
    list.push({ key, startIdx, endIdx, vmerge: rec.vmerge });
    cellsByRow.set(rec.rowId, list);
  });

  for (const list of cellsByRow.values()) {
    list.sort((a, b) =>
      a.startIdx !== b.startIdx
        ? a.startIdx - b.startIdx
        : a.key === b.key
          ? 0
          : a.key < b.key
            ? -1
            : 1,
    );
  }

  let prevSlots: Array<{
    startIdx: number;
    endIdx: number;
    vmerge: WordDocVMerge;
  } | null> = [];
  for (let rIdx = 0; rIdx < rows.length; rIdx++) {
    const row = rows[rIdx];
    const rowList = cellsByRow.get(row.rowId) ?? [];
    const nextRow = rIdx + 1 < rows.length ? rows[rIdx + 1] : undefined;
    const nextRowList = nextRow ? (cellsByRow.get(nextRow.rowId) ?? []) : [];
    const rowSlots: Array<{
      startIdx: number;
      endIdx: number;
      vmerge: WordDocVMerge;
    } | null> = Array.from({ length: cols.length }, () => null);

    for (const cell of rowList) {
      if (cell.vmerge === "continue") {
        const above = rIdx > 0 ? prevSlots[cell.startIdx] : null;
        const validParent =
          above !== null &&
          above !== undefined &&
          above.startIdx === cell.startIdx &&
          above.endIdx === cell.endIdx &&
          (above.vmerge === "restart" || above.vmerge === "continue");
        if (!validParent) {
          const hasFurtherContinue = nextRowList.some(
            (n) =>
              n.startIdx === cell.startIdx &&
              n.endIdx === cell.endIdx &&
              n.vmerge === "continue",
          );
          const nextVMerge: WordDocVMerge = hasFurtherContinue
            ? "restart"
            : "none";
          cell.vmerge = nextVMerge;
          setCellField(cellsMap, cell.key, "vmerge", nextVMerge);
        }
      }
      for (let i = cell.startIdx; i <= cell.endIdx; i++) {
        if (rowSlots[i] === null) {
          rowSlots[i] = {
            startIdx: cell.startIdx,
            endIdx: cell.endIdx,
            vmerge: cell.vmerge,
          };
        }
      }
    }
    prevSlots = rowSlots;
  }
}

function cloneRawBlockToStory(
  srcBlockMap: Y.Map<unknown>,
  dstBlocksMap: Y.Map<unknown>,
  order: string,
  blockId?: string,
): void {
  const newBlockId = blockId ?? createWordDocId();
  const kind = srcBlockMap.get("kind");
  const cloned = new Y.Map<unknown>();
  dstBlocksMap.set(newBlockId, cloned);
  cloned.set("order", order);
  cloned.set("kind", kind);

  if (kind === "para") {
    const props = toPlainObject(srcBlockMap.get("props"));
    if (props && Object.keys(props).length > 0) cloned.set("props", props);
    const mark = toPlainObject(srcBlockMap.get("mark"));
    if (mark && Object.keys(mark).length > 0) cloned.set("mark", mark);
    const section = toPlainObject(srcBlockMap.get("section"));
    if (section && Object.keys(section).length > 0) {
      cloned.set("section", section);
    }

    const dstText = new Y.Text();
    const srcText = srcBlockMap.get("text");
    if (srcText instanceof Y.Text) {
      const delta = srcText.toDelta() as Array<{
        insert: string | Record<string, unknown>;
        attributes?: Record<string, unknown>;
      }>;
      if (delta.length > 0) {
        dstText.applyDelta(
          delta.map((op) => ({
            insert:
              typeof op.insert === "string"
                ? op.insert
                : structuredClone(op.insert),
            ...(op.attributes
              ? { attributes: structuredClone(op.attributes) }
              : {}),
          })),
        );
      }
    }
    cloned.set("text", dstText);
    return;
  }

  if (kind === "table") {
    const props = toPlainObject(srcBlockMap.get("props"));
    if (props && Object.keys(props).length > 0) cloned.set("props", props);
    const controls = toPlainObject(srcBlockMap.get("controls"));
    if (controls && Object.keys(controls).length > 0) {
      cloned.set("controls", controls);
    }

    const dstGridCols = new Y.Map<unknown>();
    const srcGridCols = srcBlockMap.get("gridCols");
    if (srcGridCols instanceof Y.Map) {
      srcGridCols.forEach((v, k) => {
        dstGridCols.set(
          k,
          v instanceof Y.Map ? toPlainObject(v) : structuredClone(v),
        );
      });
    }
    cloned.set("gridCols", dstGridCols);

    const dstRows = new Y.Map<unknown>();
    const srcRows = srcBlockMap.get("rows");
    if (srcRows instanceof Y.Map) {
      srcRows.forEach((v, k) => {
        dstRows.set(
          k,
          v instanceof Y.Map ? toPlainObject(v) : structuredClone(v),
        );
      });
    }
    cloned.set("rows", dstRows);

    const dstCells = new Y.Map<unknown>();
    const srcCells = srcBlockMap.get("cells");
    if (srcCells instanceof Y.Map) {
      srcCells.forEach((v, k) => {
        const rec = readRawCellRecord(v);
        if (rec) {
          writeCellEntry(dstCells, k, rec);
        }
      });
    }
    cloned.set("cells", dstCells);
  }
}

function appendStoryContent(
  ydoc: Y.Doc,
  dstStoryId: string,
  srcStoryId: string,
  deterministicSeedPrefix?: string,
): void {
  if (dstStoryId === srcStoryId) return;
  const srcBlocksMap = getStoryBlocksMap(ydoc, srcStoryId);
  const dstBlocksMap = getStoryBlocksMap(ydoc, dstStoryId);
  if (!srcBlocksMap || !dstBlocksMap) return;

  const srcOrdered = listOrderedStoryBlocks(ydoc, srcStoryId);
  const nonEmptySrc = srcOrdered.filter(
    (b) => b.kind !== "para" || b.text.length > 0 || b.section !== undefined,
  );
  if (nonEmptySrc.length === 0) return;

  const dstOrderedBefore = listOrderedStoryBlocks(ydoc, dstStoryId);
  const removeInitialEmpty = isSingleEmptyParagraphStory(ydoc, dstStoryId);
  let lastOrder = removeInitialEmpty
    ? null
    : dstOrderedBefore.length > 0
      ? dstOrderedBefore[dstOrderedBefore.length - 1].order
      : null;

  for (let index = 0; index < nonEmptySrc.length; index++) {
    const blk = nonEmptySrc[index];
    const rawSrc = srcBlocksMap.get(blk.blockId);
    if (!(rawSrc instanceof Y.Map)) continue;
    const order = generateWordOrderKeyBetween(lastOrder, null);
    lastOrder = order;
    const clonedBlockId = deterministicSeedPrefix
      ? deterministicUuidFromSeed(
          `${deterministicSeedPrefix}:${dstStoryId}:${srcStoryId}:${blk.blockId}:${index}`,
        )
      : undefined;
    cloneRawBlockToStory(rawSrc, dstBlocksMap, order, clonedBlockId);
  }

  if (removeInitialEmpty && dstOrderedBefore[0]) {
    dstBlocksMap.delete(dstOrderedBefore[0].blockId);
  }

  // Clear source story blocks so moved nested tables do not keep dual ownership.
  for (const blk of srcOrdered) {
    srcBlocksMap.delete(blk.blockId);
  }
  const clearBlockId = deterministicSeedPrefix
    ? deterministicUuidFromSeed(
        `${deterministicSeedPrefix}:clear:${srcStoryId}`,
      )
    : undefined;
  writeParagraphBlockIntoStory(
    srcBlocksMap,
    generateWordOrderKeyBetween(null, null),
    clearBlockId,
  );
}

/**
 * Merge a rectangular range of cells (`endColId` + `vmerge` `"restart"`/`"continue"`),
 * widening over partially overlapped horizontal merges so rows stay aligned.
 */
export function mergeTableCells(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  range: WordDocCellRange,
  origin?: unknown,
): MergeTableCellsResult | null {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const stories = getWordDocStories(ydoc);
  if (!snapshot || !tableMap || !stories) return null;

  const rIdxA = snapshot.rows.findIndex((r) => r.rowId === range.startRowId);
  const rIdxB = snapshot.rows.findIndex((r) => r.rowId === range.endRowId);
  const cIdxA = snapshot.gridCols.findIndex(
    (c) => c.colId === range.startColId,
  );
  const cIdxB = snapshot.gridCols.findIndex((c) => c.colId === range.endColId);
  if (rIdxA === -1 || rIdxB === -1 || cIdxA === -1 || cIdxB === -1) return null;

  const r0 = Math.min(rIdxA, rIdxB);
  const r1 = Math.max(rIdxA, rIdxB);
  let lo = Math.min(cIdxA, cIdxB);
  let hi = Math.max(cIdxA, cIdxB);

  // Widen [lo..hi] to include any horizontally merged cell intersecting the rectangle.
  for (let pass = 0; pass <= snapshot.gridCols.length; pass++) {
    let nextLo = lo;
    let nextHi = hi;
    for (let r = r0; r <= r1; r++) {
      const rowCells = snapshot.cellsByRow.get(snapshot.rows[r].rowId) ?? [];
      for (const cell of rowCells) {
        if (cell.startColIndex <= nextHi && cell.endColIndex >= nextLo) {
          nextLo = Math.min(nextLo, cell.startColIndex);
          nextHi = Math.max(nextHi, cell.endColIndex);
        }
      }
    }
    if (nextLo === lo && nextHi === hi) break;
    lo = nextLo;
    hi = nextHi;
  }

  const colCount = snapshot.gridCols.length;
  const startColId = snapshot.gridCols[lo].colId;
  const endColId = snapshot.gridCols[hi].colId;
  const anchorRowId = snapshot.rows[r0].rowId;
  const anchorKey = makeTableCellKey(anchorRowId, startColId);
  const mergedWidth = computeSpanWidth(snapshot.gridCols, lo, hi);

  const rowsMap = tableMap.get("rows");
  const cellsMap = tableMap.get("cells");
  if (!(rowsMap instanceof Y.Map) || !(cellsMap instanceof Y.Map)) return null;

  const anchorCell =
    snapshot.cellsByRow
      .get(anchorRowId)
      ?.find((c) => c.startColIndex <= hi && c.endColIndex >= lo) ?? null;
  if (!anchorCell) return null;

  const anchorStoryId = anchorCell.storyId;
  const anchorVMerge: WordDocVMerge = r1 > r0 ? "restart" : "none";
  const removedCellKeys: string[] = [];
  const removedStoryIds: string[] = [];

  ydoc.transact(() => {
    for (let r = r0; r <= r1; r++) {
      const row = snapshot.rows[r];
      const { gridBefore, gridAfter, activeEnd } = getRowGridBounds(
        row,
        colCount,
      );
      const nextBefore = Math.min(gridBefore, lo);
      const nextAfter = Math.min(gridAfter, colCount - 1 - hi);
      const nextActiveEnd = Math.max(nextBefore, colCount - nextAfter);
      if (nextBefore !== gridBefore || nextAfter !== gridAfter) {
        const patch: WordDocRowPropsPatch = {
          ...(nextBefore !== gridBefore
            ? {
                gridBefore:
                  nextBefore === 0 ? (null as unknown as number) : nextBefore,
                ...(nextBefore === 0 ? { wBefore: null } : {}),
              }
            : {}),
          ...(nextAfter !== gridAfter
            ? {
                gridAfter:
                  nextAfter === 0 ? (null as unknown as number) : nextAfter,
                ...(nextAfter === 0 ? { wAfter: null } : {}),
              }
            : {}),
        };
        const nextRowProps = applyObjectPatch(
          row.props,
          normalizeRowPropsPatch(patch),
        ) as WordDocRowProps | undefined;
        writeRowEntry(
          rowsMap,
          row.rowId,
          row.order,
          nextRowProps,
          row.controls,
        );

        for (let c = nextBefore; c < gridBefore; c++) {
          if (c < lo || c > hi) {
            const col = snapshot.gridCols[c];
            const cellKey = makeTableCellKey(row.rowId, col.colId);
            const cellStoryId = makeCellStoryId();
            createCellStoryInTxn(stories, cellStoryId);
            writeCellEntry(cellsMap, cellKey, {
              rowId: row.rowId,
              startColId: col.colId,
              endColId: col.colId,
              vmerge: "none",
              storyId: cellStoryId,
              props: { width: col.width },
            });
          }
        }
        for (let c = activeEnd; c < nextActiveEnd; c++) {
          if (c < lo || c > hi) {
            const col = snapshot.gridCols[c];
            const cellKey = makeTableCellKey(row.rowId, col.colId);
            const cellStoryId = makeCellStoryId();
            createCellStoryInTxn(stories, cellStoryId);
            writeCellEntry(cellsMap, cellKey, {
              rowId: row.rowId,
              startColId: col.colId,
              endColId: col.colId,
              vmerge: "none",
              storyId: cellStoryId,
              props: { width: col.width },
            });
          }
        }
      }

      const rowCells = (snapshot.cellsByRow.get(row.rowId) ?? []).filter(
        (c) => c.startColIndex <= hi && c.endColIndex >= lo,
      );
      const rowVMerge: WordDocVMerge =
        r1 === r0 ? "none" : r === r0 ? "restart" : "continue";
      const rowAnchorKey = makeTableCellKey(row.rowId, startColId);

      if (rowCells.length === 0) {
        const rowStoryId = makeCellStoryId();
        createCellStoryInTxn(stories, rowStoryId);
        writeCellEntry(cellsMap, rowAnchorKey, {
          rowId: row.rowId,
          startColId,
          endColId,
          vmerge: rowVMerge,
          storyId: rowStoryId,
          props: { width: mergedWidth },
        });
        continue;
      }

      const firstInRow = rowCells[0];

      for (const c of rowCells) {
        if (c.storyId !== anchorStoryId) {
          appendStoryContent(ydoc, anchorStoryId, c.storyId);
        }
      }

      for (let i = 1; i < rowCells.length; i++) {
        removedCellKeys.push(rowCells[i].key);
        if (rowCells[i].storyId !== anchorStoryId) {
          removedStoryIds.push(rowCells[i].storyId);
        }
        cellsMap.delete(rowCells[i].key);
      }

      const rowStoryId =
        r === r0
          ? anchorStoryId
          : firstInRow.storyId === anchorStoryId
            ? makeCellStoryId()
            : firstInRow.storyId;
      if (r > r0) {
        createCellStoryInTxn(stories, rowStoryId);
      }

      const nextProps =
        firstInRow.props?.width !== undefined
          ? (applyObjectPatch(firstInRow.props, { width: mergedWidth }) as
              WordDocCellProps | undefined)
          : firstInRow.props;

      if (firstInRow.key !== rowAnchorKey) {
        removedCellKeys.push(firstInRow.key);
        cellsMap.delete(firstInRow.key);
        writeCellEntry(cellsMap, rowAnchorKey, {
          rowId: row.rowId,
          startColId,
          endColId,
          vmerge: rowVMerge,
          storyId: rowStoryId,
          ...(nextProps ? { props: nextProps } : {}),
          ...(firstInRow.controls ? { controls: firstInRow.controls } : {}),
        });
      } else {
        setCellField(cellsMap, rowAnchorKey, "endColId", endColId);
        setCellField(cellsMap, rowAnchorKey, "vmerge", rowVMerge);
        setCellField(cellsMap, rowAnchorKey, "storyId", rowStoryId);
        if (nextProps) {
          setCellField(cellsMap, rowAnchorKey, "props", nextProps);
        }
      }
    }

    // Detach or promote any `vmerge: "continue"` cells immediately below `r1`.
    if (r1 + 1 < snapshot.rows.length) {
      const belowCells =
        snapshot.cellsByRow.get(snapshot.rows[r1 + 1].rowId) ?? [];
      for (const below of belowCells) {
        if (
          below.endColIndex >= lo &&
          below.startColIndex <= hi &&
          below.vmerge === "continue"
        ) {
          const further =
            r1 + 2 < snapshot.rows.length
              ? snapshot.grid[r1 + 2]?.[below.startColIndex]
              : null;
          const nextVMerge: WordDocVMerge =
            further &&
            further.startColIndex === below.startColIndex &&
            further.endColIndex === below.endColIndex &&
            further.vmerge === "continue"
              ? "restart"
              : "none";
          setCellField(cellsMap, below.key, "vmerge", nextVMerge);
        }
      }
    }

    ensureCellStoryTrailingParagraphInTxn(ydoc, stories, anchorStoryId);
    pruneUnreferencedCellStories(ydoc, removedStoryIds);
  }, resolvedOrigin);

  return {
    anchorKey,
    rowId: anchorRowId,
    startColId,
    endColId,
    vmerge: anchorVMerge,
    storyId: anchorStoryId,
    removedCellKeys,
  };
}

/**
 * Split cell `(rowId, startColId)` into `cols × rows` sub-cells, refining `gridCols`
 * when existing grid lines do not divide the cell equally and widening cells in
 * other rows via `endColId` so columns never shift.
 */
export function splitTableCell(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  startColId: string,
  options: SplitTableCellOptions = {},
): SplitTableCellResult | null {
  const { ydoc, origin } = resolveWriteContext(target, options.origin);
  let snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const stories = getWordDocStories(ydoc);
  if (!snapshot || !tableMap || !stories) return null;

  const gridColsMap = tableMap.get("gridCols");
  const rowsMap = tableMap.get("rows");
  const cellsMap = tableMap.get("cells");
  if (
    !(gridColsMap instanceof Y.Map) ||
    !(rowsMap instanceof Y.Map) ||
    !(cellsMap instanceof Y.Map)
  ) {
    return null;
  }

  const rowIdx = snapshot.rows.findIndex((r) => r.rowId === rowId);
  const colIdx = snapshot.gridCols.findIndex((c) => c.colId === startColId);
  if (rowIdx === -1 || colIdx === -1) return null;

  const extent = resolveVerticalMergeExtent(snapshot, rowIdx, colIdx);
  if (!extent) return null;

  const targetCols = clampInt(options.cols ?? 2, 1, WORD_DOC_MAX_TABLE_COLS);
  const targetRows = clampInt(options.rows ?? 1, 1, WORD_DOC_MAX_TABLE_ROWS);
  const { topRowIndex, rowCount } = extent;
  const anchorCell = snapshot.grid[topRowIndex]?.[colIdx];
  if (!anchorCell) return null;

  if (
    (rowCount > 1 && targetRows > 1 && rowCount % targetRows !== 0) ||
    (rowCount === 1 &&
      targetRows > 1 &&
      snapshot.rows.length + targetRows - 1 > WORD_DOC_MAX_TABLE_ROWS)
  ) {
    return null;
  }

  const createdColIds: string[] = [];
  const createdRowIds: string[] = [];
  const resultCellKeys: string[] = [];
  let resultSpans: number[] = [];

  ydoc.transact(() => {
    const height = rowCount > 1 ? rowCount : targetRows;

    // 1. Vertical split / row insertion if targetRows > 1
    if (rowCount > 1 && targetRows > 1) {
      const q = rowCount / targetRows;
      for (let i = 0; i < rowCount; i++) {
        const cell =
          snapshot!.grid[topRowIndex + i]?.[anchorCell.startColIndex];
        if (!cell) continue;
        const vmerge: WordDocVMerge =
          q === 1 ? "none" : i % q === 0 ? "restart" : "continue";
        setCellField(cellsMap, cell.key, "vmerge", vmerge);
      }
    } else if (rowCount === 1 && targetRows > 1) {
      const topRow = snapshot!.rows[topRowIndex];
      const nextRowOrder =
        topRowIndex + 1 < snapshot!.rows.length
          ? snapshot!.rows[topRowIndex + 1].order
          : null;
      const topRowCells = snapshot!.cellsByRow.get(topRow.rowId) ?? [];

      let prevOrder = topRow.order;
      for (let r = 1; r < targetRows; r++) {
        const newRowId = createWordDocId();
        const newOrder = generateWordOrderKeyBetween(prevOrder, nextRowOrder);
        prevOrder = newOrder;
        createdRowIds.push(newRowId);

        const newRowProps = applyObjectPatch(topRow.props, {
          header: false,
          del: null,
        }) as WordDocRowProps | undefined;
        writeRowEntry(rowsMap, newRowId, newOrder, newRowProps);

        for (const srcCell of topRowCells) {
          const isTarget = srcCell.key === anchorCell.key;
          if (!isTarget && r === 1 && srcCell.vmerge === "none") {
            setCellField(cellsMap, srcCell.key, "vmerge", "restart");
          }
          const newVMerge: WordDocVMerge = isTarget ? "none" : "continue";
          const newKey = makeTableCellKey(newRowId, srcCell.startColId);
          const newStoryId = makeCellStoryId();
          createCellStoryInTxn(stories, newStoryId);
          writeCellEntry(cellsMap, newKey, {
            rowId: newRowId,
            startColId: srcCell.startColId,
            endColId: srcCell.endColId,
            vmerge: newVMerge,
            storyId: newStoryId,
            ...(srcCell.props ? { props: structuredClone(srcCell.props) } : {}),
          });
        }
      }
      if (anchorCell.vmerge !== "none") {
        setCellField(cellsMap, anchorCell.key, "vmerge", "none");
      }
    }

    snapshot = readTableSnapshot(ydoc, storyId, blockId)!;

    // 2. Horizontal split & `gridCols` refinement if targetCols > 1
    if (targetCols > 1) {
      let cols = [...snapshot.gridCols];
      const g = anchorCell.startColIndex;
      let end = anchorCell.endColIndex + 1;

      const total = computeSpanWidth(cols, g, end - 1);
      const splitLines: number[] = [];

      for (let k = 1; k < targetCols; k++) {
        const x = (total * k) / targetCols;
        let acc = 0;
        let hit: { index: number; split?: [number, number] } | null = null;

        for (let j = g; j < end; j++) {
          const w = cols[j].width;
          if (j > g && Math.abs(x - acc) <= GRID_SPLIT_EPS) {
            hit = { index: j };
            break;
          }
          if (x < acc + w - GRID_SPLIT_EPS) {
            if (x > acc + GRID_SPLIT_EPS) {
              hit = { index: j, split: [x - acc, w - (x - acc)] };
            }
            break;
          }
          acc += w;
        }

        if (hit && !hit.split) {
          splitLines.push(hit.index);
        } else if (hit?.split && cols.length < WORD_DOC_MAX_TABLE_COLS) {
          const [leftW, rightW] = hit.split;
          const j = hit.index;
          const splitCol = cols[j];
          const nextColOrder = j + 1 < cols.length ? cols[j + 1].order : null;
          const newColId = createWordDocId();
          const newColOrder = generateWordOrderKeyBetween(
            splitCol.order,
            nextColOrder,
          );

          writeColEntry(gridColsMap, splitCol.colId, splitCol.order, leftW);
          writeColEntry(gridColsMap, newColId, newColOrder, rightW);
          createdColIds.push(newColId);

          // Widen any cell in any row whose `endColId === splitCol.colId` so
          // other rows stay aligned over both halves of the refined grid column.
          const currentSnapshot = readTableSnapshot(ydoc, storyId, blockId)!;
          for (const row of currentSnapshot.rows) {
            const { gridBefore, gridAfter, activeEnd } = getRowGridBounds(
              row,
              cols.length,
            );
            if (j < gridBefore) {
              const nextProps = applyObjectPatch(row.props, {
                gridBefore: gridBefore + 1,
              }) as WordDocRowProps | undefined;
              writeRowEntry(
                rowsMap,
                row.rowId,
                row.order,
                nextProps,
                row.controls,
              );
              continue;
            }
            if (j >= activeEnd && gridAfter > 0) {
              const nextProps = applyObjectPatch(row.props, {
                gridAfter: gridAfter + 1,
              }) as WordDocRowProps | undefined;
              writeRowEntry(
                rowsMap,
                row.rowId,
                row.order,
                nextProps,
                row.controls,
              );
              continue;
            }

            const rowCells = currentSnapshot.cellsByRow.get(row.rowId) ?? [];
            for (const c of rowCells) {
              if (c.endColId === splitCol.colId) {
                setCellField(cellsMap, c.key, "endColId", newColId);
              }
            }
          }

          cols = readGridCols(tableMap);
          end += 1;
          splitLines.push(j + 1);
        }
      }

      const uniqueLines = [...new Set(splitLines)].sort((a, b) => a - b);
      const parts: Array<[number, number]> = [];
      let cur = g;
      for (const line of [...uniqueLines, end]) {
        if (line > cur) {
          parts.push([cur, line]);
          cur = line;
        }
      }
      if (parts.length === 0) {
        parts.push([g, end]);
      }
      resultSpans = parts.map(([a, b]) => b - a);

      const postColsSnapshot = readTableSnapshot(ydoc, storyId, blockId)!;
      for (let rOffset = 0; rOffset < height; rOffset++) {
        const rr = topRowIndex + rOffset;
        const targetRow = postColsSnapshot.rows[rr];
        if (!targetRow) continue;
        const existingCell = postColsSnapshot.grid[rr]?.[g];
        if (!existingCell || existingCell.startColIndex !== g) continue;

        for (let k = 0; k < parts.length; k++) {
          const [a, b] = parts[k];
          const pStartColId = cols[a].colId;
          const pEndColId = cols[b - 1].colId;
          const pWidth = computeSpanWidth(cols, a, b - 1);
          const pKey = makeTableCellKey(targetRow.rowId, pStartColId);
          resultCellKeys.push(pKey);

          const baseProps = applyObjectPatch(existingCell.props, {
            width: pWidth,
          }) as WordDocCellProps | undefined;

          if (k === 0) {
            setCellField(cellsMap, existingCell.key, "endColId", pEndColId);
            if (baseProps) {
              setCellField(cellsMap, existingCell.key, "props", baseProps);
            }
          } else {
            const newStoryId = makeCellStoryId();
            createCellStoryInTxn(stories, newStoryId);
            writeCellEntry(cellsMap, pKey, {
              rowId: targetRow.rowId,
              startColId: pStartColId,
              endColId: pEndColId,
              vmerge: existingCell.vmerge,
              storyId: newStoryId,
              ...(baseProps ? { props: baseProps } : {}),
            });
          }
        }
      }
    } else {
      resultSpans = [anchorCell.colSpan];
      for (let rOffset = 0; rOffset < height; rOffset++) {
        const rr = topRowIndex + rOffset;
        const targetRow = snapshot.rows[rr];
        if (!targetRow) continue;
        resultCellKeys.push(
          makeTableCellKey(targetRow.rowId, anchorCell.startColId),
        );
      }
    }
  }, origin);

  return {
    createdColIds,
    createdRowIds,
    cellKeys: resultCellKeys,
    spans: resultSpans,
  };
}

export function setTableProps(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  patch: Partial<WordDocTableProps> | Record<string, unknown>,
  origin?: unknown,
): void {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  if (isWordDocSession(target) && target.isTrackingChanges()) {
    trackedFormatTableProps(
      ydoc,
      storyId,
      blockId,
      normalizeTablePropsPatch(patch),
      target.getRevisionActor(),
      { origin: resolvedOrigin, trackChanges: true },
    );
    return;
  }
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  if (!tableMap) {
    throw new Error(`Table not found: ${storyId}/${blockId}`);
  }
  ydoc.transact(() => {
    const current = toPlainObject(tableMap.get("props"));
    const next = applyObjectPatch(current, normalizeTablePropsPatch(patch));
    if (next) {
      tableMap.set("props", next);
    } else {
      tableMap.delete("props");
    }
  }, resolvedOrigin);
}

export function setTableBorders(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  borders: WordDocBordersInput | null,
  origin?: unknown,
): void {
  setTableProps(target, storyId, blockId, { borders }, origin);
}

export function setTableShading(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  shading: WordDocRgb | null,
  origin?: unknown,
): void {
  setTableProps(target, storyId, blockId, { shading }, origin);
}

export function setTableCellMargins(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  cellMargins: WordDocCellMargins | null,
  origin?: unknown,
): void {
  setTableProps(target, storyId, blockId, { cellMargins }, origin);
}

export function setRowProps(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  patch: WordDocRowPropsPatch,
  origin?: unknown,
): void {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  if (isWordDocSession(target) && target.isTrackingChanges()) {
    trackedFormatRowProps(
      ydoc,
      storyId,
      blockId,
      rowId,
      normalizeRowPropsPatch(patch),
      target.getRevisionActor(),
      { origin: resolvedOrigin, trackChanges: true },
    );
    return;
  }
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const rowsMap = tableMap?.get("rows");
  if (!(rowsMap instanceof Y.Map) || !rowsMap.has(rowId)) {
    throw new Error(`Table row not found: ${storyId}/${blockId}/${rowId}`);
  }

  ydoc.transact(() => {
    const rawRow = rowsMap.get(rowId) as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const order = readMapField(rawRow, "order");
    if (typeof order !== "string") return;
    const currentProps = toPlainObject(readMapField(rawRow, "props"));
    const controls = toPlainObject(readMapField(rawRow, "controls"));
    const nextProps = applyObjectPatch(
      currentProps,
      normalizeRowPropsPatch(patch),
    ) as WordDocRowProps | undefined;
    writeRowEntry(rowsMap, rowId, order, nextProps, controls);
  }, resolvedOrigin);
}

export function setRowHeader(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  tblHeader: boolean,
  origin?: unknown,
): void {
  setRowProps(target, storyId, blockId, rowId, { header: tblHeader }, origin);
}

export function setRowCantSplit(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  cantSplit: boolean,
  origin?: unknown,
): void {
  setRowProps(target, storyId, blockId, rowId, { cantSplit }, origin);
}

/**
 * Configure ragged leading columns (`w:gridBefore` / `w:wBefore`) on a row,
 * pruning/creating cells cleanly so the row stays consistent with `gridCols`.
 */
export function setRowGridBefore(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  gridBefore: number,
  wBefore?: number | null,
  origin?: unknown,
): void {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const stories = getWordDocStories(ydoc);
  if (!snapshot || !tableMap || !stories) {
    throw new Error(`Table not found: ${storyId}/${blockId}`);
  }
  const row = snapshot.rows.find((r) => r.rowId === rowId);
  if (!row) {
    throw new Error(`Table row not found: ${storyId}/${blockId}/${rowId}`);
  }

  const rowsMap = tableMap.get("rows") as Y.Map<unknown>;
  const cellsMap = tableMap.get("cells") as Y.Map<unknown>;
  const numCols = snapshot.gridCols.length;
  const currentAfter = clampInt(row.props?.gridAfter ?? 0, 0, numCols);
  const maxBefore = Math.max(0, numCols - currentAfter - 1);
  const nextBefore = clampInt(gridBefore, 0, maxBefore);
  const activeEnd = Math.max(nextBefore, numCols - currentAfter);

  ydoc.transact(() => {
    const patch: WordDocRowPropsPatch = {
      gridBefore: nextBefore === 0 ? (null as unknown as number) : nextBefore,
      ...(wBefore !== undefined ? { wBefore } : {}),
    };
    const nextProps = applyObjectPatch(
      row.props,
      normalizeRowPropsPatch(patch),
    ) as WordDocRowProps | undefined;
    writeRowEntry(rowsMap, rowId, row.order, nextProps, row.controls);

    const removedStories: string[] = [];
    const rowCells = snapshot.cellsByRow.get(rowId) ?? [];
    for (const c of rowCells) {
      if (c.endColIndex < nextBefore) {
        removedStories.push(c.storyId);
        cellsMap.delete(c.key);
      } else if (c.startColIndex < nextBefore) {
        const newStartColId = snapshot.gridCols[nextBefore].colId;
        const newKey = makeTableCellKey(rowId, newStartColId);
        cellsMap.delete(c.key);
        writeCellEntry(cellsMap, newKey, {
          rowId,
          startColId: newStartColId,
          endColId: c.endColId,
          vmerge: c.vmerge,
          storyId: c.storyId,
          ...(c.props ? { props: c.props } : {}),
          ...(c.controls ? { controls: c.controls } : {}),
        });
      }
    }

    const postCells = rowCells.filter((c) => c.endColIndex >= nextBefore);
    const covered = new Set<number>();
    for (const c of postCells) {
      for (
        let i = Math.max(nextBefore, c.startColIndex);
        i <= c.endColIndex;
        i++
      ) {
        covered.add(i);
      }
    }
    for (let i = nextBefore; i < activeEnd; i++) {
      if (!covered.has(i)) {
        const col = snapshot.gridCols[i];
        const cellKey = makeTableCellKey(rowId, col.colId);
        const cellStoryId = makeCellStoryId();
        createCellStoryInTxn(stories, cellStoryId);
        writeCellEntry(cellsMap, cellKey, {
          rowId,
          startColId: col.colId,
          endColId: col.colId,
          vmerge: "none",
          storyId: cellStoryId,
          props: { width: col.width },
        });
      }
    }

    repairBrokenVMergeChainsInTxn(tableMap, cellsMap);
    pruneUnreferencedCellStories(ydoc, removedStories);
  }, resolvedOrigin);
}

/**
 * Configure ragged trailing columns (`w:gridAfter` / `w:wAfter`) on a row,
 * pruning/creating cells cleanly so the row stays consistent with `gridCols`.
 */
export function setRowGridAfter(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  gridAfter: number,
  wAfter?: number | null,
  origin?: unknown,
): void {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const stories = getWordDocStories(ydoc);
  if (!snapshot || !tableMap || !stories) {
    throw new Error(`Table not found: ${storyId}/${blockId}`);
  }
  const row = snapshot.rows.find((r) => r.rowId === rowId);
  if (!row) {
    throw new Error(`Table row not found: ${storyId}/${blockId}/${rowId}`);
  }

  const rowsMap = tableMap.get("rows") as Y.Map<unknown>;
  const cellsMap = tableMap.get("cells") as Y.Map<unknown>;
  const numCols = snapshot.gridCols.length;
  const currentBefore = clampInt(row.props?.gridBefore ?? 0, 0, numCols);
  const maxAfter = Math.max(0, numCols - currentBefore - 1);
  const nextAfter = clampInt(gridAfter, 0, maxAfter);
  const activeEnd = Math.max(currentBefore, numCols - nextAfter);

  ydoc.transact(() => {
    const patch: WordDocRowPropsPatch = {
      gridAfter: nextAfter === 0 ? (null as unknown as number) : nextAfter,
      ...(wAfter !== undefined ? { wAfter } : {}),
    };
    const nextProps = applyObjectPatch(
      row.props,
      normalizeRowPropsPatch(patch),
    ) as WordDocRowProps | undefined;
    writeRowEntry(rowsMap, rowId, row.order, nextProps, row.controls);

    const removedStories: string[] = [];
    const rowCells = snapshot.cellsByRow.get(rowId) ?? [];
    for (const c of rowCells) {
      if (c.startColIndex >= activeEnd) {
        removedStories.push(c.storyId);
        cellsMap.delete(c.key);
      } else if (c.endColIndex >= activeEnd) {
        const newEndColId = snapshot.gridCols[activeEnd - 1].colId;
        setCellField(cellsMap, c.key, "endColId", newEndColId);
      }
    }

    const postCells = rowCells.filter((c) => c.startColIndex < activeEnd);
    const covered = new Set<number>();
    for (const c of postCells) {
      for (
        let i = c.startColIndex;
        i <= Math.min(activeEnd - 1, c.endColIndex);
        i++
      ) {
        covered.add(i);
      }
    }
    for (let i = currentBefore; i < activeEnd; i++) {
      if (!covered.has(i)) {
        const col = snapshot.gridCols[i];
        const cellKey = makeTableCellKey(rowId, col.colId);
        const cellStoryId = makeCellStoryId();
        createCellStoryInTxn(stories, cellStoryId);
        writeCellEntry(cellsMap, cellKey, {
          rowId,
          startColId: col.colId,
          endColId: col.colId,
          vmerge: "none",
          storyId: cellStoryId,
          props: { width: col.width },
        });
      }
    }

    repairBrokenVMergeChainsInTxn(tableMap, cellsMap);
    pruneUnreferencedCellStories(ydoc, removedStories);
  }, resolvedOrigin);
}

export function setCellProps(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  startColId: string,
  patch: Partial<WordDocCellProps> | Record<string, unknown>,
  origin?: unknown,
): void {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const key = makeTableCellKey(rowId, startColId);
  if (isWordDocSession(target) && target.isTrackingChanges()) {
    trackedFormatCellProps(
      ydoc,
      storyId,
      blockId,
      key,
      normalizeCellPropsPatch(patch),
      target.getRevisionActor(),
      { origin: resolvedOrigin, trackChanges: true },
    );
    return;
  }
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const cellsMap = tableMap?.get("cells");
  if (!(cellsMap instanceof Y.Map) || !cellsMap.has(key)) {
    throw new Error(`Table cell not found: ${storyId}/${blockId}/${key}`);
  }
  ydoc.transact(() => {
    const rawCell = cellsMap.get(key) as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const current = toPlainObject(readMapField(rawCell, "props"));
    const next = applyObjectPatch(current, normalizeCellPropsPatch(patch));
    setCellField(cellsMap, key, "props", next ?? null);
  }, resolvedOrigin);
}

export function setCellBorders(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  startColId: string,
  borders: WordDocBordersInput | null,
  origin?: unknown,
): void {
  setCellProps(
    target,
    storyId,
    blockId,
    rowId,
    startColId,
    { borders },
    origin,
  );
}

export function setCellShading(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  startColId: string,
  shading: WordDocRgb | null,
  origin?: unknown,
): void {
  setCellProps(
    target,
    storyId,
    blockId,
    rowId,
    startColId,
    { shading },
    origin,
  );
}

export function setCellMargins(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  rowId: string,
  startColId: string,
  margins: WordDocCellMargins | null,
  partialMargins?: WordDocPartialCellMargins | null,
  origin?: unknown,
): void {
  const patch: Record<string, unknown> = { margins };
  if (partialMargins !== undefined) {
    patch.partialMargins = partialMargins;
  }
  setCellProps(target, storyId, blockId, rowId, startColId, patch, origin);
}

export function setColumnWidth(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  colId: string,
  width: number,
  origin?: unknown,
): void {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const snapshot = readTableSnapshot(ydoc, storyId, blockId);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  if (!snapshot || !tableMap) {
    throw new Error(`Table not found: ${storyId}/${blockId}`);
  }
  const col = snapshot.gridCols.find((c) => c.colId === colId);
  if (!col) {
    throw new Error(`Table column not found: ${storyId}/${blockId}/${colId}`);
  }

  const gridColsMap = tableMap.get("gridCols") as Y.Map<unknown>;
  const cellsMap = tableMap.get("cells") as Y.Map<unknown>;
  const safeWidth = Math.max(
    MIN_COL_WIDTH,
    sanitizeFinitePositive(width, col.width),
  );

  ydoc.transact(() => {
    writeColEntry(gridColsMap, col.colId, col.order, safeWidth);
    const updatedCols = readGridCols(tableMap);
    for (const cell of snapshot.cellsByKey.values()) {
      if (cell.props?.width !== undefined && cell.props.width !== null) {
        const w = computeSpanWidth(
          updatedCols,
          cell.startColIndex,
          cell.endColIndex,
        );
        const nextProps = applyObjectPatch(cell.props, { width: w });
        setCellField(cellsMap, cell.key, "props", nextProps ?? null);
      }
    }
  }, resolvedOrigin);
}

/**
 * Deterministically reconcile any CRDT table anomalies after concurrent peer
 * edits (orphan cells referencing deleted rows/columns, mismatched cell keys,
 * overlapping horizontal spans, uncovered grid slots outside `gridBefore`/
 * `gridAfter`, broken `vmerge: "continue"` chains, or missing cell stories /
 * trailing paragraphs).
 *
 * Uses deterministic `cell:<uuid>` story IDs derived from `(blockId, rowId, colId)`
 * so independent reconciliation on two peers converges without orphan stories,
 * and performs zero Yjs writes when the table is already clean.
 */
export function reconcileTableGrid(
  target: WordDocTableTarget,
  storyId: string,
  blockId: string,
  origin?: unknown,
): ReconcileTableGridResult {
  const { ydoc, origin: resolvedOrigin } = resolveWriteContext(target, origin);
  const tableMap = getTableBlockMap(ydoc, storyId, blockId);
  const stories = getWordDocStories(ydoc);
  if (!tableMap || !stories) return { repaired: false };

  const gridColsMap = tableMap.get("gridCols");
  const rowsMap = tableMap.get("rows");
  const cellsMap = tableMap.get("cells");
  if (
    !(gridColsMap instanceof Y.Map) ||
    !(rowsMap instanceof Y.Map) ||
    !(cellsMap instanceof Y.Map)
  ) {
    return { repaired: false };
  }

  const cols = readGridCols(tableMap);
  const rows = readTableRows(tableMap);
  if (cols.length === 0 || rows.length === 0) {
    return { repaired: false };
  }

  const colIndexById = new Map<string, number>();
  cols.forEach((c, idx) => colIndexById.set(c.colId, idx));
  const rowIndexById = new Map<string, number>();
  rows.forEach((r, idx) => rowIndexById.set(r.rowId, idx));

  let repaired = false;

  const compareStr = (a: string, b: string) => (a === b ? 0 : a < b ? -1 : 1);

  const checkOrRepair = () => {
    const removedStories: string[] = [];
    const rowBoundsById = new Map<
      string,
      { gridBefore: number; gridAfter: number; activeEnd: number }
    >();
    for (const row of rows) {
      let { gridBefore, gridAfter, activeEnd } = getRowGridBounds(
        row,
        cols.length,
      );
      if (gridBefore >= activeEnd) {
        repaired = true;
        gridBefore = Math.min(gridBefore, cols.length - 1);
        gridAfter = Math.max(
          0,
          Math.min(gridAfter, cols.length - 1 - gridBefore),
        );
        activeEnd = cols.length - gridAfter;
        const nextProps = applyObjectPatch(row.props, {
          gridBefore: gridBefore === 0 ? null : gridBefore,
          gridAfter: gridAfter === 0 ? null : gridAfter,
        }) as WordDocRowProps | undefined;
        writeRowEntry(rowsMap, row.rowId, row.order, nextProps, row.controls);
      }
      rowBoundsById.set(row.rowId, { gridBefore, gridAfter, activeEnd });
    }

    const candidateKeys: Array<{
      existingKey: string;
      canonicalKey: string;
      startIdx: number;
      endIdx: number;
      startColId: string;
      endColId: string;
      rec: NonNullable<ReturnType<typeof readRawCellRecord>>;
    }> = [];

    cellsMap.forEach((rawCell, existingKey) => {
      const rec = readRawCellRecord(rawCell);
      if (!rec) {
        repaired = true;
        cellsMap.delete(existingKey);
        return;
      }
      if (!rowIndexById.has(rec.rowId)) {
        repaired = true;
        removedStories.push(rec.storyId);
        cellsMap.delete(existingKey);
        return;
      }
      const hasStart = colIndexById.has(rec.startColId);
      const hasEnd = colIndexById.has(rec.endColId);
      if (!hasStart && !hasEnd) {
        repaired = true;
        removedStories.push(rec.storyId);
        cellsMap.delete(existingKey);
        return;
      }

      let startIdx = colIndexById.get(rec.startColId);
      let endIdx = colIndexById.get(rec.endColId);
      if (startIdx === undefined && endIdx !== undefined) {
        startIdx = endIdx;
      } else if (startIdx !== undefined && endIdx === undefined) {
        endIdx = startIdx;
      }
      if (startIdx === undefined || endIdx === undefined) return;
      if (startIdx > endIdx) {
        const tmp = startIdx;
        startIdx = endIdx;
        endIdx = tmp;
      }

      const bounds = rowBoundsById.get(rec.rowId)!;
      if (endIdx < bounds.gridBefore || startIdx >= bounds.activeEnd) {
        repaired = true;
        removedStories.push(rec.storyId);
        cellsMap.delete(existingKey);
        return;
      }
      startIdx = Math.max(startIdx, bounds.gridBefore);
      endIdx = Math.min(endIdx, bounds.activeEnd - 1);

      const startColId = cols[startIdx].colId;
      const endColId = cols[endIdx].colId;
      const canonicalKey = makeTableCellKey(rec.rowId, startColId);
      candidateKeys.push({
        existingKey,
        canonicalKey,
        startIdx,
        endIdx,
        startColId,
        endColId,
        rec,
      });
    });

    candidateKeys.sort(
      (a, b) =>
        compareStr(a.canonicalKey, b.canonicalKey) ||
        compareStr(a.existingKey, b.existingKey),
    );

    type ReconcileRowCell = {
      key: string;
      startIdx: number;
      endIdx: number;
      vmerge: WordDocVMerge;
      storyId: string;
      props?: WordDocCellProps;
      controls?: Record<string, unknown>;
    };
    const byRow = new Map<string, ReconcileRowCell[]>();
    const winnerByCanonicalKey = new Map<string, ReconcileRowCell>();

    for (const item of candidateKeys) {
      const {
        existingKey,
        canonicalKey,
        startIdx,
        endIdx,
        startColId,
        endColId,
        rec,
      } = item;
      const winner = winnerByCanonicalKey.get(canonicalKey);
      if (winner) {
        repaired = true;
        if (existingKey !== canonicalKey) {
          cellsMap.delete(existingKey);
        }
        if (rec.storyId !== winner.storyId) {
          appendStoryContent(
            ydoc,
            winner.storyId,
            rec.storyId,
            `reconcile:${blockId}:${rec.rowId}:${startColId}`,
          );
          removedStories.push(rec.storyId);
        }
        continue;
      }

      if (
        existingKey !== canonicalKey ||
        rec.startColId !== startColId ||
        rec.endColId !== endColId
      ) {
        repaired = true;
        if (existingKey !== canonicalKey) {
          cellsMap.delete(existingKey);
        }
        writeCellEntry(cellsMap, canonicalKey, {
          rowId: rec.rowId,
          startColId,
          endColId,
          vmerge: rec.vmerge,
          storyId: rec.storyId,
          ...(rec.props ? { props: rec.props } : {}),
          ...(rec.controls ? { controls: rec.controls } : {}),
        });
      }

      const entry: ReconcileRowCell = {
        key: canonicalKey,
        startIdx,
        endIdx,
        vmerge: rec.vmerge,
        storyId: rec.storyId,
        ...(rec.props ? { props: rec.props } : {}),
        ...(rec.controls ? { controls: rec.controls } : {}),
      };
      winnerByCanonicalKey.set(canonicalKey, entry);
      const list = byRow.get(rec.rowId) ?? [];
      list.push(entry);
      byRow.set(rec.rowId, list);
    }

    const resolvedGrid: Array<
      Array<{
        key: string;
        startIdx: number;
        endIdx: number;
        vmerge: WordDocVMerge;
      } | null>
    > = [];

    for (let rIdx = 0; rIdx < rows.length; rIdx++) {
      const row = rows[rIdx];
      const { gridBefore, activeEnd } = rowBoundsById.get(row.rowId)!;
      const rowList = byRow.get(row.rowId) ?? [];
      rowList.sort((a, b) =>
        a.startIdx !== b.startIdx
          ? a.startIdx - b.startIdx
          : a.endIdx !== b.endIdx
            ? a.endIdx - b.endIdx
            : compareStr(a.key, b.key),
      );

      const cleanRowList: typeof rowList = [];
      for (const cell of rowList) {
        const prev = cleanRowList[cleanRowList.length - 1];
        if (prev && cell.startIdx <= prev.endIdx) {
          if (
            cell.startIdx > prev.startIdx &&
            cell.endIdx <= prev.endIdx &&
            isSingleEmptyParagraphStory(ydoc, cell.storyId)
          ) {
            // An empty cell created concurrently inside a merged span is absorbed
            // so the horizontal merge commutes with sequential insertColumn.
            repaired = true;
            removedStories.push(cell.storyId);
            cellsMap.delete(cell.key);
          } else if (cell.startIdx > prev.startIdx) {
            const newEndIdx = cell.startIdx - 1;
            prev.endIdx = newEndIdx;
            repaired = true;
            setCellField(cellsMap, prev.key, "endColId", cols[newEndIdx].colId);
            cleanRowList.push(cell);
          } else {
            repaired = true;
            if (cell.storyId !== prev.storyId) {
              appendStoryContent(
                ydoc,
                prev.storyId,
                cell.storyId,
                `reconcile:${blockId}:${row.rowId}:${cols[cell.startIdx].colId}`,
              );
              removedStories.push(cell.storyId);
            }
            if (cell.key !== prev.key) {
              cellsMap.delete(cell.key);
            }
          }
        } else {
          cleanRowList.push(cell);
        }
      }

      const covered = new Set<number>();
      for (const c of cleanRowList) {
        for (let i = c.startIdx; i <= c.endIdx; i++) {
          covered.add(i);
        }
      }
      for (let c = gridBefore; c < activeEnd; c++) {
        if (!covered.has(c)) {
          repaired = true;
          const col = cols[c];
          const gapKey = makeTableCellKey(row.rowId, col.colId);
          const gapSeed = `reconcile:${blockId}:${row.rowId}:${col.colId}`;
          const gapStoryId = makeCellStoryId(gapSeed);
          const gapBlockId = deterministicUuidFromSeed(`${gapSeed}:init`);
          createCellStoryInTxn(stories, gapStoryId, gapBlockId);
          writeCellEntry(cellsMap, gapKey, {
            rowId: row.rowId,
            startColId: col.colId,
            endColId: col.colId,
            vmerge: "none",
            storyId: gapStoryId,
            props: { width: col.width },
          });
          cleanRowList.push({
            key: gapKey,
            startIdx: c,
            endIdx: c,
            vmerge: "none",
            storyId: gapStoryId,
            props: { width: col.width },
          });
        }
      }

      const rowSlots: Array<{
        key: string;
        startIdx: number;
        endIdx: number;
        vmerge: WordDocVMerge;
      } | null> = Array.from(
        { length: cols.length },
        (): {
          key: string;
          startIdx: number;
          endIdx: number;
          vmerge: WordDocVMerge;
        } | null => null,
      );

      for (const cell of cleanRowList) {
        if (
          ensureCellStoryTrailingParagraphInTxn(
            ydoc,
            stories,
            cell.storyId,
            `reconcile:${blockId}:${row.rowId}:${cols[cell.startIdx].colId}`,
          )
        ) {
          repaired = true;
        }
        for (let i = cell.startIdx; i <= cell.endIdx; i++) {
          rowSlots[i] = {
            key: cell.key,
            startIdx: cell.startIdx,
            endIdx: cell.endIdx,
            vmerge: cell.vmerge,
          };
        }
      }

      const prevSlots = rIdx > 0 ? resolvedGrid[rIdx - 1] : undefined;
      for (const cell of cleanRowList) {
        if (cell.vmerge === "continue") {
          const above = prevSlots?.[cell.startIdx];
          const validParent =
            above !== null &&
            above !== undefined &&
            above.startIdx === cell.startIdx &&
            above.endIdx === cell.endIdx &&
            (above.vmerge === "restart" || above.vmerge === "continue");
          if (!validParent) {
            repaired = true;
            cell.vmerge = "none";
            setCellField(cellsMap, cell.key, "vmerge", "none");
            for (let i = cell.startIdx; i <= cell.endIdx; i++) {
              if (rowSlots[i]) rowSlots[i]!.vmerge = "none";
            }
          }
        }
      }

      resolvedGrid.push(rowSlots);
    }

    if (removedStories.length > 0) {
      pruneUnreferencedCellStories(ydoc, removedStories);
    }
  };

  ydoc.transact(() => {
    checkOrRepair();
  }, resolvedOrigin);

  return { repaired };
}
