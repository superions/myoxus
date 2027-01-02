// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import { pruneUnreferencedSvgPointers } from "./image-ops";
import {
  linkSectionHeaderFooterStory,
  listDocumentSections,
  resolveEffectiveHeaderFooterStoryId,
  unlinkSectionHeaderFooterStory,
  updateSectionPageSetup,
  type TextDocHeaderFooterKind,
  type TextDocHeaderFooterSlot,
  type TextDocNoteProps,
} from "./section-ops";
import {
  BODY_STORY_ID,
  CELL_STORY_PREFIX,
  clampUtf16Offset,
  createTextDocId,
  deleteInlineEmbedAtOffset,
  deleteStoryBlock,
  ENDNOTE_STORY_PREFIX,
  ensureTextDocRoot,
  extractStoryText,
  FOOTER_STORY_PREFIX,
  FOOTNOTE_STORY_PREFIX,
  generateWordOrderKeyBetween,
  getParagraphYText,
  getStoryMap,
  getTextDocMeta,
  getTextDocObjects,
  getTextDocStories,
  HEADER_STORY_PREFIX,
  insertInlineObjectInParagraph,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  readMapField,
  TEXTBOX_STORY_PREFIX,
  toPlainObject,
  type TextDocCharProps,
  type TextDocStoryKind,
  type TextDocTextDeltaOp,
  TEXT_DOC_MAX_TABLE_DEPTH,
} from "./story-ops";
import { readTableSnapshot } from "./table-ops";

export type TextDocNoteKind = "footnote" | "endnote";

export interface TextDocHeaderFooterSlotState {
  readonly ownStoryId: string | null;
  readonly effectiveStoryId: string | null;
  readonly linkedToPrevious: boolean;
}

export interface TextDocHeaderFooterConfig {
  readonly sectionIndex: number;
  readonly titlePage: boolean;
  readonly evenOddHeaders: boolean;
  readonly pageNumStart: number | null;
  readonly pageNumFormat: string;
  readonly headers: Readonly<
    Record<TextDocHeaderFooterSlot, TextDocHeaderFooterSlotState>
  >;
  readonly footers: Readonly<
    Record<TextDocHeaderFooterSlot, TextDocHeaderFooterSlotState>
  >;
}

export interface TextDocNoteRefEntry {
  readonly objId: string;
  readonly noteKind: TextDocNoteKind;
  readonly storyId: string;
  readonly anchorStoryId: string;
  readonly anchorBlockId: string;
  readonly anchorOffset: number;
  readonly custom: string;
  readonly ordinal: number;
  readonly displayNumber: string;
  readonly previewText: string;
}

export interface InsertWordNoteOptions {
  readonly initialText?: string;
  readonly custom?: string;
  readonly storyId?: string;
  readonly objId?: string;
  readonly noteBlockId?: string;
  readonly origin?: unknown;
}

export interface InsertWordNoteResult {
  readonly objId: string;
  readonly storyId: string;
  readonly noteBlockId: string;
  readonly offset: number;
}

export type TextDocPageNumberPreset = "page" | "pageOfTotal";

const CHICAGO_MARKS = ["*", "\u2020", "\u2021", "\u00A7"] as const;
const MAX_NOTE_START = 32_767;
const MAX_CHICAGO_REPEAT = 10;
const MAX_ALPHA_REPEAT = 10;

function toRoman(num: number): string {
  if (num <= 0 || num >= 4000) return String(num);
  const table: ReadonlyArray<[number, string]> = [
    [1000, "M"],
    [900, "CM"],
    [500, "D"],
    [400, "CD"],
    [100, "C"],
    [90, "XC"],
    [50, "L"],
    [40, "XL"],
    [10, "X"],
    [9, "IX"],
    [5, "V"],
    [4, "IV"],
    [1, "I"],
  ];
  let rem = num;
  let out = "";
  for (const [val, sym] of table) {
    while (rem >= val) {
      out += sym;
      rem -= val;
    }
  }
  return out;
}

function toAlpha(num: number): string {
  if (num <= 0 || !Number.isFinite(num)) return String(num);
  const idx = (num - 1) % 26;
  const repeat = Math.min(MAX_ALPHA_REPEAT, Math.floor((num - 1) / 26) + 1);
  return String.fromCharCode(65 + idx).repeat(repeat);
}

/**
 * Format a 1-based footnote/endnote ordinal according to OOXML `ST_NumberFormat`.
 */
export function formatNoteOrdinal(
  ordinal: number,
  numFmt: string = "decimal",
): string {
  const n = Number.isFinite(ordinal) ? Math.max(1, Math.floor(ordinal)) : 1;
  switch (numFmt) {
    case "lowerRoman":
      return toRoman(n).toLowerCase();
    case "upperRoman":
      return toRoman(n);
    case "lowerLetter":
      return toAlpha(n).toLowerCase();
    case "upperLetter":
      return toAlpha(n);
    case "chicago": {
      const mark = CHICAGO_MARKS[(n - 1) % CHICAGO_MARKS.length];
      const repeat = Math.min(
        MAX_CHICAGO_REPEAT,
        Math.floor((n - 1) / CHICAGO_MARKS.length) + 1,
      );
      return mark.repeat(repeat);
    }
    default:
      return String(n);
  }
}

function readSettingsObject(ydoc: Y.Doc): Record<string, unknown> {
  const meta = getTextDocMeta(ydoc);
  if (!meta) return {};
  return toPlainObject(meta.get("settings")) ?? {};
}

function writeSettingsObject(
  ydoc: Y.Doc,
  settings: Record<string, unknown>,
): void {
  const meta = getTextDocMeta(ydoc);
  if (!meta) return;
  meta.set("settings", structuredClone(settings));
}

function buildSlotState(
  ydoc: Y.Doc,
  sectionIndex: number,
  ownStoryId: string | undefined,
  kind: TextDocHeaderFooterKind,
  slot: TextDocHeaderFooterSlot,
): TextDocHeaderFooterSlotState {
  const own = ownStoryId ?? null;
  const effective = resolveEffectiveHeaderFooterStoryId(
    ydoc,
    sectionIndex,
    kind,
    slot,
  );
  return {
    ownStoryId: own,
    effectiveStoryId: effective,
    linkedToPrevious: sectionIndex > 0 && own === null,
  };
}

/**
 * Read the complete Header & Footer configuration for `sectionIndex`, including
 * own vs inherited ("Link to Previous") slots, `titlePage`, `evenOddHeaders`,
 * and page numbering settings.
 */
export function getHeaderFooterConfig(
  ydoc: Y.Doc,
  sectionIndex: number,
): TextDocHeaderFooterConfig | null {
  const sections = listDocumentSections(ydoc);
  const section = sections[sectionIndex];
  if (!section) return null;

  const settings = readSettingsObject(ydoc);
  const evenOddHeaders = Boolean(settings.evenOddHeaders);

  return {
    sectionIndex,
    titlePage: section.props.titlePage,
    evenOddHeaders,
    pageNumStart: section.props.pageNumStart,
    pageNumFormat: section.props.pageNumFormat,
    headers: {
      default: buildSlotState(
        ydoc,
        sectionIndex,
        section.props.headers.default,
        "header",
        "default",
      ),
      first: buildSlotState(
        ydoc,
        sectionIndex,
        section.props.headers.first,
        "header",
        "first",
      ),
      even: buildSlotState(
        ydoc,
        sectionIndex,
        section.props.headers.even,
        "header",
        "even",
      ),
    },
    footers: {
      default: buildSlotState(
        ydoc,
        sectionIndex,
        section.props.footers.default,
        "footer",
        "default",
      ),
      first: buildSlotState(
        ydoc,
        sectionIndex,
        section.props.footers.first,
        "footer",
        "first",
      ),
      even: buildSlotState(
        ydoc,
        sectionIndex,
        section.props.footers.even,
        "footer",
        "even",
      ),
    },
  };
}

const PAIRED_MARKER_FAMILY = new Map<string, string>([
  ["fieldStart", "field"],
  ["fieldEnd", "field"],
  ["controlStart", "control"],
  ["controlEnd", "control"],
  ["bookmarkStart", "bookmark"],
  ["bookmarkEnd", "bookmark"],
  ["commentStart", "comment"],
  ["commentEnd", "comment"],
  ["permStart", "perm"],
  ["permEnd", "perm"],
]);

function cloneYjsValueToPlain(value: unknown): unknown {
  if (value instanceof Y.Map) {
    return structuredClone(value.toJSON());
  }
  if (value instanceof Y.Array) {
    return structuredClone(value.toJSON());
  }
  if (value instanceof Y.Text) {
    return value.toString();
  }
  return structuredClone(value);
}

function collectExistingBookmarkNames(ydoc: Y.Doc): Set<string> {
  const names = new Set<string>();
  const objects = getTextDocObjects(ydoc);
  objects?.forEach((rawObj) => {
    if (!(rawObj instanceof Y.Map)) return;
    const type = rawObj.get("type");
    if (type === "bookmarkStart" || type === "bookmarkEnd") {
      const name = rawObj.get("name");
      if (typeof name === "string" && name.trim().length > 0) {
        names.add(name.trim().toLowerCase());
      }
    }
  });
  return names;
}

function allocateUniqueBookmarkName(
  base: string,
  usedLower: Set<string>,
): string {
  const clean = base.trim() || "Bookmark";
  if (!usedLower.has(clean.toLowerCase())) {
    usedLower.add(clean.toLowerCase());
    return clean;
  }
  for (let i = 2; i < 10_000; i++) {
    const suffix = `_${i}`;
    const candidate = `${clean.slice(0, Math.max(1, 40 - suffix.length))}${suffix}`;
    if (!usedLower.has(candidate.toLowerCase())) {
      usedLower.add(candidate.toLowerCase());
      return candidate;
    }
  }
  const fallback = `bm_${createTextDocId().replace(/-/g, "").slice(0, 12)}`;
  usedLower.add(fallback.toLowerCase());
  return fallback;
}

interface StoryCloneState {
  readonly pairIdRemap: Map<string, string>;
  readonly bookmarkNameRemap: Map<string, string>;
  readonly usedBookmarkNames: Set<string>;
  readonly textboxStoryRemap: Map<string, string>;
  readonly clonedTextboxStories: string[];
}

function cloneNestedGroupObject(
  ydoc: Y.Doc,
  rawObj: unknown,
  state: StoryCloneState,
  depth: number,
): unknown {
  const plain = cloneYjsValueToPlain(rawObj);
  if (!plain || typeof plain !== "object" || depth > 16) return plain;
  const rec = plain as Record<string, unknown>;
  if (rec.type === "shape" && typeof rec.storyId === "string") {
    const srcSid = rec.storyId;
    if (srcSid.startsWith(TEXTBOX_STORY_PREFIX) && getStoryMap(ydoc, srcSid)) {
      let mapped = state.textboxStoryRemap.get(srcSid);
      if (!mapped) {
        mapped = `${TEXTBOX_STORY_PREFIX}${createTextDocId()}`;
        state.textboxStoryRemap.set(srcSid, mapped);
        cloneStoryContent(ydoc, srcSid, mapped, "textbox", state, depth + 1);
        state.clonedTextboxStories.push(mapped);
      }
      rec.storyId = mapped;
    }
  } else if (rec.type === "group" && Array.isArray(rec.children)) {
    for (const child of rec.children) {
      if (child && typeof child === "object" && "obj" in child) {
        const c = child as Record<string, unknown>;
        c.obj = cloneNestedGroupObject(ydoc, c.obj, state, depth + 1);
      }
    }
  }
  return rec;
}

function cloneTableBlock(
  ydoc: Y.Doc,
  rawTableMap: Y.Map<unknown>,
  order: string,
  state: StoryCloneState,
  depth: number,
): Y.Map<unknown> {
  const tableMap = new Y.Map<unknown>();
  tableMap.set("order", order);
  tableMap.set("kind", "table");

  const props = rawTableMap.get("props");
  if (props !== undefined) {
    tableMap.set("props", cloneYjsValueToPlain(props));
  }
  const controls = rawTableMap.get("controls");
  if (controls !== undefined) {
    tableMap.set("controls", cloneYjsValueToPlain(controls));
  }

  const rawCols = rawTableMap.get("gridCols");
  const newCols = new Y.Map<unknown>();
  if (rawCols instanceof Y.Map) {
    rawCols.forEach((v, k) => {
      newCols.set(k, cloneYjsValueToPlain(v));
    });
  }
  tableMap.set("gridCols", newCols);

  const rawRows = rawTableMap.get("rows");
  const newRows = new Y.Map<unknown>();
  if (rawRows instanceof Y.Map) {
    rawRows.forEach((v, k) => {
      newRows.set(k, cloneYjsValueToPlain(v));
    });
  }
  tableMap.set("rows", newRows);

  const rawCells = rawTableMap.get("cells");
  const newCells = new Y.Map<unknown>();
  if (rawCells instanceof Y.Map) {
    rawCells.forEach((rawCell, key) => {
      const cellPlain = cloneYjsValueToPlain(rawCell);
      if (cellPlain && typeof cellPlain === "object") {
        const rec = cellPlain as Record<string, unknown>;
        if (typeof rec.storyId === "string" && getStoryMap(ydoc, rec.storyId)) {
          const freshCellStoryId = `${CELL_STORY_PREFIX}${createTextDocId()}`;
          cloneStoryContent(
            ydoc,
            rec.storyId,
            freshCellStoryId,
            "cell",
            state,
            depth + 1,
          );
          rec.storyId = freshCellStoryId;
        }
        newCells.set(key, rec);
      }
    });
  }
  tableMap.set("cells", newCells);
  return tableMap;
}

function cloneStoryContent(
  ydoc: Y.Doc,
  sourceStoryId: string,
  targetStoryId: string,
  kind: TextDocStoryKind,
  state: StoryCloneState,
  depth = 0,
): void {
  if (depth > TEXT_DOC_MAX_TABLE_DEPTH + 4) return;
  const stories = getTextDocStories(ydoc);
  const objects = getTextDocObjects(ydoc);
  if (!stories || !objects) return;

  const sourceStory = getStoryMap(ydoc, sourceStoryId);
  const sourceBlocksMap =
    sourceStory?.get("blocks") instanceof Y.Map
      ? (sourceStory.get("blocks") as Y.Map<unknown>)
      : undefined;
  const sourceBlocks = listOrderedStoryBlocks(ydoc, sourceStoryId);

  const targetStory = new Y.Map<unknown>();
  targetStory.set("kind", kind);
  const partBody = sourceStory?.get("partBody");
  if (partBody !== undefined) {
    targetStory.set("partBody", cloneYjsValueToPlain(partBody));
  }
  const targetBlocks = new Y.Map<unknown>();

  let prevOrder: string | null = null;
  let added = 0;

  for (const blk of sourceBlocks) {
    const order = generateWordOrderKeyBetween(prevOrder, null);
    prevOrder = order;
    if (blk.kind === "table") {
      const rawTable = sourceBlocksMap?.get(blk.blockId);
      if (rawTable instanceof Y.Map) {
        const clonedTable = cloneTableBlock(
          ydoc,
          rawTable,
          order,
          state,
          depth,
        );
        targetBlocks.set(createTextDocId(), clonedTable);
        added += 1;
      }
      continue;
    }

    const paraMap = new Y.Map<unknown>();
    paraMap.set("order", order);
    paraMap.set("kind", "para");
    if (blk.props) paraMap.set("props", structuredClone(blk.props));
    if (blk.mark) paraMap.set("mark", structuredClone(blk.mark));
    const newText = new Y.Text();
    let offset = 0;
    for (const op of blk.text.toDelta() as TextDocTextDeltaOp[]) {
      const attrs = op.attributes
        ? (structuredClone(op.attributes) as Record<string, unknown>)
        : undefined;
      if (typeof op.insert === "string") {
        newText.insert(offset, op.insert, attrs);
        offset += op.insert.length;
      } else if (op.insert && typeof op.insert === "object") {
        if ("objId" in op.insert && typeof op.insert.objId === "string") {
          const srcObj = objects.get(op.insert.objId);
          if (srcObj instanceof Y.Map) {
            const newObjId = createTextDocId();
            const clonedObj = new Y.Map<unknown>();
            const objType =
              typeof srcObj.get("type") === "string"
                ? (srcObj.get("type") as string)
                : "";
            srcObj.forEach((v, k) => {
              clonedObj.set(k, cloneYjsValueToPlain(v));
            });

            // Remap paired marker pairIds (and deduplicate bookmark names) so
            // cloned stories never collide with the source story.
            const family = PAIRED_MARKER_FAMILY.get(objType);
            if (family) {
              const oldPairId = clonedObj.get("pairId");
              if (typeof oldPairId === "string" && oldPairId.length > 0) {
                const mapKey = `${family}:${oldPairId}`;
                let mappedPair = state.pairIdRemap.get(mapKey);
                if (!mappedPair) {
                  mappedPair = createTextDocId();
                  state.pairIdRemap.set(mapKey, mappedPair);
                }
                clonedObj.set("pairId", mappedPair);

                if (family === "bookmark") {
                  const oldName =
                    typeof clonedObj.get("name") === "string"
                      ? (clonedObj.get("name") as string)
                      : "";
                  let mappedName = state.bookmarkNameRemap.get(mapKey);
                  if (!mappedName) {
                    mappedName = allocateUniqueBookmarkName(
                      oldName,
                      state.usedBookmarkNames,
                    );
                    state.bookmarkNameRemap.set(mapKey, mappedName);
                  }
                  clonedObj.set("name", mappedName);
                }
              } else if (family === "bookmark") {
                const oldName =
                  typeof clonedObj.get("name") === "string"
                    ? (clonedObj.get("name") as string)
                    : "";
                const nameKey = `unkeyed:${oldName.toLowerCase()}`;
                let mappedName = state.bookmarkNameRemap.get(nameKey);
                if (!mappedName) {
                  mappedName = allocateUniqueBookmarkName(
                    oldName,
                    state.usedBookmarkNames,
                  );
                  state.bookmarkNameRemap.set(nameKey, mappedName);
                }
                clonedObj.set("name", mappedName);
              }
            }

            // Deep-clone referenced textbox:* stories for shapes & groups.
            if (objType === "shape") {
              const srcTb = clonedObj.get("storyId");
              if (
                typeof srcTb === "string" &&
                srcTb.startsWith(TEXTBOX_STORY_PREFIX) &&
                getStoryMap(ydoc, srcTb)
              ) {
                let mappedTb = state.textboxStoryRemap.get(srcTb);
                if (!mappedTb) {
                  mappedTb = `${TEXTBOX_STORY_PREFIX}${createTextDocId()}`;
                  state.textboxStoryRemap.set(srcTb, mappedTb);
                  cloneStoryContent(
                    ydoc,
                    srcTb,
                    mappedTb,
                    "textbox",
                    state,
                    depth + 1,
                  );
                  state.clonedTextboxStories.push(mappedTb);
                }
                clonedObj.set("storyId", mappedTb);
              }
            } else if (objType === "group") {
              const rawChildren = clonedObj.get("children");
              if (Array.isArray(rawChildren)) {
                for (const child of rawChildren) {
                  if (child && typeof child === "object" && "obj" in child) {
                    const c = child as Record<string, unknown>;
                    c.obj = cloneNestedGroupObject(
                      ydoc,
                      c.obj,
                      state,
                      depth + 1,
                    );
                  }
                }
                clonedObj.set("children", rawChildren);
              }
            }

            objects.set(newObjId, clonedObj);
            newText.insertEmbed(offset, { objId: newObjId }, attrs);
            offset += 1;
          }
        } else if ("kind" in op.insert && op.insert.kind === "break") {
          newText.insertEmbed(offset, structuredClone(op.insert), attrs);
          offset += 1;
        }
      }
    }
    paraMap.set("text", newText);
    targetBlocks.set(createTextDocId(), paraMap);
    added += 1;
  }

  if (added === 0) {
    const paraMap = new Y.Map<unknown>();
    paraMap.set("order", generateWordOrderKeyBetween(null, null));
    paraMap.set("kind", "para");
    paraMap.set("text", new Y.Text(""));
    targetBlocks.set(createTextDocId(), paraMap);
  }

  targetStory.set("blocks", targetBlocks);
  stories.set(targetStoryId, targetStory);

  // At top level of clone, remap or clear `nextStoryId` on cloned textboxes so
  // they never link back into the source story's textboxes.
  if (depth === 0) {
    for (const clonedTbId of state.clonedTextboxStories) {
      const tbStory = stories.get(clonedTbId);
      if (!(tbStory instanceof Y.Map)) continue;
      const body = toPlainObject(tbStory.get("partBody"));
      if (!body || typeof body.nextStoryId !== "string") continue;
      const remapped = state.textboxStoryRemap.get(body.nextStoryId);
      if (remapped) {
        body.nextStoryId = remapped;
        tbStory.set("partBody", body);
      } else {
        delete body.nextStoryId;
        if (Object.keys(body).length === 0) {
          tbStory.delete("partBody");
        } else {
          tbStory.set("partBody", body);
        }
      }
    }
  }
}

function cloneHeaderFooterStory(
  ydoc: Y.Doc,
  sourceStoryId: string,
  targetStoryId: string,
  kind: TextDocHeaderFooterKind,
): void {
  const state: StoryCloneState = {
    pairIdRemap: new Map(),
    bookmarkNameRemap: new Map(),
    usedBookmarkNames: collectExistingBookmarkNames(ydoc),
    textboxStoryRemap: new Map(),
    clonedTextboxStories: [],
  };
  cloneStoryContent(ydoc, sourceStoryId, targetStoryId, kind, state, 0);
}

/**
 * Toggle "Link to Previous" on a section's header or footer slot.
 * - `linkToPrevious = true` (section > 0): unlinks own story so the section
 *   inherits from the previous section and prunes the unreferenced story.
 * - `linkToPrevious = false`: ensures the section owns an independent story,
 *   cloning any inherited content from the preceding section first.
 */
function collectTextboxRefsInStorySubtree(
  ydoc: Y.Doc,
  storyId: string,
  out: Set<string>,
  visited: Set<string>,
  depth = 0,
): void {
  if (depth > TEXT_DOC_MAX_TABLE_DEPTH + 4 || visited.has(storyId)) return;
  visited.add(storyId);
  const objects = getTextDocObjects(ydoc);
  for (const blk of listOrderedStoryBlocks(ydoc, storyId)) {
    if (blk.kind === "para" && objects) {
      for (const op of blk.text.toDelta() as TextDocTextDeltaOp[]) {
        if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const refs: string[] = [];
          collectTextboxStoryIdsFromInlineObj(
            objects.get(op.insert.objId),
            refs,
          );
          for (const ref of refs) {
            out.add(ref);
            collectTextboxRefsInStorySubtree(
              ydoc,
              ref,
              out,
              visited,
              depth + 1,
            );
          }
        }
      }
    } else if (blk.kind === "table") {
      const snap = readTableSnapshot(ydoc, storyId, blk.blockId);
      if (!snap) continue;
      for (const row of snap.rows) {
        for (const cell of snap.cellsByRow.get(row.rowId) ?? []) {
          collectTextboxRefsInStorySubtree(
            ydoc,
            cell.storyId,
            out,
            visited,
            depth + 1,
          );
        }
      }
    }
  }
}

function clearInboundTextboxNextLinks(
  stories: Y.Map<unknown>,
  removedTextboxIds: ReadonlySet<string>,
): void {
  if (removedTextboxIds.size === 0) return;
  stories.forEach((rawStory) => {
    if (!(rawStory instanceof Y.Map) || rawStory.get("kind") !== "textbox") {
      return;
    }
    const body = toPlainObject(rawStory.get("partBody"));
    if (
      body &&
      typeof body.nextStoryId === "string" &&
      removedTextboxIds.has(body.nextStoryId)
    ) {
      delete body.nextStoryId;
      if (Object.keys(body).length === 0) {
        rawStory.delete("partBody");
      } else {
        rawStory.set("partBody", body);
      }
    }
  });
}

function pruneOwnedStoryCascade(
  ydoc: Y.Doc,
  targetStoryId: string,
  origin: unknown,
): void {
  const stories = getTextDocStories(ydoc);
  const objects = getTextDocObjects(ydoc);
  if (!stories || !(stories.get(targetStoryId) instanceof Y.Map)) return;

  const candidateTextboxes = new Set<string>();
  collectTextboxRefsInStorySubtree(
    ydoc,
    targetStoryId,
    candidateTextboxes,
    new Set<string>(),
  );

  for (const blk of listOrderedStoryBlocks(ydoc, targetStoryId)) {
    deleteStoryBlock(ydoc, targetStoryId, blk.blockId, origin);
  }
  stories.delete(targetStoryId);

  if (candidateTextboxes.size > 0) {
    // Iteratively prune any candidate textbox stories no longer referenced by
    // any surviving shape/group in `objects`.
    const removedTextboxes = new Set<string>();
    let progress = true;
    while (progress) {
      progress = false;
      const remainingTbRefs = new Set<string>();
      objects?.forEach((rawObj) => {
        const refs: string[] = [];
        collectTextboxStoryIdsFromInlineObj(rawObj, refs);
        for (const r of refs) remainingTbRefs.add(r);
      });
      for (const tbSid of candidateTextboxes) {
        if (removedTextboxes.has(tbSid) || remainingTbRefs.has(tbSid)) continue;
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
    clearInboundTextboxNextLinks(stories, removedTextboxes);
  }

  pruneUnreferencedSvgPointers(ydoc);
}

function isHeaderFooterStoryReferencedByAnySection(
  ydoc: Y.Doc,
  storyId: string,
): boolean {
  for (const sec of listDocumentSections(ydoc)) {
    for (const sid of Object.values(sec.props.headers)) {
      if (sid === storyId) return true;
    }
    for (const sid of Object.values(sec.props.footers)) {
      if (sid === storyId) return true;
    }
  }
  return false;
}

export function setHeaderFooterLinkToPrevious(
  ydoc: Y.Doc,
  sectionIndex: number,
  kind: TextDocHeaderFooterKind,
  slot: TextDocHeaderFooterSlot,
  linkToPrevious: boolean,
  origin?: unknown,
): string | null {
  ensureTextDocRoot(ydoc, origin);
  const sections = listDocumentSections(ydoc);
  const section = sections[sectionIndex];
  if (!section) {
    throw new Error(`Section not found at index ${sectionIndex}`);
  }

  if (linkToPrevious) {
    if (sectionIndex === 0) {
      return kind === "header"
        ? (section.props.headers[slot] ?? null)
        : (section.props.footers[slot] ?? null);
    }
    const previousOwn =
      kind === "header"
        ? section.props.headers[slot]
        : section.props.footers[slot];
    ydoc.transact(() => {
      unlinkSectionHeaderFooterStory(
        ydoc,
        sectionIndex,
        kind,
        slot,
        { pruneIfUnused: false },
        origin,
      );
      if (
        previousOwn &&
        !isHeaderFooterStoryReferencedByAnySection(ydoc, previousOwn)
      ) {
        pruneOwnedStoryCascade(ydoc, previousOwn, origin);
      }
    }, origin);
    return resolveEffectiveHeaderFooterStoryId(ydoc, sectionIndex, kind, slot);
  }

  const existingOwn =
    kind === "header"
      ? section.props.headers[slot]
      : section.props.footers[slot];
  if (existingOwn) return existingOwn;

  const inherited = resolveEffectiveHeaderFooterStoryId(
    ydoc,
    sectionIndex,
    kind,
    slot,
  );
  const prefix = kind === "header" ? HEADER_STORY_PREFIX : FOOTER_STORY_PREFIX;
  const freshStoryId = `${prefix}${createTextDocId()}`;

  ydoc.transact(() => {
    if (inherited && getStoryMap(ydoc, inherited)) {
      cloneHeaderFooterStory(ydoc, inherited, freshStoryId, kind);
    }
    linkSectionHeaderFooterStory(
      ydoc,
      sectionIndex,
      kind,
      slot,
      { storyId: freshStoryId },
      origin,
    );
  }, origin);

  return freshStoryId;
}

export function removeSectionHeaderFooterStory(
  ydoc: Y.Doc,
  sectionIndex: number,
  kind: TextDocHeaderFooterKind,
  slot?: TextDocHeaderFooterSlot,
  origin?: unknown,
): string[] {
  ensureTextDocRoot(ydoc, origin);
  const sections = listDocumentSections(ydoc);
  const section = sections[sectionIndex];
  if (!section) return [];

  const slots: readonly TextDocHeaderFooterSlot[] = slot
    ? [slot]
    : ["default", "first", "even"];
  const removed: string[] = [];

  ydoc.transact(() => {
    for (const s of slots) {
      const own =
        kind === "header" ? section.props.headers[s] : section.props.footers[s];
      if (!own) continue;
      unlinkSectionHeaderFooterStory(
        ydoc,
        sectionIndex,
        kind,
        s,
        { pruneIfUnused: false },
        origin,
      );
      removed.push(own);
      if (!isHeaderFooterStoryReferencedByAnySection(ydoc, own)) {
        pruneOwnedStoryCascade(ydoc, own, origin);
      }
    }
  }, origin);

  return removed;
}

export function setDifferentFirstPage(
  ydoc: Y.Doc,
  sectionIndex: number,
  enabled: boolean,
  origin?: unknown,
): void {
  updateSectionPageSetup(ydoc, sectionIndex, { titlePage: enabled }, origin);
}

export function setDifferentOddAndEvenPages(
  ydoc: Y.Doc,
  enabled: boolean,
  origin?: unknown,
): void {
  ensureTextDocRoot(ydoc, origin);
  ydoc.transact(() => {
    const settings = readSettingsObject(ydoc);
    settings.evenOddHeaders = enabled;
    writeSettingsObject(ydoc, settings);
  }, origin);
}

export function updateSectionPageNumbering(
  ydoc: Y.Doc,
  sectionIndex: number,
  patch: { readonly format?: string; readonly start?: number | null },
  origin?: unknown,
): void {
  ensureTextDocRoot(ydoc, origin);
  updateSectionPageSetup(
    ydoc,
    sectionIndex,
    {
      ...(patch.format !== undefined ? { pageNumFormat: patch.format } : {}),
      ...(patch.start !== undefined ? { pageNumStart: patch.start } : {}),
    },
    origin,
  );
}

/**
 * Insert a `PAGE` or `PAGE / NUMPAGES` preset into a header or footer paragraph.
 */
export function insertPageNumberPreset(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  preset: TextDocPageNumberPreset,
  options: {
    readonly separator?: string;
    readonly attrs?: TextDocCharProps;
    readonly origin?: unknown;
  } = {},
): { objIds: string[]; nextOffset: number } {
  ensureTextDocRoot(ydoc, options.origin);
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  const objIds: string[] = [];
  let cursor = clampUtf16Offset(ytext, utf16Offset);

  ydoc.transact(() => {
    const pageObjId = insertInlineObjectInParagraph(
      ydoc,
      storyId,
      blockId,
      cursor,
      {
        type: "field",
        instr: "PAGE",
        result: "1",
        dirty: true,
      },
      { attrs: options.attrs, origin: options.origin },
    );
    objIds.push(pageObjId);
    cursor += 1;

    if (preset === "pageOfTotal") {
      const sep = options.separator ?? " / ";
      if (sep.length > 0) {
        cursor = insertTextInParagraph(
          ydoc,
          storyId,
          blockId,
          cursor,
          sep,
          options.attrs,
          options.origin,
        );
      }
      const totalObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        blockId,
        cursor,
        {
          type: "field",
          instr: "NUMPAGES",
          result: "1",
          dirty: true,
        },
        { attrs: options.attrs, origin: options.origin },
      );
      objIds.push(totalObjId);
      cursor += 1;
    }
  }, options.origin);

  return { objIds, nextOffset: cursor };
}

function collectTextboxStoryIdsFromInlineObj(
  raw: unknown,
  out: string[],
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
    out.push(obj.storyId);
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
        collectTextboxStoryIdsFromInlineObj(childObj.obj, out, depth + 1);
      }
    }
  }
}

function findDirectParentStoryId(
  ydoc: Y.Doc,
  childStoryId: string,
): string | null {
  const stories = getTextDocStories(ydoc);
  const objects = getTextDocObjects(ydoc);
  if (!stories) return null;

  let parentStoryId: string | null = null;
  stories.forEach((rawStory, sid) => {
    if (parentStoryId !== null || sid === childStoryId) return;
    if (!(rawStory instanceof Y.Map)) return;
    const blocks = rawStory.get("blocks");
    if (!(blocks instanceof Y.Map)) return;
    blocks.forEach((rawBlock) => {
      if (parentStoryId !== null || !(rawBlock instanceof Y.Map)) return;
      const kind = rawBlock.get("kind");
      if (kind === "table" && childStoryId.startsWith(CELL_STORY_PREFIX)) {
        const cells = rawBlock.get("cells");
        if (cells instanceof Y.Map) {
          cells.forEach((rawCell) => {
            if (
              readMapField(
                rawCell as Y.Map<unknown> | Record<string, unknown> | undefined,
                "storyId",
              ) === childStoryId
            ) {
              parentStoryId = sid;
            }
          });
        }
      } else if (
        kind === "para" &&
        childStoryId.startsWith(TEXTBOX_STORY_PREFIX) &&
        objects
      ) {
        const ytext = rawBlock.get("text");
        if (ytext instanceof Y.Text) {
          for (const op of ytext.toDelta() as TextDocTextDeltaOp[]) {
            if (
              op.insert &&
              typeof op.insert === "object" &&
              "objId" in op.insert &&
              typeof op.insert.objId === "string"
            ) {
              const referenced: string[] = [];
              collectTextboxStoryIdsFromInlineObj(
                objects.get(op.insert.objId),
                referenced,
              );
              if (referenced.includes(childStoryId)) {
                parentStoryId = sid;
                break;
              }
            }
          }
        }
      }
    });
  });
  return parentStoryId;
}

export function isStoryDescendantOf(
  ydoc: Y.Doc,
  storyId: string,
  ancestorStoryId: string,
): boolean {
  let current: string | null = storyId;
  const visited = new Set<string>();
  while (current && !visited.has(current)) {
    if (current === ancestorStoryId) return true;
    visited.add(current);
    if (
      !current.startsWith(CELL_STORY_PREFIX) &&
      !current.startsWith(TEXTBOX_STORY_PREFIX)
    ) {
      return false;
    }
    current = findDirectParentStoryId(ydoc, current);
  }
  return false;
}

export function isStoryInsideHeaderOrFooter(
  ydoc: Y.Doc,
  storyId: string,
): boolean {
  let current: string | null = storyId;
  const visited = new Set<string>();
  while (current && !visited.has(current)) {
    visited.add(current);
    if (
      current.startsWith(HEADER_STORY_PREFIX) ||
      current.startsWith(FOOTER_STORY_PREFIX)
    ) {
      return true;
    }
    const kind = getStoryMap(ydoc, current)?.get("kind");
    if (kind === "header" || kind === "footer") {
      return true;
    }
    if (
      !current.startsWith(CELL_STORY_PREFIX) &&
      !current.startsWith(TEXTBOX_STORY_PREFIX)
    ) {
      return false;
    }
    current = findDirectParentStoryId(ydoc, current);
  }
  return false;
}

export function findFirstParagraphInStoryTree(
  ydoc: Y.Doc,
  storyId: string,
  depth = 0,
  visited = new Set<string>(),
): { storyId: string; blockId: string } | null {
  if (depth > TEXT_DOC_MAX_TABLE_DEPTH + 4 || visited.has(storyId)) return null;
  visited.add(storyId);
  const blocks = listOrderedStoryBlocks(ydoc, storyId);
  for (const block of blocks) {
    if (block.kind === "para") {
      return { storyId, blockId: block.blockId };
    }
    if (block.kind === "table") {
      const snapshot = readTableSnapshot(ydoc, storyId, block.blockId);
      if (!snapshot) continue;
      for (const row of snapshot.rows) {
        for (const cell of snapshot.cellsByRow.get(row.rowId) ?? []) {
          const nested = findFirstParagraphInStoryTree(
            ydoc,
            cell.storyId,
            depth + 1,
            visited,
          );
          if (nested) return nested;
        }
      }
    }
  }
  return null;
}

export function isDisallowedNoteAnchorStory(
  ydoc: Y.Doc,
  storyId: string,
): boolean {
  let current: string | null = storyId;
  const visited = new Set<string>();
  while (current && !visited.has(current)) {
    visited.add(current);
    if (
      current.startsWith(HEADER_STORY_PREFIX) ||
      current.startsWith(FOOTER_STORY_PREFIX) ||
      current.startsWith(FOOTNOTE_STORY_PREFIX) ||
      current.startsWith(ENDNOTE_STORY_PREFIX)
    ) {
      return true;
    }
    const story = getStoryMap(ydoc, current);
    const kind = story?.get("kind");
    if (
      kind === "header" ||
      kind === "footer" ||
      kind === "footnote" ||
      kind === "endnote"
    ) {
      return true;
    }
    if (
      current === BODY_STORY_ID ||
      kind === "body" ||
      (!current.startsWith(CELL_STORY_PREFIX) &&
        !current.startsWith(TEXTBOX_STORY_PREFIX))
    ) {
      return false;
    }
    current = findDirectParentStoryId(ydoc, current);
  }
  return false;
}

/**
 * Insert a collaborative footnote or endnote: creates its dedicated
 * `footnote:*` / `endnote:*` story and embeds a `noteRef` object at
 * `utf16Offset` in one atomic Yjs transaction.
 */
export function insertWordNote(
  ydoc: Y.Doc,
  anchorStoryId: string,
  anchorBlockId: string,
  utf16Offset: number,
  noteKind: TextDocNoteKind,
  options: InsertWordNoteOptions = {},
): InsertWordNoteResult {
  ensureTextDocRoot(ydoc, options.origin);
  if (isDisallowedNoteAnchorStory(ydoc, anchorStoryId)) {
    throw new Error(
      `Cannot insert ${noteKind} inside story "${anchorStoryId}"`,
    );
  }

  const stories = getTextDocStories(ydoc);
  const ytext = getParagraphYText(ydoc, anchorStoryId, anchorBlockId);
  if (!stories || !ytext) {
    throw new Error(
      `Anchor paragraph not found: ${anchorStoryId}/${anchorBlockId}`,
    );
  }

  const prefix =
    noteKind === "endnote" ? ENDNOTE_STORY_PREFIX : FOOTNOTE_STORY_PREFIX;
  const noteStoryId =
    options.storyId?.trim() || `${prefix}${createTextDocId()}`;
  if (!noteStoryId.startsWith(prefix)) {
    throw new Error(
      `Invalid ${noteKind} storyId "${noteStoryId}": must start with "${prefix}"`,
    );
  }
  if (stories.get(noteStoryId) instanceof Y.Map) {
    throw new Error(`Note story "${noteStoryId}" already exists`);
  }
  const noteBlockId = options.noteBlockId ?? createTextDocId();
  const custom = options.custom?.trim() ?? "";

  let objId = options.objId ?? createTextDocId();
  let insertedAt = 0;

  ydoc.transact(() => {
    const storyMap = new Y.Map<unknown>();
    storyMap.set("kind", noteKind);
    const blocksMap = new Y.Map<unknown>();
    const paraMap = new Y.Map<unknown>();
    paraMap.set("order", generateWordOrderKeyBetween(null, null));
    paraMap.set("kind", "para");
    paraMap.set("props", {
      style: noteKind === "endnote" ? "EndnoteText" : "FootnoteText",
    });
    paraMap.set("text", new Y.Text(options.initialText ?? ""));
    blocksMap.set(noteBlockId, paraMap);
    storyMap.set("blocks", blocksMap);
    stories.set(noteStoryId, storyMap);

    insertedAt = clampUtf16Offset(ytext, utf16Offset);
    objId = insertInlineObjectInParagraph(
      ydoc,
      anchorStoryId,
      anchorBlockId,
      insertedAt,
      {
        type: "noteRef",
        noteKind,
        storyId: noteStoryId,
        ...(custom.length > 0 ? { custom } : {}),
      },
      {
        objId,
        attrs: { vertAlign: "superscript" },
        origin: options.origin,
      },
    );
  }, options.origin);

  return {
    objId,
    storyId: noteStoryId,
    noteBlockId,
    offset: insertedAt,
  };
}

interface RawNoteOccurrence {
  objId: string;
  noteKind: TextDocNoteKind;
  storyId: string;
  anchorStoryId: string;
  anchorBlockId: string;
  anchorOffset: number;
  custom: string;
  sectionIndex: number;
}

function scanStoryNotes(
  ydoc: Y.Doc,
  storyId: string,
  sectionIndexByBodyBlock: ReadonlyMap<string, number>,
  inheritedSectionIndex: number,
  depth: number,
  visitedStories: Set<string>,
  out: RawNoteOccurrence[],
): void {
  if (depth > TEXT_DOC_MAX_TABLE_DEPTH + 4 || visitedStories.has(storyId)) {
    return;
  }
  visitedStories.add(storyId);
  const objects = getTextDocObjects(ydoc);
  if (!objects) return;

  for (const block of listOrderedStoryBlocks(ydoc, storyId)) {
    const secIdx =
      storyId === BODY_STORY_ID
        ? (sectionIndexByBodyBlock.get(block.blockId) ?? inheritedSectionIndex)
        : inheritedSectionIndex;

    if (block.kind === "para") {
      let offset = 0;
      for (const op of block.text.toDelta() as TextDocTextDeltaOp[]) {
        if (typeof op.insert === "string") {
          offset += op.insert.length;
        } else if (
          op.insert &&
          typeof op.insert === "object" &&
          "objId" in op.insert &&
          typeof op.insert.objId === "string"
        ) {
          const obj = objects.get(op.insert.objId);
          if (obj instanceof Y.Map) {
            const objType = obj.get("type");
            if (objType === "noteRef") {
              const noteKind: TextDocNoteKind =
                obj.get("noteKind") === "endnote" ? "endnote" : "footnote";
              const targetStoryId = obj.get("storyId");
              if (
                typeof targetStoryId === "string" &&
                targetStoryId.length > 0
              ) {
                out.push({
                  objId: op.insert.objId,
                  noteKind,
                  storyId: targetStoryId,
                  anchorStoryId: storyId,
                  anchorBlockId: block.blockId,
                  anchorOffset: offset,
                  custom:
                    typeof obj.get("custom") === "string"
                      ? (obj.get("custom") as string)
                      : "",
                  sectionIndex: secIdx,
                });
              }
            } else if (objType === "shape" || objType === "group") {
              const textboxStories: string[] = [];
              collectTextboxStoryIdsFromInlineObj(obj, textboxStories);
              for (const tbStoryId of textboxStories) {
                scanStoryNotes(
                  ydoc,
                  tbStoryId,
                  sectionIndexByBodyBlock,
                  secIdx,
                  depth + 1,
                  visitedStories,
                  out,
                );
              }
            }
          }
          offset += 1;
        } else {
          offset += 1;
        }
      }
    } else if (block.kind === "table") {
      const snapshot = readTableSnapshot(ydoc, storyId, block.blockId);
      if (!snapshot) continue;
      for (const row of snapshot.rows) {
        const rowCells = snapshot.cellsByRow.get(row.rowId) ?? [];
        for (const cell of rowCells) {
          scanStoryNotes(
            ydoc,
            cell.storyId,
            sectionIndexByBodyBlock,
            secIdx,
            depth + 1,
            visitedStories,
            out,
          );
        }
      }
    }
  }
}

export function getDocumentNoteDefaults(ydoc: Y.Doc): {
  readonly footnotePr?: TextDocNoteProps;
  readonly endnotePr?: TextDocNoteProps;
} {
  const settings = readSettingsObject(ydoc);
  const parsePr = (
    rawVal: unknown,
    fallbackFmt?: unknown,
  ): TextDocNoteProps | undefined => {
    const raw = toPlainObject(rawVal);
    const out: TextDocNoteProps = {};
    if (typeof raw?.numFmt === "string") out.numFmt = raw.numFmt;
    else if (typeof fallbackFmt === "string") out.numFmt = fallbackFmt;
    if (typeof raw?.numStart === "number" && Number.isFinite(raw.numStart)) {
      out.numStart = raw.numStart;
    }
    if (
      raw?.numRestart === "continuous" ||
      raw?.numRestart === "eachSect" ||
      raw?.numRestart === "eachPage"
    ) {
      out.numRestart = raw.numRestart;
    }
    if (
      raw?.pos === "pageBottom" ||
      raw?.pos === "beneathText" ||
      raw?.pos === "sectEnd" ||
      raw?.pos === "docEnd"
    ) {
      out.pos = raw.pos;
    }
    return Object.keys(out).length > 0 ? out : undefined;
  };
  return {
    footnotePr: parsePr(settings.footnotePr, settings.footnoteFormat),
    endnotePr: parsePr(settings.endnotePr, settings.endnoteFormat),
  };
}

/**
 * List all footnote and/or endnote references in document reading order (walking
 * `body`, nested table cells, and nested text boxes), computing formatted
 * ordinals according to document-level defaults and section `footnotePr`/
 * `endnotePr` settings (`numStart`, `numFmt`, `numRestart`).
 */
export function listWordNotes(
  ydoc: Y.Doc,
  filterKind?: TextDocNoteKind,
): TextDocNoteRefEntry[] {
  const sections = listDocumentSections(ydoc);
  const docDefaults = getDocumentNoteDefaults(ydoc);
  const sectionIndexByBodyBlock = new Map<string, number>();
  for (const sec of sections) {
    for (const bid of sec.blockIds) {
      sectionIndexByBodyBlock.set(bid, sec.sectionIndex);
    }
  }

  const raw: RawNoteOccurrence[] = [];
  scanStoryNotes(
    ydoc,
    BODY_STORY_ID,
    sectionIndexByBodyBlock,
    0,
    0,
    new Set<string>(),
    raw,
  );

  const counters: Record<TextDocNoteKind, { section: number; next: number }> = {
    footnote: { section: -1, next: 1 },
    endnote: { section: -1, next: 1 },
  };

  const result: TextDocNoteRefEntry[] = [];
  for (const occ of raw) {
    const secProps = sections[occ.sectionIndex]?.props;
    const basePr =
      occ.noteKind === "endnote"
        ? docDefaults.endnotePr
        : docDefaults.footnotePr;
    const secNotePr =
      occ.noteKind === "endnote" ? secProps?.endnotePr : secProps?.footnotePr;
    const notePr: TextDocNoteProps | undefined =
      basePr || secNotePr ? { ...basePr, ...secNotePr } : undefined;
    const defaultFmt = occ.noteKind === "endnote" ? "lowerRoman" : "decimal";
    const numFmt = notePr?.numFmt ?? defaultFmt;
    const numStart =
      typeof notePr?.numStart === "number" && notePr.numStart >= 1
        ? Math.floor(notePr.numStart)
        : 1;
    const restart = notePr?.numRestart ?? "continuous";

    const counter = counters[occ.noteKind];
    if (counter.section === -1) {
      counter.section = occ.sectionIndex;
      counter.next = numStart;
    } else if (restart === "eachSect" && counter.section !== occ.sectionIndex) {
      counter.section = occ.sectionIndex;
      counter.next = numStart;
    }

    let ordinal = counter.next;
    let displayNumber: string;
    const trimmedCustom = occ.custom.trim();
    if (trimmedCustom.length > 0) {
      displayNumber = trimmedCustom;
    } else {
      displayNumber = formatNoteOrdinal(ordinal, numFmt);
      counter.next += 1;
    }

    if (filterKind && occ.noteKind !== filterKind) {
      continue;
    }

    result.push({
      objId: occ.objId,
      noteKind: occ.noteKind,
      storyId: occ.storyId,
      anchorStoryId: occ.anchorStoryId,
      anchorBlockId: occ.anchorBlockId,
      anchorOffset: occ.anchorOffset,
      custom: occ.custom,
      ordinal,
      displayNumber,
      previewText: extractStoryText(ydoc, occ.storyId, "final"),
    });
  }

  return result;
}

/**
 * Resolve the anchor location in the document body/table for a given
 * `footnote:*` or `endnote:*` story (bidirectional jump from Notes pane).
 */
export function findNoteAnchorByStoryId(
  ydoc: Y.Doc,
  noteStoryId: string,
): TextDocNoteRefEntry | null {
  return listWordNotes(ydoc).find((n) => n.storyId === noteStoryId) ?? null;
}

/**
 * Delete a footnote or endnote reference embed and prune its `footnote:*` /
 * `endnote:*` story if no other `noteRef` still points to it.
 */
export function deleteWordNote(
  ydoc: Y.Doc,
  objId: string,
  origin?: unknown,
): boolean {
  const entry = listWordNotes(ydoc).find((n) => n.objId === objId);
  if (!entry) return false;

  let removed = false;
  ydoc.transact(() => {
    removed = deleteInlineEmbedAtOffset(
      ydoc,
      entry.anchorStoryId,
      entry.anchorBlockId,
      entry.anchorOffset,
      origin,
    );
    if (!removed) return;

    const objects = getTextDocObjects(ydoc);
    let stillReferenced = false;
    objects?.forEach((rawObj) => {
      if (!(rawObj instanceof Y.Map)) return;
      if (
        rawObj.get("type") === "noteRef" &&
        rawObj.get("storyId") === entry.storyId
      ) {
        stillReferenced = true;
      }
    });

    if (!stillReferenced) {
      pruneOwnedStoryCascade(ydoc, entry.storyId, origin);
    }
  }, origin);

  return removed;
}

/**
 * Update section-level `footnotePr` or `endnotePr` numbering/placement rules.
 */
export function updateNoteNumberingProps(
  ydoc: Y.Doc,
  sectionIndex: number,
  noteKind: TextDocNoteKind,
  patch: TextDocNoteProps,
  origin?: unknown,
): TextDocNoteProps {
  ensureTextDocRoot(ydoc, origin);
  const sections = listDocumentSections(ydoc);
  const target = sections[sectionIndex];
  if (!target) {
    throw new Error(`Section not found at index ${sectionIndex}`);
  }

  const key = noteKind === "endnote" ? "endnotePr" : "footnotePr";
  const current = target.props[key] ?? {};
  const nextNotePr: TextDocNoteProps = {
    ...current,
    ...(patch.pos !== undefined ? { pos: patch.pos } : {}),
    ...(patch.numFmt !== undefined ? { numFmt: patch.numFmt } : {}),
    ...(patch.numStart !== undefined
      ? {
          numStart: Number.isFinite(patch.numStart)
            ? Math.max(1, Math.min(MAX_NOTE_START, Math.floor(patch.numStart)))
            : 1,
        }
      : {}),
    ...(patch.numRestart !== undefined ? { numRestart: patch.numRestart } : {}),
  };

  ydoc.transact(() => {
    const nextSection = structuredClone(target.props);
    nextSection[key] = nextNotePr;
    if (target.terminatorBlockId === null) {
      const meta = getTextDocMeta(ydoc);
      meta?.set("lastSection", nextSection);
    } else {
      const bodyBlocks = getStoryMap(ydoc, BODY_STORY_ID)?.get("blocks");
      const block =
        bodyBlocks instanceof Y.Map
          ? bodyBlocks.get(target.terminatorBlockId)
          : undefined;
      if (block instanceof Y.Map) {
        block.set("section", nextSection);
      }
    }
  }, origin);

  return nextNotePr;
}

export function getNoteStoryPreview(
  ydoc: Y.Doc,
  noteStoryId: string,
): { kind: TextDocNoteKind; text: string } | null {
  const story = getStoryMap(ydoc, noteStoryId);
  if (!story) return null;
  const rawKind = readMapField(story, "kind");
  if (rawKind !== "footnote" && rawKind !== "endnote") return null;
  return {
    kind: rawKind,
    text: extractStoryText(ydoc, noteStoryId, "final"),
  };
}
