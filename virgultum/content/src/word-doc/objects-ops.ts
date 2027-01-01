// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import {
  clampDrawingDimensionPt,
  DEFAULT_WORD_FLOAT_PLACEMENT,
  isDefaultFloatPlacement,
  normalizeFloatPlacement,
  pruneUnreferencedSvgPointers,
  type WordDocFloatPlacement,
} from "./image-ops";
import { sanitizeWordFontName, sanitizeWordUrl } from "./sanitize";
import {
  BODY_STORY_ID,
  CELL_STORY_PREFIX,
  clampUtf16Offset,
  createWordDocId,
  deleteInlineEmbedAtOffset,
  deleteRangeInParagraph,
  deleteStoryBlock,
  ensureWordDocRoot,
  extractParagraphText,
  generateWordOrderKeyBetween,
  getParagraphYText,
  getStoryMap,
  getWordDocObjects,
  getWordDocStories,
  insertInlineObjectInParagraph,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  mergeParagraphWithNext,
  readMapField,
  TEXTBOX_STORY_PREFIX,
  toPlainObject,
  type WordDocCharProps,
  type WordDocInlineObject,
  type WordDocTextDeltaOp,
  WORD_DOC_MAX_TABLE_DEPTH,
} from "./story-ops";
import { readTableSnapshot } from "./table-ops";

export const WORD_DOC_MAX_CONTROL_TEXT = 1_024;
export const WORD_DOC_MAX_CONTROL_LIST_ITEMS = 1_000;
export const WORD_DOC_MAX_TEXTBOX_CHAIN = 256;
export const WORD_DOC_MAX_TEXTBOX_INSET_EMU = 20_116_800;

export const CHECKBOX_CHECKED_CHAR = "\u2612";
export const CHECKBOX_UNCHECKED_CHAR = "\u2610";

export type WordDocShapeKind =
  | "rectangle"
  | "roundedRectangle"
  | "ellipse"
  | "flowchartOr"
  | "triangle"
  | "rightTriangle"
  | "diamond"
  | "line"
  | "arrow"
  | "arrowLeft"
  | "arrowUp"
  | "arrowDown"
  | "star"
  | "heart"
  | "frame"
  | "textBox"
  | "freeform"
  | "straightConnector"
  | "elbowConnector"
  | "curvedConnector";

export type WordDocRgb = readonly [number, number, number];

export type WordDocShapeFill =
  | WordDocRgb
  | {
      readonly type: "solid";
      readonly color: WordDocRgb;
      readonly transparency?: number;
    }
  | {
      readonly type: "gradient";
      readonly stops: ReadonlyArray<{
        readonly pos: number;
        readonly color: WordDocRgb;
        readonly transparency?: number;
      }>;
      readonly kind: Record<string, unknown>;
      readonly tile?: [number, number, number, number];
      readonly rotWithShape?: boolean;
      readonly flip?: "none" | "x" | "y" | "xy";
    };

export type WordDocTextVert = "horz" | "vert" | "vert270" | "stacked";
export type WordDocTextAnchor = "top" | "center" | "bottom";

export interface WordDocTextBody {
  vert?: WordDocTextVert;
  anchor?: WordDocTextAnchor;
  nextStoryId?: string | null;
  inset?: [number, number, number, number] | null;
  autoFit?: boolean;
  autoColor?: WordDocRgb | null;
}

export interface WordDocShapeObject {
  readonly objId: string;
  readonly kind: WordDocShapeKind;
  readonly w: number;
  readonly h: number;
  readonly fill: WordDocShapeFill | null;
  readonly stroke: WordDocRgb | null;
  readonly strokeWidth: number;
  readonly float: WordDocFloatPlacement;
  readonly storyId: string | null;
  readonly textBody: WordDocTextBody | null;
  readonly freeform?: unknown;
  readonly effects?: unknown;
  readonly extra?: unknown;
}

export interface WordDocShapeLocation {
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
  readonly link: string | null;
  readonly shape: WordDocShapeObject;
}

export type WordDocControlLock =
  "unlocked" | "sdtLocked" | "contentLocked" | "sdtContentLocked";

export interface WordDocControlListItem {
  display: string;
  value: string;
}

export type WordDocControlKind =
  | { type: "richText" }
  | { type: "text"; multiLine?: boolean }
  | {
      type: "checkBox";
      checked: boolean;
      checkedChar: string;
      checkedFont: string;
      uncheckedChar: string;
      uncheckedFont: string;
    }
  | {
      type: "comboBox";
      items: WordDocControlListItem[];
      lastValue?: string;
    }
  | {
      type: "dropDown";
      items: WordDocControlListItem[];
      lastValue?: string;
    }
  | {
      type: "date";
      fullDate?: string;
      format?: string;
      lid?: string;
      calendar?: string;
      storeAs?: string;
    }
  | { type: "picture" }
  | {
      type: "gallery";
      list?: boolean;
      gallery?: string;
      category?: string;
      unique?: boolean;
    }
  | {
      type: "repeatingSection";
      title?: string;
      noInsertDelete?: boolean;
    }
  | { type: "repeatingSectionItem" };

export interface WordDocContentControl {
  id?: number;
  tag: string;
  title: string;
  lock: WordDocControlLock;
  placeholder: string;
  showingPlaceholder: boolean;
  temporary: boolean;
  kind: WordDocControlKind;
  placeholderText: string;
  block: boolean;
  rprXml?: string;
  runProps?: WordDocCharProps;
  extra?: string[];
  endPrXml?: string;
  formSize?: [number, number];
  formRaise?: number;
  formXml?: string;
}

export interface WordDocControlRange {
  readonly pairId: string;
  readonly storyId: string;
  readonly startObjId: string;
  readonly endObjId: string;
  readonly startBlockId: string;
  readonly startOffset: number;
  readonly endBlockId: string;
  readonly endOffset: number;
  readonly control: WordDocContentControl;
  readonly text: string;
}

const VALID_SHAPE_KINDS = new Set<WordDocShapeKind>([
  "rectangle",
  "roundedRectangle",
  "ellipse",
  "flowchartOr",
  "triangle",
  "rightTriangle",
  "diamond",
  "line",
  "arrow",
  "arrowLeft",
  "arrowUp",
  "arrowDown",
  "star",
  "heart",
  "frame",
  "textBox",
  "freeform",
  "straightConnector",
  "elbowConnector",
  "curvedConnector",
]);

const VALID_CONTROL_LOCKS = new Set<WordDocControlLock>([
  "unlocked",
  "sdtLocked",
  "contentLocked",
  "sdtContentLocked",
]);

function clampByte(v: unknown): number {
  const n = typeof v === "number" && Number.isFinite(v) ? v : 0;
  return Math.max(0, Math.min(255, Math.round(n)));
}

function normalizeRgb(raw: unknown): WordDocRgb | null {
  if (!Array.isArray(raw) || raw.length !== 3) return null;
  return [clampByte(raw[0]), clampByte(raw[1]), clampByte(raw[2])];
}

function normalizeFill(raw: unknown): WordDocShapeFill | null {
  if (raw === null || raw === undefined) return null;
  if (Array.isArray(raw)) {
    return normalizeRgb(raw);
  }
  const obj = toPlainObject(raw);
  if (!obj) return null;
  if (obj.type === "solid") {
    const color = normalizeRgb(obj.color);
    if (!color) return null;
    const transparency =
      typeof obj.transparency === "number" && Number.isFinite(obj.transparency)
        ? Math.max(0, Math.min(100, obj.transparency))
        : 0;
    return transparency === 0 ? color : { type: "solid", color, transparency };
  }
  if (obj.type === "gradient" && Array.isArray(obj.stops)) {
    return structuredClone(obj) as unknown as WordDocShapeFill;
  }
  return null;
}

function normalizeTextBody(raw: unknown): WordDocTextBody {
  const obj = toPlainObject(raw);
  if (!obj) return {};
  const out: WordDocTextBody = {};
  if (
    obj.vert === "horz" ||
    obj.vert === "vert" ||
    obj.vert === "vert270" ||
    obj.vert === "stacked"
  ) {
    out.vert = obj.vert;
  }
  if (
    obj.anchor === "top" ||
    obj.anchor === "center" ||
    obj.anchor === "bottom"
  ) {
    out.anchor = obj.anchor;
  }
  if (
    typeof obj.nextStoryId === "string" &&
    obj.nextStoryId.startsWith(TEXTBOX_STORY_PREFIX)
  ) {
    out.nextStoryId = obj.nextStoryId;
  }
  if (Array.isArray(obj.inset) && obj.inset.length === 4) {
    out.inset = [
      Math.max(
        0,
        Math.min(
          WORD_DOC_MAX_TEXTBOX_INSET_EMU,
          Math.floor(Number(obj.inset[0]) || 0),
        ),
      ),
      Math.max(
        0,
        Math.min(
          WORD_DOC_MAX_TEXTBOX_INSET_EMU,
          Math.floor(Number(obj.inset[1]) || 0),
        ),
      ),
      Math.max(
        0,
        Math.min(
          WORD_DOC_MAX_TEXTBOX_INSET_EMU,
          Math.floor(Number(obj.inset[2]) || 0),
        ),
      ),
      Math.max(
        0,
        Math.min(
          WORD_DOC_MAX_TEXTBOX_INSET_EMU,
          Math.floor(Number(obj.inset[3]) || 0),
        ),
      ),
    ];
  }
  if (obj.autoFit === true) {
    out.autoFit = true;
  }
  const autoColor = normalizeRgb(obj.autoColor);
  if (autoColor) {
    out.autoColor = autoColor;
  }
  return out;
}

function isEmptyTextBody(body: WordDocTextBody): boolean {
  return (
    (!body.vert || body.vert === "horz") &&
    (!body.anchor || body.anchor === "top") &&
    !body.nextStoryId &&
    !body.inset &&
    !body.autoFit &&
    !body.autoColor
  );
}

function collectShapeStoryIdsFromObject(
  raw: unknown,
  out: Set<string>,
  depth = 0,
): void {
  if (depth > 32) return;
  const obj = toPlainObject(raw);
  if (!obj) return;
  if (
    obj.type === "shape" &&
    typeof obj.storyId === "string" &&
    obj.storyId.length > 0
  ) {
    out.add(obj.storyId);
    return;
  }
  if (obj.type === "group") {
    const rawChildren =
      raw instanceof Y.Map ? raw.get("children") : obj.children;
    const children =
      rawChildren instanceof Y.Array
        ? rawChildren.toArray()
        : Array.isArray(rawChildren)
          ? rawChildren
          : [];
    for (const child of children) {
      const childObj = toPlainObject(child);
      if (childObj?.obj !== undefined) {
        collectShapeStoryIdsFromObject(childObj.obj, out, depth + 1);
      }
    }
  }
}

export function isStoryInsideTextbox(ydoc: Y.Doc, storyId: string): boolean {
  const stories = getWordDocStories(ydoc);
  let current: string | null = storyId;
  const visited = new Set<string>();
  while (current && !visited.has(current)) {
    visited.add(current);
    if (
      current.startsWith(TEXTBOX_STORY_PREFIX) ||
      getStoryMap(ydoc, current)?.get("kind") === "textbox"
    ) {
      return true;
    }
    if (!current.startsWith(CELL_STORY_PREFIX) || !stories) {
      return false;
    }
    let parent: string | null = null;
    stories.forEach((rawStory, sid) => {
      if (parent !== null || sid === current || !(rawStory instanceof Y.Map)) {
        return;
      }
      const blocks = rawStory.get("blocks");
      if (!(blocks instanceof Y.Map)) return;
      blocks.forEach((rawBlock) => {
        if (
          parent !== null ||
          !(rawBlock instanceof Y.Map) ||
          rawBlock.get("kind") !== "table"
        ) {
          return;
        }
        const cells = rawBlock.get("cells");
        if (!(cells instanceof Y.Map)) return;
        cells.forEach((rawCell) => {
          if (
            readMapField(
              rawCell as Y.Map<unknown> | Record<string, unknown> | undefined,
              "storyId",
            ) === current
          ) {
            parent = sid;
          }
        });
      });
    });
    current = parent;
  }
  return false;
}

function collectNoteAndTextboxRefsInStory(
  ydoc: Y.Doc,
  storyId: string,
  outNotes: Set<string>,
  outTextboxes: Set<string>,
  visited: Set<string>,
  depth = 0,
): void {
  if (depth > WORD_DOC_MAX_TABLE_DEPTH + 4 || visited.has(storyId)) return;
  visited.add(storyId);
  const objects = getWordDocObjects(ydoc);
  for (const blk of listOrderedStoryBlocks(ydoc, storyId)) {
    if (blk.kind === "para" && objects) {
      for (const op of blk.text.toDelta() as WordDocTextDeltaOp[]) {
        if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const obj = objects.get(op.insert.objId);
          if (!(obj instanceof Y.Map)) continue;
          const type = obj.get("type");
          if (type === "noteRef") {
            const noteSid = obj.get("storyId");
            if (typeof noteSid === "string" && noteSid.length > 0) {
              outNotes.add(noteSid);
              collectNoteAndTextboxRefsInStory(
                ydoc,
                noteSid,
                outNotes,
                outTextboxes,
                visited,
                depth + 1,
              );
            }
          } else if (type === "shape" || type === "group") {
            const tbRefs = new Set<string>();
            collectShapeStoryIdsFromObject(obj, tbRefs);
            for (const tbSid of tbRefs) {
              outTextboxes.add(tbSid);
              collectNoteAndTextboxRefsInStory(
                ydoc,
                tbSid,
                outNotes,
                outTextboxes,
                visited,
                depth + 1,
              );
            }
          }
        }
      }
    } else if (blk.kind === "table") {
      const snap = readTableSnapshot(ydoc, storyId, blk.blockId);
      if (!snap) continue;
      for (const row of snap.rows) {
        for (const cell of snap.cellsByRow.get(row.rowId) ?? []) {
          collectNoteAndTextboxRefsInStory(
            ydoc,
            cell.storyId,
            outNotes,
            outTextboxes,
            visited,
            depth + 1,
          );
        }
      }
    }
  }
}

/**
 * Insert a Text Box (`kind: "textBox"`) or basic `ShapeKind` shape, creating a
 * live collaborative nested `stories["textbox:<id>"]` story when requested.
 */
export function insertWordShape(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  options: {
    readonly kind?: WordDocShapeKind;
    readonly widthPt?: number;
    readonly heightPt?: number;
    readonly fill?: WordDocShapeFill | null;
    readonly stroke?: WordDocRgb | null;
    readonly strokeWidth?: number;
    readonly float?: Partial<WordDocFloatPlacement>;
    readonly withStory?: boolean;
    readonly initialText?: string;
    readonly textBody?: WordDocTextBody;
    readonly link?: string;
    readonly linkTooltip?: string;
    readonly objId?: string;
    readonly textboxStoryId?: string;
    readonly textBlockId?: string;
    readonly attrs?: WordDocCharProps;
    readonly origin?: unknown;
  } = {},
): {
  readonly objId: string;
  readonly storyId: string | null;
  readonly textBlockId: string | null;
  readonly offset: number;
} {
  ensureWordDocRoot(ydoc, options.origin);
  const kind: WordDocShapeKind =
    options.kind && VALID_SHAPE_KINDS.has(options.kind)
      ? options.kind
      : "textBox";
  const w = clampDrawingDimensionPt(options.widthPt ?? 180, 180);
  const h = clampDrawingDimensionPt(options.heightPt ?? 90, 90);
  const fill = normalizeFill(options.fill);
  const stroke = normalizeRgb(options.stroke);
  const strokeWidth =
    typeof options.strokeWidth === "number" &&
    Number.isFinite(options.strokeWidth) &&
    options.strokeWidth >= 0
      ? Math.min(100, options.strokeWidth)
      : kind === "textBox"
        ? 0.75
        : 1;
  const float = normalizeFloatPlacement({
    ...DEFAULT_WORD_FLOAT_PLACEMENT,
    ...options.float,
  });

  const embedAttrs: WordDocCharProps = { ...options.attrs };
  const rawLink =
    options.link !== undefined
      ? options.link
      : typeof embedAttrs.link === "string"
        ? embedAttrs.link
        : undefined;
  if (rawLink !== undefined && rawLink.trim().length > 0) {
    const checked = sanitizeWordUrl(rawLink);
    if (!checked.ok) {
      throw new Error(`Disallowed shape link URL: ${checked.reason}`);
    }
    embedAttrs.link = checked.href;
    if (options.linkTooltip && options.linkTooltip.trim().length > 0) {
      embedAttrs.linkTooltip = options.linkTooltip.trim();
    }
  } else {
    delete embedAttrs.link;
  }

  const stories = getWordDocStories(ydoc);
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!stories || !ytext) {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  const withStory = options.withStory ?? kind === "textBox";
  let nestedStoryId: string | null = null;
  let textBlockId: string | null = null;
  let validatedTextBody: WordDocTextBody = {};
  if (withStory) {
    if (isStoryInsideTextbox(ydoc, storyId)) {
      throw new Error("Cannot nest a text box story inside another text box");
    }
    nestedStoryId =
      options.textboxStoryId?.trim() ||
      `${TEXTBOX_STORY_PREFIX}${createWordDocId()}`;
    if (!nestedStoryId.startsWith(TEXTBOX_STORY_PREFIX)) {
      throw new Error(
        `Invalid textbox storyId "${nestedStoryId}": must start with "${TEXTBOX_STORY_PREFIX}"`,
      );
    }
    if (stories.get(nestedStoryId) instanceof Y.Map) {
      throw new Error(`Textbox story "${nestedStoryId}" already exists`);
    }
    validatedTextBody = options.textBody
      ? normalizeTextBody(options.textBody)
      : {};
    if (validatedTextBody.nextStoryId) {
      const target = getStoryMap(ydoc, validatedTextBody.nextStoryId);
      if (!target || target.get("kind") !== "textbox") {
        throw new Error(
          `Target linked textbox not found: ${validatedTextBody.nextStoryId}`,
        );
      }
      if (
        createsTextBoxCycle(ydoc, nestedStoryId, validatedTextBody.nextStoryId)
      ) {
        throw new Error(
          `Linking ${nestedStoryId} -> ${validatedTextBody.nextStoryId} would create a cycle`,
        );
      }
    }
    textBlockId = options.textBlockId ?? createWordDocId();
  }

  const payload: WordDocInlineObject = {
    type: "shape",
    kind,
    w,
    h,
    ...(fill !== null ? { fill } : {}),
    ...(stroke !== null ? { stroke } : {}),
    ...(strokeWidth > 0 ? { strokeWidth } : {}),
    ...(!isDefaultFloatPlacement(float) ? { float } : {}),
    ...(nestedStoryId ? { storyId: nestedStoryId } : {}),
  };

  let objId = options.objId ?? createWordDocId();
  let insertedAt = 0;

  ydoc.transact(() => {
    if (nestedStoryId && textBlockId) {
      const storyMap = new Y.Map<unknown>();
      storyMap.set("kind", "textbox");
      if (!isEmptyTextBody(validatedTextBody)) {
        storyMap.set("partBody", validatedTextBody);
      }
      const blocksMap = new Y.Map<unknown>();
      const paraMap = new Y.Map<unknown>();
      paraMap.set("order", generateWordOrderKeyBetween(null, null));
      paraMap.set("kind", "para");
      paraMap.set("text", new Y.Text(options.initialText ?? ""));
      blocksMap.set(textBlockId, paraMap);
      storyMap.set("blocks", blocksMap);
      stories.set(nestedStoryId, storyMap);
    }

    insertedAt = clampUtf16Offset(ytext, utf16Offset);
    objId = insertInlineObjectInParagraph(
      ydoc,
      storyId,
      blockId,
      insertedAt,
      payload,
      {
        objId,
        attrs: Object.keys(embedAttrs).length > 0 ? embedAttrs : undefined,
        origin: options.origin,
      },
    );
  }, options.origin);

  return {
    objId,
    storyId: nestedStoryId,
    textBlockId,
    offset: insertedAt,
  };
}

export function getWordShape(
  ydoc: Y.Doc,
  objId: string,
): WordDocShapeObject | null {
  const objects = getWordDocObjects(ydoc);
  const obj = objects?.get(objId);
  if (!(obj instanceof Y.Map) || obj.get("type") !== "shape") return null;

  const rawKind = obj.get("kind");
  const kind: WordDocShapeKind = VALID_SHAPE_KINDS.has(
    rawKind as WordDocShapeKind,
  )
    ? (rawKind as WordDocShapeKind)
    : "rectangle";
  const storyId =
    typeof obj.get("storyId") === "string"
      ? (obj.get("storyId") as string)
      : null;
  const storyMap = storyId ? getStoryMap(ydoc, storyId) : undefined;
  const textBody = storyMap
    ? normalizeTextBody(storyMap.get("partBody"))
    : null;

  return {
    objId,
    kind,
    w: clampDrawingDimensionPt(Number(obj.get("w")), 100),
    h: clampDrawingDimensionPt(Number(obj.get("h")), 60),
    fill: normalizeFill(obj.get("fill")),
    stroke: normalizeRgb(obj.get("stroke")),
    strokeWidth:
      typeof obj.get("strokeWidth") === "number" &&
      Number.isFinite(obj.get("strokeWidth"))
        ? Math.max(0, obj.get("strokeWidth") as number)
        : 0,
    float: normalizeFloatPlacement(obj.get("float")),
    storyId,
    textBody,
    ...(obj.get("freeform") !== undefined
      ? { freeform: toPlainObject(obj.get("freeform")) ?? obj.get("freeform") }
      : {}),
    ...(obj.get("effects") !== undefined
      ? { effects: toPlainObject(obj.get("effects")) ?? obj.get("effects") }
      : {}),
    ...(obj.get("extra") !== undefined
      ? { extra: toPlainObject(obj.get("extra")) ?? obj.get("extra") }
      : {}),
  };
}

/**
 * Update shape geometry, fill, stroke, or floating placement while preserving
 * `storyId`, `freeform`, `effects`, and `extra`.
 */
export function updateWordShape(
  ydoc: Y.Doc,
  objId: string,
  patch: {
    readonly kind?: WordDocShapeKind;
    readonly widthPt?: number;
    readonly heightPt?: number;
    readonly fill?: WordDocShapeFill | null;
    readonly stroke?: WordDocRgb | null;
    readonly strokeWidth?: number;
    readonly float?: Partial<WordDocFloatPlacement>;
    readonly origin?: unknown;
  },
): WordDocShapeObject | null {
  const objects = getWordDocObjects(ydoc);
  const obj = objects?.get(objId);
  if (!(obj instanceof Y.Map) || obj.get("type") !== "shape") return null;

  ydoc.transact(() => {
    if (patch.kind !== undefined && VALID_SHAPE_KINDS.has(patch.kind)) {
      obj.set("kind", patch.kind);
    }
    if (patch.widthPt !== undefined) {
      obj.set(
        "w",
        clampDrawingDimensionPt(patch.widthPt, Number(obj.get("w")) || 100),
      );
    }
    if (patch.heightPt !== undefined) {
      obj.set(
        "h",
        clampDrawingDimensionPt(patch.heightPt, Number(obj.get("h")) || 60),
      );
    }
    if (patch.fill !== undefined) {
      const normalized = normalizeFill(patch.fill);
      if (normalized === null) {
        obj.delete("fill");
      } else {
        obj.set("fill", normalized);
      }
    }
    if (patch.stroke !== undefined) {
      const normalized = normalizeRgb(patch.stroke);
      if (normalized === null) {
        obj.delete("stroke");
      } else {
        obj.set("stroke", normalized);
      }
    }
    if (patch.strokeWidth !== undefined) {
      const width =
        Number.isFinite(patch.strokeWidth) && patch.strokeWidth > 0
          ? Math.min(100, patch.strokeWidth)
          : 0;
      if (width > 0) {
        obj.set("strokeWidth", width);
      } else {
        obj.delete("strokeWidth");
      }
    }
    if (patch.float !== undefined) {
      const nextFloat = normalizeFloatPlacement({
        ...normalizeFloatPlacement(obj.get("float")),
        ...patch.float,
      });
      if (isDefaultFloatPlacement(nextFloat)) {
        obj.delete("float");
      } else {
        obj.set("float", nextFloat);
      }
    }
  }, patch.origin);

  return getWordShape(ydoc, objId);
}

function createsTextBoxCycle(
  ydoc: Y.Doc,
  sourceStoryId: string,
  candidateNextStoryId: string,
): boolean {
  if (sourceStoryId === candidateNextStoryId) return true;
  let current: string | undefined = candidateNextStoryId;
  const visited = new Set<string>([sourceStoryId]);
  let steps = 0;
  while (current && steps < WORD_DOC_MAX_TEXTBOX_CHAIN) {
    if (visited.has(current)) return true;
    visited.add(current);
    const story = getStoryMap(ydoc, current);
    const body = story ? normalizeTextBody(story.get("partBody")) : undefined;
    current = body?.nextStoryId ?? undefined;
    steps += 1;
  }
  return steps >= WORD_DOC_MAX_TEXTBOX_CHAIN;
}

/**
 * Update a text box story's `partBody` (`TextBody`: vertical alignment, text
 * flow direction, internal margins, auto-fit, auto-color, and cycle-checked
 * overflow link `nextStoryId`).
 */
export function updateTextBoxBody(
  ydoc: Y.Doc,
  textboxStoryId: string,
  patch: Partial<WordDocTextBody>,
  origin?: unknown,
): WordDocTextBody | null {
  const storyMap = getStoryMap(ydoc, textboxStoryId);
  if (!storyMap || storyMap.get("kind") !== "textbox") return null;

  const current = normalizeTextBody(storyMap.get("partBody"));
  const merged: WordDocTextBody = { ...current };

  if (patch.vert !== undefined) merged.vert = patch.vert;
  if (patch.anchor !== undefined) merged.anchor = patch.anchor;
  if (patch.autoFit !== undefined) merged.autoFit = patch.autoFit;
  if (patch.inset !== undefined) {
    merged.inset = patch.inset === null ? null : patch.inset;
  }
  if (patch.autoColor !== undefined) {
    merged.autoColor =
      patch.autoColor === null ? null : normalizeRgb(patch.autoColor);
  }
  if (patch.nextStoryId !== undefined) {
    if (patch.nextStoryId === null) {
      merged.nextStoryId = null;
    } else {
      const target = getStoryMap(ydoc, patch.nextStoryId);
      if (!target || target.get("kind") !== "textbox") {
        throw new Error(
          `Target linked textbox not found: ${patch.nextStoryId}`,
        );
      }
      if (createsTextBoxCycle(ydoc, textboxStoryId, patch.nextStoryId)) {
        throw new Error(
          `Linking ${textboxStoryId} -> ${patch.nextStoryId} would create a cycle`,
        );
      }
      merged.nextStoryId = patch.nextStoryId;
    }
  }

  const normalized = normalizeTextBody(merged);
  ydoc.transact(() => {
    if (isEmptyTextBody(normalized)) {
      storyMap.delete("partBody");
    } else {
      storyMap.set("partBody", normalized);
    }
  }, origin);

  return normalized;
}

/**
 * Attach a live collaborative `stories["textbox:<id>"]` story to an existing
 * shape that does not yet have one (idempotent if already present; rejects
 * nesting inside another textbox story).
 */
export function ensureWordShapeTextStory(
  ydoc: Y.Doc,
  parentStoryId: string,
  objId: string,
  options: {
    readonly initialText?: string;
    readonly textBody?: WordDocTextBody;
    readonly origin?: unknown;
  } = {},
): {
  readonly storyId: string;
  readonly textBlockId: string;
} | null {
  const objects = getWordDocObjects(ydoc);
  const stories = getWordDocStories(ydoc);
  const obj = objects?.get(objId);
  if (!stories || !(obj instanceof Y.Map) || obj.get("type") !== "shape") {
    return null;
  }

  const existingStoryId = obj.get("storyId");
  if (
    typeof existingStoryId === "string" &&
    existingStoryId.startsWith(TEXTBOX_STORY_PREFIX) &&
    stories.get(existingStoryId) instanceof Y.Map
  ) {
    const existingBlocks = listOrderedStoryBlocks(ydoc, existingStoryId);
    const firstPara = existingBlocks.find((b) => b.kind === "para");
    if (firstPara) {
      return { storyId: existingStoryId, textBlockId: firstPara.blockId };
    }
    const existingStoryMap = stories.get(existingStoryId) as Y.Map<unknown>;
    let blocksMap = existingStoryMap.get("blocks");
    if (!(blocksMap instanceof Y.Map)) {
      blocksMap = new Y.Map<unknown>();
      existingStoryMap.set("blocks", blocksMap);
    }
    const firstOrder = existingBlocks[0]?.order ?? null;
    const textBlockId = createWordDocId();
    ydoc.transact(() => {
      const paraMap = new Y.Map<unknown>();
      paraMap.set("order", generateWordOrderKeyBetween(null, firstOrder));
      paraMap.set("kind", "para");
      paraMap.set("text", new Y.Text(options.initialText ?? ""));
      (blocksMap as Y.Map<unknown>).set(textBlockId, paraMap);
    }, options.origin);
    return { storyId: existingStoryId, textBlockId };
  }

  if (isStoryInsideTextbox(ydoc, parentStoryId)) {
    throw new Error("Cannot nest a text box story inside another text box");
  }

  const nestedStoryId = `${TEXTBOX_STORY_PREFIX}${createWordDocId()}`;
  const textBlockId = createWordDocId();
  const validatedTextBody = options.textBody
    ? normalizeTextBody(options.textBody)
    : {};

  ydoc.transact(() => {
    const storyMap = new Y.Map<unknown>();
    storyMap.set("kind", "textbox");
    if (!isEmptyTextBody(validatedTextBody)) {
      storyMap.set("partBody", validatedTextBody);
    }
    const blocksMap = new Y.Map<unknown>();
    const paraMap = new Y.Map<unknown>();
    paraMap.set("order", generateWordOrderKeyBetween(null, null));
    paraMap.set("kind", "para");
    paraMap.set("text", new Y.Text(options.initialText ?? ""));
    blocksMap.set(textBlockId, paraMap);
    storyMap.set("blocks", blocksMap);
    stories.set(nestedStoryId, storyMap);
    obj.set("storyId", nestedStoryId);
  }, options.origin);

  return { storyId: nestedStoryId, textBlockId };
}

/**
 * Set or clear a sanitized hyperlink (`sanitizeWordUrl`) on a shape's inline
 * embed attributes inside its owning paragraph.
 */
export function setWordShapeLink(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  objId: string,
  rawLink: string | null,
  options: { readonly tooltip?: string | null; readonly origin?: unknown } = {},
):
  | { readonly ok: true; readonly href: string | null }
  | { readonly ok: false; readonly reason: string } {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return { ok: false, reason: "Paragraph not found" };

  let embedOffset = -1;
  let cursor = 0;
  for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
    if (typeof op.insert === "string") {
      cursor += op.insert.length;
    } else {
      if (
        op.insert &&
        typeof op.insert === "object" &&
        "objId" in op.insert &&
        op.insert.objId === objId
      ) {
        embedOffset = cursor;
        break;
      }
      cursor += 1;
    }
  }
  if (embedOffset < 0) return { ok: false, reason: "Shape embed not found" };

  const trimmed = rawLink?.trim() ?? "";
  if (!trimmed) {
    ydoc.transact(() => {
      ytext.format(embedOffset, 1, { link: null, linkTooltip: null });
    }, options.origin);
    return { ok: true, href: null };
  }

  const checked = sanitizeWordUrl(trimmed);
  if (!checked.ok) {
    return { ok: false, reason: checked.reason };
  }
  const cleanTooltip = options.tooltip?.trim() || null;
  ydoc.transact(() => {
    ytext.format(embedOffset, 1, {
      link: checked.href,
      linkTooltip: cleanTooltip,
    });
  }, options.origin);
  return { ok: true, href: checked.href };
}

export function deleteWordShape(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  objId: string,
  origin?: unknown,
): boolean {
  const shape = getWordShape(ydoc, objId);
  if (!shape) return false;

  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return false;
  let embedOffset = -1;
  let cursor = 0;
  for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
    if (typeof op.insert === "string") {
      cursor += op.insert.length;
    } else {
      if (
        op.insert &&
        typeof op.insert === "object" &&
        "objId" in op.insert &&
        op.insert.objId === objId
      ) {
        embedOffset = cursor;
        break;
      }
      cursor += 1;
    }
  }
  if (embedOffset < 0) return false;

  let removed = false;
  ydoc.transact(() => {
    removed = deleteInlineEmbedAtOffset(
      ydoc,
      storyId,
      blockId,
      embedOffset,
      origin,
    );
    if (!removed || !shape.storyId) return;

    const objects = getWordDocObjects(ydoc);
    const remainingStoryRefs = new Set<string>();
    objects?.forEach((rawObj) => {
      collectShapeStoryIdsFromObject(rawObj, remainingStoryRefs);
    });

    if (!remainingStoryRefs.has(shape.storyId)) {
      const stories = getWordDocStories(ydoc);
      const candidateNotes = new Set<string>();
      const candidateTextboxes = new Set<string>();
      collectNoteAndTextboxRefsInStory(
        ydoc,
        shape.storyId,
        candidateNotes,
        candidateTextboxes,
        new Set<string>(),
      );
      candidateTextboxes.delete(shape.storyId);

      // Clear any `nextStoryId` pointers referencing the deleted textbox story.
      const clearInbound = (removedIds: ReadonlySet<string>) => {
        stories?.forEach((rawStory) => {
          if (!(rawStory instanceof Y.Map)) return;
          if (rawStory.get("kind") !== "textbox") return;
          const body = normalizeTextBody(rawStory.get("partBody"));
          if (body.nextStoryId && removedIds.has(body.nextStoryId)) {
            delete body.nextStoryId;
            if (isEmptyTextBody(body)) {
              rawStory.delete("partBody");
            } else {
              rawStory.set("partBody", body);
            }
          }
        });
      };

      const removedTextboxes = new Set<string>([shape.storyId]);
      // Delete all blocks inside the textbox story via deleteStoryBlock so
      // nested cell stories and inline objects are pruned cleanly.
      for (const blk of listOrderedStoryBlocks(ydoc, shape.storyId)) {
        deleteStoryBlock(ydoc, shape.storyId, blk.blockId, origin);
      }
      stories?.delete(shape.storyId);

      // Cascade-prune footnote/endnote stories anchored inside the deleted
      // textbox (and any unreferenced textboxes owned by those notes).
      const removedNotes = new Set<string>();
      let progress = true;
      while (progress && stories) {
        progress = false;
        const liveNoteRefs = new Set<string>();
        const liveTbRefs = new Set<string>();
        objects?.forEach((rawObj) => {
          if (!(rawObj instanceof Y.Map)) return;
          if (rawObj.get("type") === "noteRef") {
            const nSid = rawObj.get("storyId");
            if (typeof nSid === "string") liveNoteRefs.add(nSid);
          } else {
            collectShapeStoryIdsFromObject(rawObj, liveTbRefs);
          }
        });

        for (const nSid of candidateNotes) {
          if (removedNotes.has(nSid) || liveNoteRefs.has(nSid)) continue;
          if (stories.get(nSid) instanceof Y.Map) {
            for (const nBlk of listOrderedStoryBlocks(ydoc, nSid)) {
              deleteStoryBlock(ydoc, nSid, nBlk.blockId, origin);
            }
            stories.delete(nSid);
          }
          removedNotes.add(nSid);
          progress = true;
        }
        for (const tbSid of candidateTextboxes) {
          if (removedTextboxes.has(tbSid) || liveTbRefs.has(tbSid)) continue;
          if (stories.get(tbSid) instanceof Y.Map) {
            for (const tbBlk of listOrderedStoryBlocks(ydoc, tbSid)) {
              deleteStoryBlock(ydoc, tbSid, tbBlk.blockId, origin);
            }
            stories.delete(tbSid);
          }
          removedTextboxes.add(tbSid);
          progress = true;
        }
      }

      clearInbound(removedTextboxes);
      pruneUnreferencedSvgPointers(ydoc);
    }
  }, origin);

  return removed;
}

export function listWordShapes(
  ydoc: Y.Doc,
  storyId?: string,
): WordDocShapeLocation[] {
  const stories = getWordDocStories(ydoc);
  if (!stories) return [];
  const storyIds: string[] = [];
  if (storyId !== undefined) {
    storyIds.push(storyId);
  } else {
    stories.forEach((_v, k) => storyIds.push(k));
    storyIds.sort((a, b) =>
      a === BODY_STORY_ID ? -1 : b === BODY_STORY_ID ? 1 : a.localeCompare(b),
    );
  }

  const out: WordDocShapeLocation[] = [];
  for (const sid of storyIds) {
    for (const block of listOrderedStoryBlocks(ydoc, sid)) {
      if (block.kind !== "para") continue;
      let offset = 0;
      for (const op of block.text.toDelta() as WordDocTextDeltaOp[]) {
        if (typeof op.insert === "string") {
          offset += op.insert.length;
        } else if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const shape = getWordShape(ydoc, op.insert.objId);
          if (shape) {
            out.push({
              storyId: sid,
              blockId: block.blockId,
              offset,
              link:
                typeof op.attributes?.link === "string"
                  ? op.attributes.link
                  : null,
              shape,
            });
          }
          offset += 1;
        } else {
          offset += 1;
        }
      }
    }
  }
  return out;
}

// ---------------------------------------------------------------------------
// Content Controls (`w:sdt` — `ControlStart` / `ControlEnd`)
// ---------------------------------------------------------------------------

export function canEditControlContent(lock: WordDocControlLock): boolean {
  return lock === "unlocked" || lock === "sdtLocked";
}

export function canDeleteControl(lock: WordDocControlLock): boolean {
  return lock === "unlocked" || lock === "contentLocked";
}

function capControlText(raw: string): string {
  return Array.from(raw).slice(0, WORD_DOC_MAX_CONTROL_TEXT).join("");
}

function defaultPlaceholderForKind(kind: WordDocControlKind): string {
  switch (kind.type) {
    case "comboBox":
    case "dropDown":
      return "Pick an option.";
    case "date":
      return "Pick a date.";
    case "checkBox":
    case "picture":
    case "repeatingSection":
    case "repeatingSectionItem":
      return "";
    default:
      return "Type here.";
  }
}

function normalizeListItems(
  items: readonly WordDocControlListItem[],
): WordDocControlListItem[] {
  return items.slice(0, WORD_DOC_MAX_CONTROL_LIST_ITEMS).map((item) => ({
    display: capControlText(item.display ?? ""),
    value: capControlText(item.value ?? ""),
  }));
}

function normalizeControlKind(raw: unknown): WordDocControlKind {
  const obj = toPlainObject(raw);
  if (!obj || typeof obj.type !== "string") {
    return { type: "richText" };
  }
  switch (obj.type) {
    case "text":
      return { type: "text", multiLine: Boolean(obj.multiLine) };
    case "checkBox":
      return {
        type: "checkBox",
        checked: Boolean(obj.checked),
        checkedChar:
          typeof obj.checkedChar === "string" && obj.checkedChar.length > 0
            ? Array.from(obj.checkedChar)[0]
            : CHECKBOX_CHECKED_CHAR,
        checkedFont: typeof obj.checkedFont === "string" ? obj.checkedFont : "",
        uncheckedChar:
          typeof obj.uncheckedChar === "string" && obj.uncheckedChar.length > 0
            ? Array.from(obj.uncheckedChar)[0]
            : CHECKBOX_UNCHECKED_CHAR,
        uncheckedFont:
          typeof obj.uncheckedFont === "string" ? obj.uncheckedFont : "",
      };
    case "comboBox":
      return {
        type: "comboBox",
        items: Array.isArray(obj.items)
          ? normalizeListItems(obj.items as WordDocControlListItem[])
          : [],
        lastValue: typeof obj.lastValue === "string" ? obj.lastValue : "",
      };
    case "dropDown":
      return {
        type: "dropDown",
        items: Array.isArray(obj.items)
          ? normalizeListItems(obj.items as WordDocControlListItem[])
          : [],
        lastValue: typeof obj.lastValue === "string" ? obj.lastValue : "",
      };
    case "date":
      return {
        type: "date",
        fullDate: typeof obj.fullDate === "string" ? obj.fullDate : "",
        format: typeof obj.format === "string" ? obj.format : "",
        lid: typeof obj.lid === "string" ? obj.lid : "",
        calendar: typeof obj.calendar === "string" ? obj.calendar : "",
        storeAs: typeof obj.storeAs === "string" ? obj.storeAs : "",
      };
    case "picture":
      return { type: "picture" };
    case "gallery":
      return {
        type: "gallery",
        list: Boolean(obj.list),
        gallery: typeof obj.gallery === "string" ? obj.gallery : "",
        category: typeof obj.category === "string" ? obj.category : "",
        unique: Boolean(obj.unique),
      };
    case "repeatingSection":
      return {
        type: "repeatingSection",
        title: typeof obj.title === "string" ? obj.title : "",
        noInsertDelete: Boolean(obj.noInsertDelete),
      };
    case "repeatingSectionItem":
      return { type: "repeatingSectionItem" };
    default:
      return { type: "richText" };
  }
}

export function normalizeContentControl(raw: unknown): WordDocContentControl {
  const obj = toPlainObject(raw) ?? {};
  const kind = normalizeControlKind(obj.kind);
  const lock: WordDocControlLock = VALID_CONTROL_LOCKS.has(
    obj.lock as WordDocControlLock,
  )
    ? (obj.lock as WordDocControlLock)
    : "unlocked";

  const out: WordDocContentControl = {
    ...(typeof obj.id === "number" && Number.isSafeInteger(obj.id)
      ? { id: obj.id }
      : {}),
    tag: typeof obj.tag === "string" ? capControlText(obj.tag) : "",
    title: typeof obj.title === "string" ? capControlText(obj.title) : "",
    lock,
    placeholder: typeof obj.placeholder === "string" ? obj.placeholder : "",
    showingPlaceholder: Boolean(obj.showingPlaceholder),
    temporary: Boolean(obj.temporary),
    kind,
    placeholderText:
      typeof obj.placeholderText === "string"
        ? capControlText(obj.placeholderText)
        : "",
    block: Boolean(obj.block),
  };

  if (typeof obj.rprXml === "string" && obj.rprXml.length > 0) {
    out.rprXml = obj.rprXml;
  }
  if (obj.runProps && typeof obj.runProps === "object") {
    out.runProps = structuredClone(obj.runProps) as WordDocCharProps;
  }
  if (Array.isArray(obj.extra) && obj.extra.length > 0) {
    out.extra = obj.extra.filter((e): e is string => typeof e === "string");
  }
  if (typeof obj.endPrXml === "string" && obj.endPrXml.length > 0) {
    out.endPrXml = obj.endPrXml;
  }
  if (
    Array.isArray(obj.formSize) &&
    obj.formSize.length === 2 &&
    typeof obj.formSize[0] === "number" &&
    typeof obj.formSize[1] === "number"
  ) {
    out.formSize = [obj.formSize[0], obj.formSize[1]];
  }
  if (typeof obj.formRaise === "number" && Number.isFinite(obj.formRaise)) {
    out.formRaise = obj.formRaise;
  }
  if (typeof obj.formXml === "string" && obj.formXml.length > 0) {
    out.formXml = obj.formXml;
  }

  return out;
}

export function createDefaultCheckBoxKind(
  checked = false,
): Extract<WordDocControlKind, { type: "checkBox" }> {
  return {
    type: "checkBox",
    checked,
    checkedChar: CHECKBOX_CHECKED_CHAR,
    checkedFont: "",
    uncheckedChar: CHECKBOX_UNCHECKED_CHAR,
    uncheckedFont: "",
  };
}

/**
 * Insert a paired `controlStart` / `controlEnd` Content Control matching
 * `craft_wordmodel::control::ContentControl`.
 */
export function insertContentControl(
  ydoc: Y.Doc,
  storyId: string,
  startBlockId: string,
  startOffset: number,
  endBlockId: string,
  endOffset: number,
  options: {
    readonly kind: WordDocControlKind;
    readonly title?: string;
    readonly tag?: string;
    readonly lock?: WordDocControlLock;
    readonly placeholderText?: string;
    readonly initialText?: string;
    readonly temporary?: boolean;
    readonly block?: boolean;
    readonly pairId?: string;
    readonly origin?: unknown;
  },
): {
  readonly pairId: string;
  readonly startObjId: string;
  readonly endObjId: string;
} {
  ensureWordDocRoot(ydoc, options.origin);
  const startText = getParagraphYText(ydoc, storyId, startBlockId);
  const endText = getParagraphYText(ydoc, storyId, endBlockId);
  if (!startText || !endText) {
    throw new Error(`Content control paragraphs not found in story ${storyId}`);
  }

  const normalizedKind = normalizeControlKind(options.kind);
  const placeholderText =
    options.placeholderText !== undefined
      ? capControlText(options.placeholderText)
      : defaultPlaceholderForKind(normalizedKind);
  const isCollapsed = startBlockId === endBlockId && startOffset === endOffset;

  let seedText = "";
  let seedAttrs: WordDocCharProps | undefined;
  let showingPlaceholder = false;

  if (normalizedKind.type === "checkBox") {
    seedText = normalizedKind.checked
      ? normalizedKind.checkedChar
      : normalizedKind.uncheckedChar;
    const rawFont = normalizedKind.checked
      ? normalizedKind.checkedFont
      : normalizedKind.uncheckedFont;
    if (rawFont) {
      const cleanFont = sanitizeWordFontName(rawFont);
      if (cleanFont) seedAttrs = { symFont: cleanFont };
    }
  } else if (options.initialText !== undefined) {
    seedText = capControlText(options.initialText);
  } else if (isCollapsed && placeholderText.length > 0) {
    seedText = placeholderText;
    showingPlaceholder = true;
  }

  const control: WordDocContentControl = normalizeContentControl({
    title: options.title ?? "",
    tag: options.tag ?? "",
    lock: options.lock ?? "unlocked",
    placeholder: "",
    showingPlaceholder,
    temporary: Boolean(options.temporary),
    kind: normalizedKind,
    placeholderText,
    block: Boolean(options.block),
  });

  const pairId = options.pairId ?? createWordDocId();
  let startObjId = createWordDocId();
  let endObjId = createWordDocId();

  ydoc.transact(() => {
    if (startBlockId === endBlockId) {
      const a = clampUtf16Offset(startText, Math.min(startOffset, endOffset));
      const b = clampUtf16Offset(startText, Math.max(startOffset, endOffset));
      endObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        startBlockId,
        b,
        { type: "controlEnd", pairId },
        { objId: endObjId, origin: options.origin },
      );
      if (a === b && seedText.length > 0) {
        insertTextInParagraph(
          ydoc,
          storyId,
          startBlockId,
          a,
          seedText,
          seedAttrs,
          options.origin,
        );
      }
      startObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        startBlockId,
        a,
        { type: "controlStart", pairId, control },
        { objId: startObjId, origin: options.origin },
      );
    } else {
      const ordered = listOrderedStoryBlocks(ydoc, storyId);
      const sIdx = ordered.findIndex((b) => b.blockId === startBlockId);
      const eIdx = ordered.findIndex((b) => b.blockId === endBlockId);
      if (sIdx === -1 || eIdx === -1) {
        throw new Error(
          `Content control paragraphs not indexed in story ${storyId}`,
        );
      }
      const reversed = sIdx > eIdx;
      const firstBlockId = reversed ? endBlockId : startBlockId;
      const firstOffset = reversed ? endOffset : startOffset;
      const firstText = reversed ? endText : startText;
      const lastBlockId = reversed ? startBlockId : endBlockId;
      const lastOffset = reversed ? startOffset : endOffset;
      const lastText = reversed ? startText : endText;

      endObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        lastBlockId,
        clampUtf16Offset(lastText, lastOffset),
        { type: "controlEnd", pairId },
        { objId: endObjId, origin: options.origin },
      );
      startObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        firstBlockId,
        clampUtf16Offset(firstText, firstOffset),
        { type: "controlStart", pairId, control },
        { objId: startObjId, origin: options.origin },
      );
    }
  }, options.origin);

  return { pairId, startObjId, endObjId };
}

function extractControlRangeText(
  ydoc: Y.Doc,
  storyId: string,
  startBlockId: string,
  startOffset: number,
  endBlockId: string,
  endOffset: number,
): string {
  const ordered = listOrderedStoryBlocks(ydoc, storyId);
  const sIdx = ordered.findIndex((b) => b.blockId === startBlockId);
  const eIdx = ordered.findIndex((b) => b.blockId === endBlockId);
  if (sIdx === -1 || eIdx === -1 || eIdx < sIdx) return "";

  const parts: string[] = [];
  for (let i = sIdx; i <= eIdx; i++) {
    const blk = ordered[i];
    if (blk.kind !== "para") continue;
    const from = i === sIdx ? startOffset + 1 : 0;
    const to = i === eIdx ? endOffset : blk.text.length;
    if (to <= from) {
      parts.push("");
      continue;
    }
    let text = "";
    let cursor = 0;
    for (const op of blk.text.toDelta() as WordDocTextDeltaOp[]) {
      if (typeof op.insert === "string") {
        const opEnd = cursor + op.insert.length;
        const sliceStart = Math.max(from, cursor);
        const sliceEnd = Math.min(to, opEnd);
        if (sliceEnd > sliceStart) {
          text += op.insert.slice(sliceStart - cursor, sliceEnd - cursor);
        }
        cursor = opEnd;
      } else {
        cursor += 1;
      }
    }
    parts.push(text);
  }
  return parts.join("\n");
}

export function listContentControls(
  ydoc: Y.Doc,
  storyId?: string,
): WordDocControlRange[] {
  const objects = getWordDocObjects(ydoc);
  const stories = getWordDocStories(ydoc);
  if (!objects || !stories) return [];

  const storyIds: string[] = [];
  if (storyId !== undefined) {
    storyIds.push(storyId);
  } else {
    stories.forEach((_v, k) => storyIds.push(k));
    storyIds.sort((a, b) =>
      a === BODY_STORY_ID ? -1 : b === BODY_STORY_ID ? 1 : a.localeCompare(b),
    );
  }

  const out: WordDocControlRange[] = [];
  for (const sid of storyIds) {
    const openKeyed = new Map<
      string,
      Array<{
        objId: string;
        blockId: string;
        offset: number;
        control: WordDocContentControl;
      }>
    >();
    const openUnkeyed: Array<{
      objId: string;
      blockId: string;
      offset: number;
      control: WordDocContentControl;
    }> = [];

    for (const block of listOrderedStoryBlocks(ydoc, sid)) {
      if (block.kind !== "para") continue;
      let offset = 0;
      for (const op of block.text.toDelta() as WordDocTextDeltaOp[]) {
        if (typeof op.insert === "string") {
          offset += op.insert.length;
        } else if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const objId = op.insert.objId;
          const obj = objects.get(objId);
          if (obj instanceof Y.Map) {
            const type = obj.get("type");
            if (type === "controlStart") {
              const pairId =
                typeof obj.get("pairId") === "string"
                  ? (obj.get("pairId") as string)
                  : "";
              const entry = {
                objId,
                blockId: block.blockId,
                offset,
                control: normalizeContentControl(obj.get("control")),
              };
              if (pairId) {
                const stack = openKeyed.get(pairId) ?? [];
                stack.push(entry);
                openKeyed.set(pairId, stack);
              } else {
                openUnkeyed.push(entry);
              }
            } else if (type === "controlEnd") {
              const pairId =
                typeof obj.get("pairId") === "string"
                  ? (obj.get("pairId") as string)
                  : "";
              const start = pairId
                ? openKeyed.get(pairId)?.pop()
                : openUnkeyed.pop();
              if (start) {
                out.push({
                  pairId: pairId || start.objId,
                  storyId: sid,
                  startObjId: start.objId,
                  endObjId: objId,
                  startBlockId: start.blockId,
                  startOffset: start.offset,
                  endBlockId: block.blockId,
                  endOffset: offset,
                  control: start.control,
                  text: extractControlRangeText(
                    ydoc,
                    sid,
                    start.blockId,
                    start.offset,
                    block.blockId,
                    offset,
                  ),
                });
              }
            }
          }
          offset += 1;
        } else {
          offset += 1;
        }
      }
    }
  }

  return out;
}

export function getContentControl(
  ydoc: Y.Doc,
  startObjId: string,
): WordDocContentControl | null {
  const objects = getWordDocObjects(ydoc);
  const obj = objects?.get(startObjId);
  if (!(obj instanceof Y.Map) || obj.get("type") !== "controlStart") {
    return null;
  }
  return normalizeContentControl(obj.get("control"));
}

const PAIRED_MARKER_INFO = new Map<
  string,
  { readonly family: string; readonly role: "start" | "end" }
>([
  ["controlStart", { family: "control", role: "start" }],
  ["controlEnd", { family: "control", role: "end" }],
  ["fieldStart", { family: "field", role: "start" }],
  ["fieldEnd", { family: "field", role: "end" }],
  ["bookmarkStart", { family: "bookmark", role: "start" }],
  ["bookmarkEnd", { family: "bookmark", role: "end" }],
  ["commentStart", { family: "comment", role: "start" }],
  ["commentEnd", { family: "comment", role: "end" }],
  ["permStart", { family: "perm", role: "start" }],
  ["permEnd", { family: "perm", role: "end" }],
]);

interface ControlRangeInspection {
  readonly nestedLockReason: "sdt_locked" | "content_locked" | null;
  readonly keptObjIds: Set<string>;
}

function classifyControlLockForReplacement(
  lock: WordDocControlLock,
): "sdt_locked" | "content_locked" | null {
  if (!canDeleteControl(lock)) return "sdt_locked";
  if (!canEditControlContent(lock)) return "content_locked";
  return null;
}

function inspectControlWrapLocks(
  controls: unknown,
): "sdt_locked" | "content_locked" | null {
  if (!controls || typeof controls !== "object") return null;
  let worst: "sdt_locked" | "content_locked" | null = null;
  const merge = (reason: "sdt_locked" | "content_locked" | null) => {
    if (reason === "sdt_locked") worst = "sdt_locked";
    else if (reason === "content_locked" && worst === null) {
      worst = "content_locked";
    }
  };
  const checkEntry = (entry: unknown) => {
    const ctrl = normalizeContentControl(entry);
    merge(classifyControlLockForReplacement(ctrl.lock));
  };
  const rec = controls as Record<string, unknown>;
  if (Array.isArray(rec.open)) {
    for (const c of rec.open) checkEntry(c);
  } else if (Array.isArray(controls)) {
    for (const c of controls) checkEntry(c);
  }
  return worst;
}

/**
 * Inspect embeds (and enclosed tables/cells) inside a Content Control span to:
 * 1. Detect any nested locked control (`sdtLocked`, `contentLocked`, or
 *    `sdtContentLocked`, including table/row/cell `ControlWrap.open` and nested
 *    cell `controlStart`s) that would be illegally erased.
 * 2. Identify cross-cutting paired markers (whose partner sits outside the
 *    control span) so `replaceControlInnerContent` preserves them (`control.rs`).
 */
function inspectControlRangeInternals(
  ydoc: Y.Doc,
  range: WordDocControlRange,
): ControlRangeInspection {
  const objects = getWordDocObjects(ydoc);
  const keptObjIds = new Set<string>();
  let nestedLockReason: "sdt_locked" | "content_locked" | null = null;
  if (!objects) return { nestedLockReason, keptObjIds };

  const mergeLock = (reason: "sdt_locked" | "content_locked" | null) => {
    if (reason === "sdt_locked") nestedLockReason = "sdt_locked";
    else if (reason === "content_locked" && nestedLockReason === null) {
      nestedLockReason = "content_locked";
    }
  };

  const ordered = listOrderedStoryBlocks(ydoc, range.storyId);
  const sIdx = ordered.findIndex((b) => b.blockId === range.startBlockId);
  const eIdx = ordered.findIndex((b) => b.blockId === range.endBlockId);
  if (sIdx === -1 || eIdx === -1 || eIdx < sIdx) {
    return { nestedLockReason, keptObjIds };
  }

  interface SpanMarker {
    readonly objId: string;
    readonly family: string;
    readonly role: "start" | "end";
    readonly pairId: string;
  }

  const markersInSpan: SpanMarker[] = [];

  const scanParaRange = (ytext: Y.Text, from: number, to: number): void => {
    let cursor = 0;
    for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
      if (typeof op.insert === "string") {
        cursor += op.insert.length;
      } else {
        if (
          cursor >= from &&
          cursor < to &&
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const objId = op.insert.objId;
          const obj = objects.get(objId);
          if (obj instanceof Y.Map) {
            const type = obj.get("type");
            if (typeof type === "string") {
              if (type === "controlStart") {
                const nested = normalizeContentControl(obj.get("control"));
                mergeLock(classifyControlLockForReplacement(nested.lock));
              }
              const info = PAIRED_MARKER_INFO.get(type);
              if (info) {
                const pairId =
                  typeof obj.get("pairId") === "string"
                    ? (obj.get("pairId") as string)
                    : "";
                markersInSpan.push({
                  objId,
                  family: info.family,
                  role: info.role,
                  pairId,
                });
              }
            }
          }
        }
        cursor += 1;
      }
    }
  };

  const scanEnclosedTable = (
    parentStoryId: string,
    tableBlockId: string,
    visitedStories: Set<string>,
    depth: number,
  ): void => {
    if (depth > WORD_DOC_MAX_TABLE_DEPTH) return;
    const snap = readTableSnapshot(ydoc, parentStoryId, tableBlockId);
    if (!snap) return;
    mergeLock(inspectControlWrapLocks(snap.controls));
    for (const row of snap.rows) {
      mergeLock(inspectControlWrapLocks(row.controls));
      for (const cell of snap.cellsByRow.get(row.rowId) ?? []) {
        mergeLock(inspectControlWrapLocks(cell.controls));
        if (visitedStories.has(cell.storyId)) continue;
        visitedStories.add(cell.storyId);
        for (const cBlk of listOrderedStoryBlocks(ydoc, cell.storyId)) {
          if (cBlk.kind === "para") {
            scanParaRange(cBlk.text, 0, cBlk.text.length);
          } else if (cBlk.kind === "table") {
            scanEnclosedTable(
              cell.storyId,
              cBlk.blockId,
              visitedStories,
              depth + 1,
            );
          }
        }
      }
    }
  };

  const visitedCellStories = new Set<string>();
  for (let i = sIdx; i <= eIdx; i++) {
    const blk = ordered[i];
    if (blk.kind === "table") {
      scanEnclosedTable(range.storyId, blk.blockId, visitedCellStories, 0);
      continue;
    }
    const from = i === sIdx ? range.startOffset + 1 : 0;
    const to = i === eIdx ? range.endOffset : blk.text.length;
    scanParaRange(blk.text, from, to);
  }

  // Match starts and ends occurring strictly within the span; unmatched markers
  // belong to ranges crossing the control boundary and must be kept.
  const openKeyed = new Map<string, SpanMarker[]>();
  const openUnkeyed = new Map<string, SpanMarker[]>();
  const matchedIds = new Set<string>();
  for (const m of markersInSpan) {
    if (m.role === "start") {
      if (m.pairId) {
        const key = `${m.family}:${m.pairId}`;
        const stack = openKeyed.get(key) ?? [];
        stack.push(m);
        openKeyed.set(key, stack);
      } else {
        const stack = openUnkeyed.get(m.family) ?? [];
        stack.push(m);
        openUnkeyed.set(m.family, stack);
      }
    } else {
      const start = m.pairId
        ? openKeyed.get(`${m.family}:${m.pairId}`)?.pop()
        : openUnkeyed.get(m.family)?.pop();
      if (start) {
        matchedIds.add(start.objId);
        matchedIds.add(m.objId);
      }
    }
  }
  for (const m of markersInSpan) {
    if (!matchedIds.has(m.objId)) {
      keptObjIds.add(m.objId);
    }
  }

  return { nestedLockReason, keptObjIds };
}

function deleteRangePreservingEmbeds(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  from: number,
  to: number,
  keptObjIds: ReadonlySet<string>,
  origin: unknown,
): void {
  if (to <= from) return;
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return;

  const keptOffsets: number[] = [];
  let cursor = 0;
  for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
    if (typeof op.insert === "string") {
      cursor += op.insert.length;
    } else {
      if (
        cursor >= from &&
        cursor < to &&
        op.insert &&
        typeof op.insert === "object" &&
        "objId" in op.insert &&
        typeof op.insert.objId === "string" &&
        keptObjIds.has(op.insert.objId)
      ) {
        keptOffsets.push(cursor);
      }
      cursor += 1;
    }
  }

  // Delete contiguous segments from right to left so offsets stay stable.
  let segEnd = to;
  for (let i = keptOffsets.length - 1; i >= 0; i--) {
    const keepPos = keptOffsets[i];
    if (segEnd > keepPos + 1) {
      deleteRangeInParagraph(
        ydoc,
        storyId,
        blockId,
        keepPos + 1,
        segEnd - (keepPos + 1),
        origin,
      );
    }
    segEnd = keepPos;
  }
  if (segEnd > from) {
    deleteRangeInParagraph(ydoc, storyId, blockId, from, segEnd - from, origin);
  }
}

function replaceControlInnerContent(
  ydoc: Y.Doc,
  range: WordDocControlRange,
  nextText: string,
  attrs: WordDocCharProps | undefined,
  keptObjIds: ReadonlySet<string>,
  origin: unknown,
): void {
  const ordered = listOrderedStoryBlocks(ydoc, range.storyId);
  const sIdx = ordered.findIndex((b) => b.blockId === range.startBlockId);
  const eIdx = ordered.findIndex((b) => b.blockId === range.endBlockId);
  if (sIdx === -1 || eIdx === -1 || eIdx < sIdx) return;

  if (sIdx === eIdx) {
    deleteRangePreservingEmbeds(
      ydoc,
      range.storyId,
      range.startBlockId,
      range.startOffset + 1,
      range.endOffset,
      keptObjIds,
      origin,
    );
  } else {
    const startText = getParagraphYText(
      ydoc,
      range.storyId,
      range.startBlockId,
    );
    if (startText && startText.length > range.startOffset + 1) {
      deleteRangePreservingEmbeds(
        ydoc,
        range.storyId,
        range.startBlockId,
        range.startOffset + 1,
        startText.length,
        keptObjIds,
        origin,
      );
    }

    // Rescue any cross-cutting markers sitting in intermediate paragraphs OR
    // enclosed table cells before removing those intermediate blocks.
    const objects = getWordDocObjects(ydoc);
    const rescuedIntermediate: Array<{
      readonly objId: string;
      readonly snapshot: Record<string, unknown>;
      readonly attrs?: Record<string, unknown>;
    }> = [];
    const collectRescuedFromPara = (ytext: Y.Text) => {
      if (!objects) return;
      for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
        if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string" &&
          keptObjIds.has(op.insert.objId)
        ) {
          const rawObj = objects.get(op.insert.objId);
          if (rawObj instanceof Y.Map) {
            rescuedIntermediate.push({
              objId: op.insert.objId,
              snapshot: structuredClone(rawObj.toJSON()) as Record<
                string,
                unknown
              >,
              attrs: op.attributes
                ? (structuredClone(op.attributes) as Record<string, unknown>)
                : undefined,
            });
          }
        }
      }
    };
    const collectRescuedFromTable = (
      parentSid: string,
      tableBlockId: string,
      visited: Set<string>,
      depth: number,
    ) => {
      if (depth > WORD_DOC_MAX_TABLE_DEPTH) return;
      const snap = readTableSnapshot(ydoc, parentSid, tableBlockId);
      if (!snap) return;
      for (const row of snap.rows) {
        for (const cell of snap.cellsByRow.get(row.rowId) ?? []) {
          if (visited.has(cell.storyId)) continue;
          visited.add(cell.storyId);
          for (const cBlk of listOrderedStoryBlocks(ydoc, cell.storyId)) {
            if (cBlk.kind === "para") {
              collectRescuedFromPara(cBlk.text);
            } else if (cBlk.kind === "table") {
              collectRescuedFromTable(
                cell.storyId,
                cBlk.blockId,
                visited,
                depth + 1,
              );
            }
          }
        }
      }
    };
    const visitedTables = new Set<string>();
    for (let i = sIdx + 1; i < eIdx; i++) {
      const blk = ordered[i];
      if (blk.kind === "para") {
        collectRescuedFromPara(blk.text);
      } else if (blk.kind === "table") {
        collectRescuedFromTable(range.storyId, blk.blockId, visitedTables, 0);
      }
      deleteStoryBlock(ydoc, range.storyId, blk.blockId, origin);
    }

    if (rescuedIntermediate.length > 0 && startText && objects) {
      for (const rescued of rescuedIntermediate) {
        if (!(objects.get(rescued.objId) instanceof Y.Map)) {
          const restored = new Y.Map<unknown>();
          for (const [k, v] of Object.entries(rescued.snapshot)) {
            restored.set(k, v);
          }
          objects.set(rescued.objId, restored);
        }
        startText.insertEmbed(
          startText.length,
          { objId: rescued.objId },
          rescued.attrs,
        );
      }
    }

    if (range.endOffset > 0) {
      deleteRangePreservingEmbeds(
        ydoc,
        range.storyId,
        range.endBlockId,
        0,
        range.endOffset,
        keptObjIds,
        origin,
      );
    }

    // Merge endBlockId (starting with kept markers + ControlEnd + trailing
    // text) onto startBlockId so zero stray empty paragraph remains.
    mergeParagraphWithNext(ydoc, range.storyId, range.startBlockId, origin);
  }

  if (nextText.length > 0) {
    insertTextInParagraph(
      ydoc,
      range.storyId,
      range.startBlockId,
      range.startOffset + 1,
      nextText,
      attrs,
      origin,
    );
  }
}

function findControlRange(
  ydoc: Y.Doc,
  storyId: string,
  pairIdOrStartObjId: string,
): WordDocControlRange | null {
  return (
    listContentControls(ydoc, storyId).find(
      (r) =>
        r.pairId === pairIdOrStartObjId || r.startObjId === pairIdOrStartObjId,
    ) ?? null
  );
}

/**
 * Toggle an interactive CheckBox content control, strictly enforcing
 * `ControlLock::can_edit` and preserving `ContentControl.extra` & XML metadata.
 */
export function toggleCheckBoxControl(
  ydoc: Y.Doc,
  storyId: string,
  pairIdOrStartObjId: string,
  checked?: boolean,
  origin?: unknown,
):
  | { readonly ok: true; readonly checked: boolean }
  | {
      readonly ok: false;
      readonly reason:
        "not_found" | "not_checkbox" | "content_locked" | "sdt_locked";
    } {
  const range = findControlRange(ydoc, storyId, pairIdOrStartObjId);
  if (!range) return { ok: false, reason: "not_found" };
  if (range.control.kind.type !== "checkBox") {
    return { ok: false, reason: "not_checkbox" };
  }
  if (!canEditControlContent(range.control.lock)) {
    return { ok: false, reason: "content_locked" };
  }
  const inspection = inspectControlRangeInternals(ydoc, range);
  if (inspection.nestedLockReason) {
    return { ok: false, reason: inspection.nestedLockReason };
  }

  const nextChecked =
    checked !== undefined ? checked : !range.control.kind.checked;
  const nextControl: WordDocContentControl = {
    ...range.control,
    showingPlaceholder: false,
    kind: {
      ...range.control.kind,
      checked: nextChecked,
    },
  };
  const glyph = nextChecked
    ? range.control.kind.checkedChar
    : range.control.kind.uncheckedChar;
  const rawFont = nextChecked
    ? range.control.kind.checkedFont
    : range.control.kind.uncheckedFont;
  const cleanFont = rawFont ? sanitizeWordFontName(rawFont) : null;
  const attrs: WordDocCharProps | undefined = cleanFont
    ? { ...range.control.runProps, symFont: cleanFont }
    : range.control.runProps;

  const objects = getWordDocObjects(ydoc);
  const startObj = objects?.get(range.startObjId);
  if (!(startObj instanceof Y.Map)) {
    return { ok: false, reason: "not_found" };
  }

  ydoc.transact(() => {
    startObj.set("control", structuredClone(nextControl));
    replaceControlInnerContent(
      ydoc,
      range,
      glyph,
      attrs,
      inspection.keptObjIds,
      origin,
    );
  }, origin);

  return { ok: true, checked: nextChecked };
}

/**
 * Set the displayed/selected value of an interactive Dropdown, ComboBox, Date,
 * Plain Text, or Rich Text Content Control. Enforces `ControlLock`, validates
 * DropDown options, honors `temporary` auto-unwrap, and preserves `extra`.
 */
export function setContentControlValue(
  ydoc: Y.Doc,
  storyId: string,
  pairIdOrStartObjId: string,
  rawValue: string,
  options: { readonly fullDate?: string; readonly origin?: unknown } = {},
):
  | { readonly ok: true; readonly value: string; readonly unwrapped: boolean }
  | {
      readonly ok: false;
      readonly reason:
        | "not_found"
        | "content_locked"
        | "sdt_locked"
        | "invalid_option"
        | "unsupported_kind";
    } {
  const range = findControlRange(ydoc, storyId, pairIdOrStartObjId);
  if (!range) return { ok: false, reason: "not_found" };
  if (!canEditControlContent(range.control.lock)) {
    return { ok: false, reason: "content_locked" };
  }
  const inspection = inspectControlRangeInternals(ydoc, range);
  if (inspection.nestedLockReason) {
    return { ok: false, reason: inspection.nestedLockReason };
  }

  const objects = getWordDocObjects(ydoc);
  const startObj = objects?.get(range.startObjId);
  if (!(startObj instanceof Y.Map)) {
    return { ok: false, reason: "not_found" };
  }

  const kind = range.control.kind;
  let displayText: string;
  let nextKind: WordDocControlKind = structuredClone(kind);

  switch (kind.type) {
    case "dropDown": {
      const matched = kind.items.find(
        (item) =>
          (item.value || item.display) === rawValue ||
          item.display === rawValue,
      );
      if (!matched) {
        return { ok: false, reason: "invalid_option" };
      }
      displayText = matched.display || matched.value;
      nextKind = {
        ...kind,
        lastValue: matched.value || matched.display,
      };
      break;
    }
    case "comboBox": {
      const matched = kind.items.find(
        (item) =>
          (item.value || item.display) === rawValue ||
          item.display === rawValue,
      );
      displayText = capControlText(
        matched ? matched.display || matched.value : rawValue,
      );
      nextKind = {
        ...kind,
        lastValue: capControlText(
          matched ? matched.value || matched.display : rawValue,
        ),
      };
      break;
    }
    case "date": {
      displayText = capControlText(rawValue);
      nextKind = {
        ...kind,
        ...(options.fullDate !== undefined
          ? { fullDate: capControlText(options.fullDate) }
          : {}),
      };
      break;
    }
    case "text": {
      const cleaned = kind.multiLine
        ? rawValue
        : rawValue.replace(/[\r\n]+/g, " ");
      displayText = capControlText(cleaned);
      break;
    }
    case "richText": {
      displayText = capControlText(rawValue);
      break;
    }
    default:
      return { ok: false, reason: "unsupported_kind" };
  }

  const nextControl: WordDocContentControl = {
    ...range.control,
    kind: nextKind,
    showingPlaceholder:
      displayText.length === 0 && range.control.placeholderText.length > 0,
  };
  const finalText =
    displayText.length > 0 ? displayText : range.control.placeholderText;
  const shouldUnwrap =
    range.control.temporary &&
    displayText.length > 0 &&
    canDeleteControl(range.control.lock);

  ydoc.transact(() => {
    startObj.set("control", structuredClone(nextControl));
    replaceControlInnerContent(
      ydoc,
      range,
      finalText,
      range.control.runProps,
      inspection.keptObjIds,
      options.origin,
    );
    if (shouldUnwrap) {
      // Re-resolve marker offsets after inner content replacement by unique startObjId.
      const updated = findControlRange(ydoc, storyId, range.startObjId);
      if (updated) {
        deleteInlineEmbedAtOffset(
          ydoc,
          updated.storyId,
          updated.endBlockId,
          updated.endOffset,
          options.origin,
        );
        deleteInlineEmbedAtOffset(
          ydoc,
          updated.storyId,
          updated.startBlockId,
          updated.startOffset,
          options.origin,
        );
      }
    }
  }, options.origin);

  return { ok: true, value: displayText, unwrapped: shouldUnwrap };
}

/**
 * Update Content Control metadata (`title`, `tag`, `lock`, `placeholderText`,
 * `temporary`, dropdown/combobox `items`, `dateFormat`, `multiLine`) while
 * preserving `extra`, `rprXml`, `endPrXml`, `formSize`, `formRaise`, `formXml`.
 */
export function updateContentControlProps(
  ydoc: Y.Doc,
  startObjId: string,
  patch: {
    readonly title?: string;
    readonly tag?: string;
    readonly lock?: WordDocControlLock;
    readonly placeholderText?: string;
    readonly temporary?: boolean;
    readonly items?: readonly WordDocControlListItem[];
    readonly dateFormat?: string;
    readonly multiLine?: boolean;
    readonly origin?: unknown;
  },
): WordDocContentControl | null {
  const objects = getWordDocObjects(ydoc);
  const startObj = objects?.get(startObjId);
  if (!(startObj instanceof Y.Map) || startObj.get("type") !== "controlStart") {
    return null;
  }

  const current = normalizeContentControl(startObj.get("control"));
  const next: WordDocContentControl = structuredClone(current);

  if (patch.title !== undefined) next.title = capControlText(patch.title);
  if (patch.tag !== undefined) next.tag = capControlText(patch.tag);
  if (patch.lock !== undefined && VALID_CONTROL_LOCKS.has(patch.lock)) {
    next.lock = patch.lock;
  }
  if (patch.placeholderText !== undefined) {
    next.placeholderText = capControlText(patch.placeholderText);
  }
  if (patch.temporary !== undefined) {
    next.temporary = patch.temporary;
  }
  if (
    patch.items !== undefined &&
    (next.kind.type === "dropDown" || next.kind.type === "comboBox")
  ) {
    next.kind = { ...next.kind, items: normalizeListItems(patch.items) };
  }
  if (patch.dateFormat !== undefined && next.kind.type === "date") {
    next.kind = { ...next.kind, format: capControlText(patch.dateFormat) };
  }
  if (patch.multiLine !== undefined && next.kind.type === "text") {
    next.kind = { ...next.kind, multiLine: patch.multiLine };
  }

  ydoc.transact(() => {
    startObj.set("control", next);
  }, patch.origin);

  return next;
}

/**
 * Remove a Content Control (and optionally its inner content), strictly
 * honoring `ControlLock::can_delete`.
 */
export function deleteContentControl(
  ydoc: Y.Doc,
  storyId: string,
  pairIdOrStartObjId: string,
  options: { readonly keepContent?: boolean; readonly origin?: unknown } = {},
):
  | { readonly ok: true }
  | {
      readonly ok: false;
      readonly reason: "not_found" | "sdt_locked" | "content_locked";
    } {
  const range = findControlRange(ydoc, storyId, pairIdOrStartObjId);
  if (!range) return { ok: false, reason: "not_found" };
  if (!canDeleteControl(range.control.lock)) {
    return { ok: false, reason: "sdt_locked" };
  }
  if (!options.keepContent && !canEditControlContent(range.control.lock)) {
    return { ok: false, reason: "content_locked" };
  }
  const inspection = options.keepContent
    ? null
    : inspectControlRangeInternals(ydoc, range);
  if (inspection?.nestedLockReason) {
    return { ok: false, reason: inspection.nestedLockReason };
  }

  ydoc.transact(() => {
    if (!options.keepContent && inspection) {
      replaceControlInnerContent(
        ydoc,
        range,
        "",
        undefined,
        inspection.keptObjIds,
        options.origin,
      );
    }
    const current = findControlRange(ydoc, storyId, range.startObjId);
    if (!current) return;
    deleteInlineEmbedAtOffset(
      ydoc,
      current.storyId,
      current.endBlockId,
      current.endOffset,
      options.origin,
    );
    deleteInlineEmbedAtOffset(
      ydoc,
      current.storyId,
      current.startBlockId,
      current.startOffset,
      options.origin,
    );
  }, options.origin);

  return { ok: true };
}

export function getTextBoxPlainText(
  ydoc: Y.Doc,
  textboxStoryId: string,
): string {
  const blocks = listOrderedStoryBlocks(ydoc, textboxStoryId);
  return blocks
    .filter((b) => b.kind === "para")
    .map((b) => extractParagraphText(ydoc, textboxStoryId, b.blockId, "final"))
    .join("\n");
}

/**
 * Matches `craft_wordmodel::control::ControlKind::takes_typing`: typed text
 * may enter controls other than check boxes, drop-down lists, and pictures.
 */
export function controlKindTakesTyping(kind: WordDocControlKind): boolean {
  return (
    kind.type !== "checkBox" &&
    kind.type !== "dropDown" &&
    kind.type !== "picture"
  );
}

interface StoryPointPos {
  readonly blockIdx: number;
  readonly offset: number;
}

function compareStoryPos(a: StoryPointPos, b: StoryPointPos): number {
  if (a.blockIdx !== b.blockIdx) return a.blockIdx - b.blockIdx;
  return a.offset - b.offset;
}

/**
 * Check whether an interactive canvas edit (`insert`, `insertParagraph`, or
 * `delete`) over `[startBlockId:startOffset .. endBlockId:endOffset]` violates
 * any enclosing or touched Content Control's `ControlLock` or kind rules.
 */
export function checkControlRangeEditability(
  ydoc: Y.Doc,
  storyId: string,
  startBlockId: string,
  startOffset: number,
  endBlockId: string,
  endOffset: number,
  mode: "insert" | "insertParagraph" | "delete",
):
  | { readonly allowed: true }
  | {
      readonly allowed: false;
      readonly reason:
        | "content_locked"
        | "sdt_locked"
        | "non_typing_control"
        | "single_line_control"
        | "partial_control_boundary";
    } {
  const controls = listContentControls(ydoc, storyId);
  if (controls.length === 0) return { allowed: true };

  const ordered = listOrderedStoryBlocks(ydoc, storyId);
  const blockIndexById = new Map<string, number>();
  ordered.forEach((b, idx) => blockIndexById.set(b.blockId, idx));

  const rawStartIdx = blockIndexById.get(startBlockId);
  const rawEndIdx = blockIndexById.get(endBlockId);
  if (rawStartIdx === undefined || rawEndIdx === undefined) {
    return { allowed: true };
  }

  let selStart: StoryPointPos = { blockIdx: rawStartIdx, offset: startOffset };
  let selEnd: StoryPointPos = { blockIdx: rawEndIdx, offset: endOffset };
  if (compareStoryPos(selStart, selEnd) > 0) {
    [selStart, selEnd] = [selEnd, selStart];
  }
  const isCollapsed = compareStoryPos(selStart, selEnd) === 0;

  for (const range of controls) {
    const rsIdx = blockIndexById.get(range.startBlockId);
    const reIdx = blockIndexById.get(range.endBlockId);
    if (rsIdx === undefined || reIdx === undefined) continue;

    const markerStart: StoryPointPos = {
      blockIdx: rsIdx,
      offset: range.startOffset,
    };
    const innerStart: StoryPointPos = {
      blockIdx: rsIdx,
      offset: range.startOffset + 1,
    };
    const markerEnd: StoryPointPos = {
      blockIdx: reIdx,
      offset: range.endOffset,
    };
    const afterEnd: StoryPointPos = {
      blockIdx: reIdx,
      offset: range.endOffset + 1,
    };

    const caretInsideInner =
      compareStoryPos(selStart, innerStart) >= 0 &&
      compareStoryPos(selStart, markerEnd) <= 0;
    const rangeOverlapsInner =
      !isCollapsed &&
      compareStoryPos(selStart, markerEnd) < 0 &&
      compareStoryPos(selEnd, innerStart) > 0;
    const touchesStartMarker =
      !isCollapsed &&
      compareStoryPos(selStart, markerStart) <= 0 &&
      compareStoryPos(selEnd, innerStart) >= 0;
    const touchesEndMarker =
      !isCollapsed &&
      compareStoryPos(selStart, markerEnd) <= 0 &&
      compareStoryPos(selEnd, afterEnd) >= 0;
    const spansWholeControl = touchesStartMarker && touchesEndMarker;
    const touchesSingleBoundaryOnly =
      !isCollapsed && touchesStartMarker !== touchesEndMarker;

    if (mode === "delete" || !isCollapsed) {
      if (
        (touchesStartMarker || touchesEndMarker) &&
        !canDeleteControl(range.control.lock)
      ) {
        return { allowed: false, reason: "sdt_locked" };
      }
      if (rangeOverlapsInner && !canEditControlContent(range.control.lock)) {
        return { allowed: false, reason: "content_locked" };
      }
      // Prevent multi-character range deletions/replacements from deleting only
      // one half of a paired controlStart/controlEnd marker and orphaning its partner.
      if (
        touchesSingleBoundaryOnly &&
        !(
          mode === "delete" &&
          selStart.blockIdx === selEnd.blockIdx &&
          selEnd.offset - selStart.offset === 1
        )
      ) {
        return { allowed: false, reason: "partial_control_boundary" };
      }
      if (
        rangeOverlapsInner &&
        !spansWholeControl &&
        !controlKindTakesTyping(range.control.kind)
      ) {
        return { allowed: false, reason: "non_typing_control" };
      }
    }

    if (mode === "insert" || mode === "insertParagraph") {
      if (spansWholeControl) {
        // Replacing the entire unlocked & content-editable control removes it cleanly.
        continue;
      }
      const insertsIntoInner = isCollapsed
        ? caretInsideInner
        : rangeOverlapsInner || caretInsideInner;
      if (insertsIntoInner) {
        if (!canEditControlContent(range.control.lock)) {
          return { allowed: false, reason: "content_locked" };
        }
        if (!controlKindTakesTyping(range.control.kind)) {
          return { allowed: false, reason: "non_typing_control" };
        }
        if (
          mode === "insertParagraph" &&
          range.control.kind.type === "text" &&
          !range.control.kind.multiLine
        ) {
          return { allowed: false, reason: "single_line_control" };
        }
      }
    }
  }

  return { allowed: true };
}

/**
 * When direct canvas typing lands inside an editable Content Control that is
 * displaying its placeholder text and/or marked `temporary`, clear the
 * placeholder atomically, flip `showingPlaceholder` to `false`, and unwrap
 * `temporary` controls when allowed by `ControlLock`.
 */
export function prepareEditableControlForDirectTyping(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  offset: number,
  origin?: unknown,
): { readonly blockId: string; readonly offset: number } | null {
  const controls = listContentControls(ydoc, storyId);
  if (controls.length === 0) return null;

  const ordered = listOrderedStoryBlocks(ydoc, storyId);
  const blockIndexById = new Map<string, number>();
  ordered.forEach((b, idx) => blockIndexById.set(b.blockId, idx));
  const ptIdx = blockIndexById.get(blockId);
  if (ptIdx === undefined) return null;
  const pt: StoryPointPos = { blockIdx: ptIdx, offset };

  // `listContentControls` emits ranges in close-order (innermost first).
  let target: WordDocControlRange | null = null;
  for (const range of controls) {
    const needsPlaceholderClear = range.control.showingPlaceholder;
    const needsTemporaryUnwrap =
      range.control.temporary && canDeleteControl(range.control.lock);
    if (
      (!needsPlaceholderClear && !needsTemporaryUnwrap) ||
      !canEditControlContent(range.control.lock) ||
      !controlKindTakesTyping(range.control.kind)
    ) {
      continue;
    }
    const rsIdx = blockIndexById.get(range.startBlockId);
    const reIdx = blockIndexById.get(range.endBlockId);
    if (rsIdx === undefined || reIdx === undefined) continue;
    const innerStart: StoryPointPos = {
      blockIdx: rsIdx,
      offset: range.startOffset + 1,
    };
    const markerEnd: StoryPointPos = {
      blockIdx: reIdx,
      offset: range.endOffset,
    };
    if (
      compareStoryPos(pt, innerStart) >= 0 &&
      compareStoryPos(pt, markerEnd) <= 0
    ) {
      target = range;
      break;
    }
  }
  if (!target) return null;

  const objects = getWordDocObjects(ydoc);
  const startObj = objects?.get(target.startObjId);
  if (!(startObj instanceof Y.Map)) return null;

  const clearingPlaceholder = target.control.showingPlaceholder;
  const shouldUnwrap =
    target.control.temporary && canDeleteControl(target.control.lock);

  const inspection = clearingPlaceholder
    ? inspectControlRangeInternals(ydoc, target)
    : null;
  if (inspection?.nestedLockReason) return null;

  const nextControl: WordDocContentControl = {
    ...target.control,
    showingPlaceholder: false,
  };

  ydoc.transact(() => {
    startObj.set("control", structuredClone(nextControl));
    if (clearingPlaceholder && inspection) {
      replaceControlInnerContent(
        ydoc,
        target,
        "",
        undefined,
        inspection.keptObjIds,
        origin,
      );
    }
    if (shouldUnwrap) {
      const updated = findControlRange(ydoc, storyId, target.startObjId);
      if (updated) {
        deleteInlineEmbedAtOffset(
          ydoc,
          updated.storyId,
          updated.endBlockId,
          updated.endOffset,
          origin,
        );
        deleteInlineEmbedAtOffset(
          ydoc,
          updated.storyId,
          updated.startBlockId,
          updated.startOffset,
          origin,
        );
      }
    }
  }, origin);

  if (clearingPlaceholder) {
    return {
      blockId: target.startBlockId,
      offset: shouldUnwrap ? target.startOffset : target.startOffset + 1,
    };
  }
  if (
    shouldUnwrap &&
    blockId === target.startBlockId &&
    offset > target.startOffset
  ) {
    return {
      blockId,
      offset: Math.max(target.startOffset, offset - 1),
    };
  }
  return { blockId, offset };
}
