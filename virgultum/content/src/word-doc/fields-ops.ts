// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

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
  getParagraphYText,
  getWordDocObjects,
  getWordDocStories,
  insertInlineObjectInParagraph,
  insertParagraph,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  mergeParagraphWithNext,
  setParagraphProps,
  splitParagraph,
  toPlainObject,
  type WordDocCharProps,
  type WordDocTextDeltaOp,
  WORD_DOC_MAX_TABLE_DEPTH,
} from "./story-ops";
import { readTableSnapshot } from "./table-ops";

export const MAX_WORD_BOOKMARK_NAME_LENGTH = 40;
export const MAX_WORD_FIELD_INSTR_LENGTH = 4_096;

/**
 * Pinned KaTeX rendering security caps required for OMML/LaTeX equations
 * (`WD-09b-2`: never trust raw HTML/macros, cap expansion & size).
 */
export const WORD_KATEX_RENDER_OPTIONS = Object.freeze({
  trust: false,
  maxExpand: 200,
  maxSize: 100,
} as const);

export interface WordDocSpecialCharacter {
  readonly id: string;
  readonly char: string;
  readonly symFont?: string;
}

export const WORD_DOC_SPECIAL_CHARACTERS: readonly WordDocSpecialCharacter[] = [
  { id: "nbsp", char: "\u00A0" },
  { id: "nbhyphen", char: "\u2011" },
  { id: "ndash", char: "\u2013" },
  { id: "mdash", char: "\u2014" },
  { id: "ellipsis", char: "\u2026" },
  { id: "copy", char: "\u00A9" },
  { id: "reg", char: "\u00AE" },
  { id: "tm", char: "\u2122" },
  { id: "sect", char: "\u00A7" },
  { id: "pilcrow", char: "\u00B6" },
  { id: "deg", char: "\u00B0" },
  { id: "plusmn", char: "\u00B1" },
  { id: "times", char: "\u00D7" },
  { id: "divide", char: "\u00F7" },
  { id: "euro", char: "\u20AC" },
  { id: "neq", char: "\u2260" },
  { id: "leq", char: "\u2264" },
  { id: "geq", char: "\u2265" },
] as const;

export interface WordDocFieldObject {
  readonly objId: string;
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
  readonly instr: string;
  readonly result: string;
  readonly locked: boolean;
  readonly dirty: boolean;
  readonly code: boolean;
  readonly form: string;
}

export interface WordDocRangeField {
  readonly pairId: string;
  readonly storyId: string;
  readonly startObjId: string;
  readonly endObjId: string;
  readonly startBlockId: string;
  readonly startOffset: number;
  readonly endBlockId: string;
  readonly endOffset: number;
  readonly instr: string;
  readonly locked: boolean;
  readonly dirty: boolean;
}

export interface WordDocBookmark {
  readonly pairId: string;
  readonly name: string;
  /** Story containing `bookmarkStart` (alias of `startStoryId`). */
  readonly storyId: string;
  readonly startStoryId: string;
  readonly endStoryId: string;
  readonly startObjId: string;
  readonly endObjId: string;
  readonly startBlockId: string;
  readonly startOffset: number;
  readonly endBlockId: string;
  readonly endOffset: number;
}

export interface WordDocEquationObject {
  readonly objId: string;
  readonly linear: string;
  readonly latex?: string;
  readonly display: boolean;
  readonly math?: unknown;
}

export type WordDocFieldPreset =
  | { readonly kind: "page" }
  | { readonly kind: "numpages" }
  | { readonly kind: "date"; readonly format?: string }
  | {
      readonly kind: "toc";
      readonly minLevel?: number;
      readonly maxLevel?: number;
    }
  | {
      readonly kind: "ref";
      readonly bookmark: string;
      readonly hyperlink?: boolean;
    }
  | {
      readonly kind: "pageref";
      readonly bookmark: string;
      readonly hyperlink?: boolean;
    }
  | { readonly kind: "seq"; readonly identifier: string }
  | {
      readonly kind: "hyperlink";
      readonly url: string;
      readonly tooltip?: string;
    };

export interface WordDocTocEntryUpdate {
  readonly text: string;
  readonly level: number;
  readonly pageNumber: string;
  readonly bookmark?: string;
}

export interface WordDocRefreshedFieldUpdate {
  readonly objId?: string;
  readonly pairId?: string;
  readonly simpleTocObjId?: string;
  readonly result?: string;
  readonly tocEntries?: readonly WordDocTocEntryUpdate[];
}

export type WordFieldSanitizeResult =
  | { readonly ok: true; readonly instr: string }
  | { readonly ok: false; readonly reason: string };

function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (
      code <= 0x1f ||
      code === 0x7f ||
      (code >= 0x80 && code <= 0x9f) ||
      code === 0xfffe ||
      code === 0xffff
    ) {
      return true;
    }
  }
  return false;
}

export interface WordDocFieldToken {
  readonly value: string;
  readonly quoted: boolean;
}

/**
 * Tokenize an OOXML field instruction matching
 * `craft_wordmodel::link::field_args`: quoted arguments unescape any `\c -> c`,
 * while unquoted runs stop at whitespace or `"`.
 */
export function tokenizeWordFieldInstruction(
  instr: string,
): WordDocFieldToken[] {
  return tokenizeFieldArgs(instr);
}

interface FieldArgToken {
  readonly value: string;
  readonly quoted: boolean;
}

/**
 * Tokenize an OOXML field instruction matching
 * `craft_wordmodel::link::field_args`: quoted arguments unescape any `\c -> c`,
 * while unquoted runs stop at whitespace or `"`.
 */
function tokenizeFieldArgs(instr: string): FieldArgToken[] {
  const out: FieldArgToken[] = [];
  let i = 0;
  while (i < instr.length) {
    const ch = instr[i];
    if (/\s/.test(ch)) {
      i += 1;
      continue;
    }
    if (ch === '"') {
      i += 1;
      let word = "";
      while (i < instr.length) {
        const c = instr[i];
        i += 1;
        if (c === '"') break;
        if (c === "\\") {
          if (i < instr.length) {
            word += instr[i];
            i += 1;
          }
        } else {
          word += c;
        }
      }
      out.push({ value: word, quoted: true });
    } else {
      let word = ch;
      i += 1;
      while (i < instr.length && !/\s/.test(instr[i]) && instr[i] !== '"') {
        word += instr[i];
        i += 1;
      }
      out.push({ value: word, quoted: false });
    }
  }
  return out;
}

const HYPERLINK_VALUE_SWITCHES = new Set([
  "\\l",
  "\\o",
  "\\t",
  "\\*",
  "\\#",
  "\\@",
]);

/**
 * Validate and normalize an OOXML field instruction.
 * Mirrors `craft_wordmodel::link::hyperlink_target` tokenization and enforces
 * the `sanitizeWordUrl` allowlist on every `HYPERLINK` URL/bookmark argument
 * regardless of switch order (blocking `javascript:`, `vbscript:`, `data:`,
 * `file:`, `\\` UNC paths, and C1/noncharacter smuggling).
 */
export function sanitizeFieldInstruction(
  rawInstr: string,
): WordFieldSanitizeResult {
  if (typeof rawInstr !== "string") {
    return { ok: false, reason: "invalid_type" };
  }
  const trimmed = rawInstr.trim();
  if (!trimmed) {
    return { ok: false, reason: "empty_instruction" };
  }
  if (trimmed.length > MAX_WORD_FIELD_INSTR_LENGTH) {
    return { ok: false, reason: "instruction_too_long" };
  }
  if (hasControlChars(trimmed)) {
    return { ok: false, reason: "control_characters" };
  }

  const tokens = tokenizeFieldArgs(trimmed);
  if (
    tokens.length === 0 ||
    tokens[0].quoted ||
    !/^[A-Za-z]+$/.test(tokens[0].value)
  ) {
    return { ok: false, reason: "malformed_instruction" };
  }
  const keyword = tokens[0].value.toUpperCase();

  if (keyword === "HYPERLINK") {
    const isSwitch = (tok: FieldArgToken | undefined): boolean =>
      tok !== undefined && !tok.quoted && tok.value.startsWith("\\");

    const urlArgs: string[] = [];
    let anchor: string | null = null;
    let i = 1;
    while (i < tokens.length) {
      const tok = tokens[i];
      if (!isSwitch(tok)) {
        const candidate = tok.value.trim();
        if (candidate.length > 0) {
          urlArgs.push(candidate);
        }
        i += 1;
        continue;
      }
      const lowerSwitch = tok.value.toLowerCase();
      let switchValue: string | null = null;
      if (
        HYPERLINK_VALUE_SWITCHES.has(lowerSwitch) &&
        !isSwitch(tokens[i + 1])
      ) {
        switchValue = tokens[i + 1]?.value ?? null;
        i += switchValue !== null ? 2 : 1;
      } else {
        i += 1;
      }
      if (lowerSwitch === "\\l" && switchValue !== null) {
        const stripped = switchValue.trim().replace(/^#+/, "");
        if (stripped.length > 0) {
          anchor = stripped;
        }
      }
    }

    if (urlArgs.length === 0 && anchor === null) {
      return { ok: false, reason: "hyperlink_missing_target" };
    }

    for (const url of urlArgs) {
      if (hasControlChars(url)) {
        return { ok: false, reason: "control_characters" };
      }
      const check = sanitizeWordUrl(url);
      if (!check.ok) {
        return { ok: false, reason: `hyperlink_${check.reason}` };
      }
    }

    if (anchor !== null) {
      const anchorCheck = sanitizeWordUrl(`#${anchor}`);
      if (!anchorCheck.ok) {
        return { ok: false, reason: `hyperlink_${anchorCheck.reason}` };
      }
      if (urlArgs.length > 0) {
        const base = urlArgs[0].split("#")[0];
        const combined = sanitizeWordUrl(`${base}#${anchor}`);
        if (!combined.ok) {
          return { ok: false, reason: `hyperlink_${combined.reason}` };
        }
      }
    }
  }

  return { ok: true, instr: trimmed };
}

/**
 * Validate and normalize an OOXML bookmark name (`w:bookmarkStart/@w:name`):
 * 1..40 characters starting with a letter or underscore, containing only
 * letters, digits, or underscores.
 */
export function normalizeBookmarkName(raw: string): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (
    !trimmed ||
    trimmed.length > MAX_WORD_BOOKMARK_NAME_LENGTH ||
    hasControlChars(trimmed)
  ) {
    return null;
  }
  if (!/^[\p{L}_][\p{L}\p{N}_]*$/u.test(trimmed)) {
    return null;
  }
  return trimmed;
}

/**
 * Build a safe canonical OOXML field instruction string for common Word fields.
 */
export function buildFieldInstruction(preset: WordDocFieldPreset): string {
  switch (preset.kind) {
    case "page":
      return "PAGE";
    case "numpages":
      return "NUMPAGES";
    case "date": {
      const fmt = (preset.format ?? "yyyy-MM-dd").replace(/["\\\r\n]/g, "");
      return `DATE \\@ "${fmt || "yyyy-MM-dd"}"`;
    }
    case "toc": {
      const min = Math.max(1, Math.min(9, Math.floor(preset.minLevel ?? 1)));
      const max = Math.max(min, Math.min(9, Math.floor(preset.maxLevel ?? 3)));
      return `TOC \\o "${min}-${max}" \\h \\z \\u`;
    }
    case "ref": {
      const bm = normalizeBookmarkName(preset.bookmark);
      if (!bm) {
        throw new Error(`Invalid bookmark name for REF: ${preset.bookmark}`);
      }
      return preset.hyperlink !== false ? `REF ${bm} \\h` : `REF ${bm}`;
    }
    case "pageref": {
      const bm = normalizeBookmarkName(preset.bookmark);
      if (!bm) {
        throw new Error(
          `Invalid bookmark name for PAGEREF: ${preset.bookmark}`,
        );
      }
      return preset.hyperlink !== false ? `PAGEREF ${bm} \\h` : `PAGEREF ${bm}`;
    }
    case "seq": {
      const ident = preset.identifier.trim().replace(/[^A-Za-z0-9_]/g, "");
      if (!ident) {
        throw new Error("SEQ identifier must be alphanumeric");
      }
      return `SEQ ${ident} \\* ARABIC`;
    }
    case "hyperlink": {
      const checked = sanitizeWordUrl(preset.url);
      if (!checked.ok) {
        throw new Error(`Disallowed HYPERLINK URL: ${checked.reason}`);
      }
      const tipSuffix =
        preset.tooltip && preset.tooltip.trim().length > 0
          ? ` \\o "${preset.tooltip
              .trim()
              .replace(/\\/g, "\\\\")
              .replace(/"/g, '\\"')}"`
          : "";
      if (checked.href.startsWith("#")) {
        const bm = checked.href.slice(1).replace(/["\\]/g, "").trim();
        if (!bm) {
          throw new Error("Disallowed HYPERLINK URL: empty bookmark target");
        }
        return `HYPERLINK \\l "${bm}"${tipSuffix}`;
      }
      const escapedUrl = checked.href
        .replace(/\\/g, "\\\\")
        .replace(/"/g, '\\"');
      return `HYPERLINK "${escapedUrl}"${tipSuffix}`;
    }
  }
}

export function insertWordField(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  options: {
    readonly instr: string;
    readonly result?: string;
    readonly locked?: boolean;
    readonly dirty?: boolean;
    readonly code?: boolean;
    readonly attrs?: WordDocCharProps;
    readonly objId?: string;
    readonly origin?: unknown;
  },
): { objId: string; offset: number } {
  ensureWordDocRoot(ydoc, options.origin);
  const checked = sanitizeFieldInstruction(options.instr);
  if (!checked.ok) {
    throw new Error(`Invalid Word field instruction: ${checked.reason}`);
  }
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  let insertedAt = 0;
  let objId = options.objId ?? createWordDocId();
  ydoc.transact(() => {
    insertedAt = clampUtf16Offset(ytext, utf16Offset);
    objId = insertInlineObjectInParagraph(
      ydoc,
      storyId,
      blockId,
      insertedAt,
      {
        type: "field",
        instr: checked.instr,
        ...(options.result ? { result: options.result } : {}),
        ...(options.locked ? { locked: true } : {}),
        ...(options.dirty !== false ? { dirty: true } : {}),
        ...(options.code ? { code: true } : {}),
      },
      { objId, attrs: options.attrs, origin: options.origin },
    );
  }, options.origin);

  return { objId, offset: insertedAt };
}

/**
 * Insert a paired `fieldStart` / `fieldEnd` complex field (e.g. TOC) sharing
 * one UUID `pairId`, optionally seeding initial result text between markers.
 */
export function insertWordRangeField(
  ydoc: Y.Doc,
  storyId: string,
  startBlockId: string,
  startOffset: number,
  endBlockId: string,
  endOffset: number,
  options: {
    readonly instr: string;
    readonly initialResultText?: string;
    readonly locked?: boolean;
    readonly dirty?: boolean;
    readonly pairId?: string;
    readonly origin?: unknown;
  },
): { pairId: string; startObjId: string; endObjId: string } {
  ensureWordDocRoot(ydoc, options.origin);
  const checked = sanitizeFieldInstruction(options.instr);
  if (!checked.ok) {
    throw new Error(`Invalid Word range field instruction: ${checked.reason}`);
  }
  const startText = getParagraphYText(ydoc, storyId, startBlockId);
  const endText = getParagraphYText(ydoc, storyId, endBlockId);
  if (!startText || !endText) {
    throw new Error(`Range field paragraphs not found in story ${storyId}`);
  }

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
        { type: "fieldEnd", pairId },
        { objId: endObjId, origin: options.origin },
      );
      if (a === b && options.initialResultText) {
        insertTextInParagraph(
          ydoc,
          storyId,
          startBlockId,
          a,
          options.initialResultText,
          undefined,
          options.origin,
        );
      }
      startObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        startBlockId,
        a,
        {
          type: "fieldStart",
          pairId,
          instr: checked.instr,
          ...(options.locked ? { locked: true } : {}),
          ...(options.dirty !== false ? { dirty: true } : {}),
        },
        { objId: startObjId, origin: options.origin },
      );
    } else {
      const ordered = listOrderedStoryBlocks(ydoc, storyId);
      const sIdx = ordered.findIndex((b) => b.blockId === startBlockId);
      const eIdx = ordered.findIndex((b) => b.blockId === endBlockId);
      if (sIdx === -1 || eIdx === -1) {
        throw new Error(
          `Range field paragraphs not indexed in story ${storyId}`,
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
        { type: "fieldEnd", pairId },
        { objId: endObjId, origin: options.origin },
      );
      startObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        firstBlockId,
        clampUtf16Offset(firstText, firstOffset),
        {
          type: "fieldStart",
          pairId,
          instr: checked.instr,
          ...(options.locked ? { locked: true } : {}),
          ...(options.dirty !== false ? { dirty: true } : {}),
        },
        { objId: startObjId, origin: options.origin },
      );
    }
  }, options.origin);

  return { pairId, startObjId, endObjId };
}

export function updateWordFieldResult(
  ydoc: Y.Doc,
  objId: string,
  result: string,
  options: {
    readonly force?: boolean;
    readonly clearDirty?: boolean;
    readonly origin?: unknown;
  } = {},
): boolean {
  const objects = getWordDocObjects(ydoc);
  const obj = objects?.get(objId);
  if (!(obj instanceof Y.Map) || obj.get("type") !== "field") return false;
  if (obj.get("locked") === true && !options.force) return false;

  ydoc.transact(() => {
    if (result.length > 0) {
      obj.set("result", result);
    } else {
      obj.delete("result");
    }
    if (options.clearDirty !== false) {
      obj.delete("dirty");
    }
  }, options.origin);
  return true;
}

export function toggleFieldCodeView(
  ydoc: Y.Doc,
  objId: string,
  showCode?: boolean,
  origin?: unknown,
): boolean {
  const objects = getWordDocObjects(ydoc);
  const obj = objects?.get(objId);
  if (
    !(obj instanceof Y.Map) ||
    (obj.get("type") !== "field" && obj.get("type") !== "fieldStart")
  ) {
    return false;
  }

  const next = showCode !== undefined ? showCode : obj.get("code") !== true;
  ydoc.transact(() => {
    if (next) {
      obj.set("code", true);
    } else {
      obj.delete("code");
    }
  }, origin);
  return next;
}

export function setFieldLocked(
  ydoc: Y.Doc,
  objId: string,
  locked: boolean,
  origin?: unknown,
): boolean {
  const objects = getWordDocObjects(ydoc);
  const obj = objects?.get(objId);
  if (
    !(obj instanceof Y.Map) ||
    (obj.get("type") !== "field" && obj.get("type") !== "fieldStart")
  ) {
    return false;
  }
  ydoc.transact(() => {
    if (locked) {
      obj.set("locked", true);
    } else {
      obj.delete("locked");
    }
  }, origin);
  return true;
}

function collectStoryIds(ydoc: Y.Doc, storyId?: string): string[] {
  if (storyId !== undefined) return [storyId];
  const stories = getWordDocStories(ydoc);
  if (!stories) return [];
  const ids: string[] = [];
  stories.forEach((_v, k) => ids.push(k));
  ids.sort((a, b) => {
    if (a === BODY_STORY_ID) return -1;
    if (b === BODY_STORY_ID) return 1;
    return a < b ? -1 : a > b ? 1 : 0;
  });
  return ids;
}

export function listWordFields(
  ydoc: Y.Doc,
  storyId?: string,
): {
  readonly simple: WordDocFieldObject[];
  readonly range: WordDocRangeField[];
} {
  const objects = getWordDocObjects(ydoc);
  const simple: WordDocFieldObject[] = [];
  const range: WordDocRangeField[] = [];
  if (!objects) return { simple, range };

  for (const sid of collectStoryIds(ydoc, storyId)) {
    const openKeyed = new Map<
      string,
      Array<{
        objId: string;
        blockId: string;
        offset: number;
        instr: string;
        locked: boolean;
        dirty: boolean;
      }>
    >();
    const openUnkeyed: Array<{
      objId: string;
      blockId: string;
      offset: number;
      instr: string;
      locked: boolean;
      dirty: boolean;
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
            if (type === "field") {
              simple.push({
                objId,
                storyId: sid,
                blockId: block.blockId,
                offset,
                instr:
                  typeof obj.get("instr") === "string"
                    ? (obj.get("instr") as string)
                    : "",
                result:
                  typeof obj.get("result") === "string"
                    ? (obj.get("result") as string)
                    : "",
                locked: obj.get("locked") === true,
                dirty: obj.get("dirty") === true,
                code: obj.get("code") === true,
                form:
                  typeof obj.get("form") === "string"
                    ? (obj.get("form") as string)
                    : "",
              });
            } else if (type === "fieldStart") {
              const pairId =
                typeof obj.get("pairId") === "string"
                  ? (obj.get("pairId") as string)
                  : "";
              const entry = {
                objId,
                blockId: block.blockId,
                offset,
                instr:
                  typeof obj.get("instr") === "string"
                    ? (obj.get("instr") as string)
                    : "",
                locked: obj.get("locked") === true,
                dirty: obj.get("dirty") === true,
              };
              if (pairId) {
                const stack = openKeyed.get(pairId) ?? [];
                stack.push(entry);
                openKeyed.set(pairId, stack);
              } else {
                openUnkeyed.push(entry);
              }
            } else if (type === "fieldEnd") {
              const pairId =
                typeof obj.get("pairId") === "string"
                  ? (obj.get("pairId") as string)
                  : "";
              const start = pairId
                ? openKeyed.get(pairId)?.pop()
                : openUnkeyed.pop();
              if (start) {
                range.push({
                  pairId: pairId || start.objId,
                  storyId: sid,
                  startObjId: start.objId,
                  endObjId: objId,
                  startBlockId: start.blockId,
                  startOffset: start.offset,
                  endBlockId: block.blockId,
                  endOffset: offset,
                  instr: start.instr,
                  locked: start.locked,
                  dirty: start.dirty,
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

  return { simple, range };
}

/**
 * Apply server-computed field & TOC refresh updates in one atomic transaction,
 * respecting locked fields and preserving enclosing SDT (`ControlStart`/
 * `ControlEnd`) wrappers around TOC range fields.
 */
export function applyRefreshedFields(
  ydoc: Y.Doc,
  updates: readonly WordDocRefreshedFieldUpdate[],
  origin?: unknown,
): { readonly updated: number; readonly skippedLocked: number } {
  const objects = getWordDocObjects(ydoc);
  if (!objects || updates.length === 0) {
    return { updated: 0, skippedLocked: 0 };
  }

  let updated = 0;
  let skippedLocked = 0;

  ydoc.transact(() => {
    for (const upd of updates) {
      if (upd.objId && upd.result !== undefined) {
        const obj = objects.get(upd.objId);
        if (!(obj instanceof Y.Map) || obj.get("type") !== "field") continue;
        if (obj.get("locked") === true) {
          skippedLocked += 1;
          continue;
        }
        if (upd.result.length > 0) {
          obj.set("result", upd.result);
        } else {
          obj.delete("result");
        }
        obj.delete("dirty");
        updated += 1;
        continue;
      }

      if (upd.simpleTocObjId && upd.tocEntries) {
        const { simple } = listWordFields(ydoc);
        const match = simple.find((s) => s.objId === upd.simpleTocObjId);
        if (!match) continue;
        if (match.locked) {
          skippedLocked += 1;
          continue;
        }
        const ordered = listOrderedStoryBlocks(ydoc, match.storyId);
        const startIdx = ordered.findIndex((b) => b.blockId === match.blockId);
        if (startIdx === -1) continue;

        let endIdx = startIdx;
        for (let i = startIdx + 1; i < ordered.length; i += 1) {
          const blk = ordered[i];
          if (blk.kind !== "para" || blk.section) break;
          const style =
            typeof blk.props?.style === "string" ? blk.props.style : "";
          const upper = style.toUpperCase();
          if (!upper.startsWith("TOC") || upper === "TOCHEADING") break;
          endIdx = i;
        }

        const buildTocLine = (entry: WordDocTocEntryUpdate) => {
          const safeLevel = Number.isFinite(entry.level)
            ? Math.max(1, Math.min(9, Math.floor(entry.level)))
            : 1;
          let safeLink: string | undefined;
          if (typeof entry.bookmark === "string") {
            const stripped = entry.bookmark.trim().replace(/^#/, "");
            const bm = normalizeBookmarkName(stripped);
            if (bm) {
              const checked = sanitizeWordUrl(`#${bm}`);
              if (checked.ok) {
                safeLink = checked.href;
              }
            }
          }
          return {
            style: `TOC${safeLevel}`,
            text: entry.pageNumber
              ? `${entry.text}\t${entry.pageNumber}`
              : entry.text,
            link: safeLink,
          };
        };

        const lines = upd.tocEntries.map(buildTocLine);

        // Preserve any trailing `controlEnd` / marker embeds on `ordered[endIdx]`
        // when the simple TOC is wrapped in a block-level SDT (`tocSpan.inSdt`).
        const clearLeadingContentPreservingTrailingControls = (
          blockId: string,
        ): boolean => {
          const ytext = getParagraphYText(ydoc, match.storyId, blockId);
          if (!ytext) return false;
          const delta = ytext.toDelta() as WordDocTextDeltaOp[];
          const items: Array<{ len: number; isControlEnd: boolean }> = [];
          for (const op of delta) {
            if (typeof op.insert === "string") {
              items.push({ len: op.insert.length, isControlEnd: false });
            } else if (
              op.insert &&
              typeof op.insert === "object" &&
              "objId" in op.insert &&
              typeof op.insert.objId === "string"
            ) {
              const obj = objects.get(op.insert.objId);
              const isControlEnd =
                obj instanceof Y.Map && obj.get("type") === "controlEnd";
              items.push({ len: 1, isControlEnd });
            } else {
              items.push({ len: 1, isControlEnd: false });
            }
          }
          let keepSuffixLen = 0;
          let hasControlEnd = false;
          for (let j = items.length - 1; j >= 0; j -= 1) {
            if (items[j].isControlEnd) {
              keepSuffixLen += items[j].len;
              hasControlEnd = true;
            } else {
              break;
            }
          }
          const deleteLen = ytext.length - keepSuffixLen;
          if (deleteLen > 0) {
            deleteRangeInParagraph(
              ydoc,
              match.storyId,
              blockId,
              0,
              deleteLen,
              origin,
            );
          }
          return hasControlEnd;
        };

        if (endIdx > startIdx) {
          for (let i = startIdx + 1; i < endIdx; i += 1) {
            deleteStoryBlock(ydoc, match.storyId, ordered[i].blockId, origin);
          }
          const tailBlockId = ordered[endIdx].blockId;
          if (lines.length === 0) {
            const hasControlEnd =
              clearLeadingContentPreservingTrailingControls(tailBlockId);
            if (!hasControlEnd) {
              deleteStoryBlock(ydoc, match.storyId, tailBlockId, origin);
            }
          } else {
            let afterBlockId = match.blockId;
            for (let i = 0; i < lines.length - 1; i += 1) {
              const line = lines[i];
              const inserted = insertParagraph(ydoc, match.storyId, {
                afterBlockId,
                props: { style: line.style },
                origin,
              });
              insertTextInParagraph(
                ydoc,
                match.storyId,
                inserted.blockId,
                0,
                line.text,
                line.link ? { link: line.link } : undefined,
                origin,
              );
              afterBlockId = inserted.blockId;
            }
            const last = lines[lines.length - 1];
            clearLeadingContentPreservingTrailingControls(tailBlockId);
            setParagraphProps(
              ydoc,
              match.storyId,
              tailBlockId,
              { style: last.style },
              origin,
            );
            insertTextInParagraph(
              ydoc,
              match.storyId,
              tailBlockId,
              0,
              last.text,
              last.link ? { link: last.link } : undefined,
              origin,
            );
          }
        } else {
          let afterBlockId = match.blockId;
          for (const line of lines) {
            const inserted = insertParagraph(ydoc, match.storyId, {
              afterBlockId,
              props: { style: line.style },
              origin,
            });
            insertTextInParagraph(
              ydoc,
              match.storyId,
              inserted.blockId,
              0,
              line.text,
              line.link ? { link: line.link } : undefined,
              origin,
            );
            afterBlockId = inserted.blockId;
          }
        }

        const fieldObj = objects.get(match.objId);
        if (fieldObj instanceof Y.Map) {
          fieldObj.delete("dirty");
        }
        updated += 1;
        continue;
      }

      if (upd.pairId && upd.tocEntries) {
        const { range } = listWordFields(ydoc);
        const match = range.find((r) => r.pairId === upd.pairId);
        if (!match) continue;
        if (match.locked) {
          skippedLocked += 1;
          continue;
        }
        const ordered = listOrderedStoryBlocks(ydoc, match.storyId);
        const startIdx = ordered.findIndex(
          (b) => b.blockId === match.startBlockId,
        );
        const endIdx = ordered.findIndex((b) => b.blockId === match.endBlockId);
        if (startIdx === -1 || endIdx === -1 || endIdx < startIdx) continue;

        const lines = upd.tocEntries.map((entry) => {
          const safeLevel = Number.isFinite(entry.level)
            ? Math.max(1, Math.min(9, Math.floor(entry.level)))
            : 1;
          let safeLink: string | undefined;
          if (typeof entry.bookmark === "string") {
            const stripped = entry.bookmark.trim().replace(/^#/, "");
            const bm = normalizeBookmarkName(stripped);
            if (bm) {
              const checked = sanitizeWordUrl(`#${bm}`);
              if (checked.ok) {
                safeLink = checked.href;
              }
            }
          }
          return {
            style: `TOC${safeLevel}`,
            text: entry.pageNumber
              ? `${entry.text}\t${entry.pageNumber}`
              : entry.text,
            link: safeLink,
          };
        });

        // Remove interior paragraphs/content strictly between fieldStart and
        // fieldEnd while keeping fieldEnd, any enclosing SDT ControlEnd, and
        // trailing text cleanly aligned with zero stray empty paragraphs.
        let targetEndBlockId = match.endBlockId;
        if (startIdx === endIdx) {
          const innerLen = match.endOffset - (match.startOffset + 1);
          if (innerLen > 0) {
            deleteRangeInParagraph(
              ydoc,
              match.storyId,
              match.startBlockId,
              match.startOffset + 1,
              innerLen,
              origin,
            );
          }
          if (lines.length > 1) {
            // Split immediately before fieldEnd so fieldEnd, any enclosing
            // ControlEnd, and trailing text move atomically to the final TOC paragraph.
            const split = splitParagraph(
              ydoc,
              match.storyId,
              match.startBlockId,
              match.startOffset + 1,
              { origin },
            );
            targetEndBlockId = split.rightBlockId;
          }
        } else {
          const startText = getParagraphYText(
            ydoc,
            match.storyId,
            match.startBlockId,
          );
          if (startText && startText.length > match.startOffset + 1) {
            deleteRangeInParagraph(
              ydoc,
              match.storyId,
              match.startBlockId,
              match.startOffset + 1,
              startText.length - (match.startOffset + 1),
              origin,
            );
          }
          for (let i = startIdx + 1; i < endIdx; i++) {
            deleteStoryBlock(ydoc, match.storyId, ordered[i].blockId, origin);
          }
          if (match.endOffset > 0) {
            deleteRangeInParagraph(
              ydoc,
              match.storyId,
              match.endBlockId,
              0,
              match.endOffset,
              origin,
            );
          }
          if (lines.length <= 1) {
            // Merge endBlockId (starting at fieldEnd + enclosing ControlEnd)
            // back into startBlockId so zero empty trailing paragraph remains.
            mergeParagraphWithNext(
              ydoc,
              match.storyId,
              match.startBlockId,
              origin,
            );
            targetEndBlockId = match.startBlockId;
          }
        }

        if (lines.length === 1) {
          const only = lines[0];
          setParagraphProps(
            ydoc,
            match.storyId,
            match.startBlockId,
            { style: only.style },
            origin,
          );
          insertTextInParagraph(
            ydoc,
            match.storyId,
            match.startBlockId,
            match.startOffset + 1,
            only.text,
            only.link ? { link: only.link } : undefined,
            origin,
          );
        } else if (lines.length > 1) {
          const first = lines[0];
          setParagraphProps(
            ydoc,
            match.storyId,
            match.startBlockId,
            { style: first.style },
            origin,
          );
          insertTextInParagraph(
            ydoc,
            match.storyId,
            match.startBlockId,
            match.startOffset + 1,
            first.text,
            first.link ? { link: first.link } : undefined,
            origin,
          );

          let afterBlockId = match.startBlockId;
          for (let i = 1; i < lines.length - 1; i++) {
            const line = lines[i];
            const inserted = insertParagraph(ydoc, match.storyId, {
              afterBlockId,
              props: { style: line.style },
              origin,
            });
            insertTextInParagraph(
              ydoc,
              match.storyId,
              inserted.blockId,
              0,
              line.text,
              line.link ? { link: line.link } : undefined,
              origin,
            );
            afterBlockId = inserted.blockId;
          }

          const last = lines[lines.length - 1];
          setParagraphProps(
            ydoc,
            match.storyId,
            targetEndBlockId,
            { style: last.style },
            origin,
          );
          insertTextInParagraph(
            ydoc,
            match.storyId,
            targetEndBlockId,
            0,
            last.text,
            last.link ? { link: last.link } : undefined,
            origin,
          );
        }

        const startObj = objects.get(match.startObjId);
        if (startObj instanceof Y.Map) {
          startObj.delete("dirty");
        }
        updated += 1;
      }
    }
  }, origin);

  return { updated, skippedLocked };
}

interface OpenBookmarkEntry {
  readonly objId: string;
  readonly name: string;
  readonly storyId: string;
  readonly blockId: string;
  readonly offset: number;
}

function scanStoryBookmarks(
  ydoc: Y.Doc,
  sid: string,
  objects: Y.Map<unknown>,
  openByPair: Map<string, OpenBookmarkEntry[]>,
  openUnkeyedByName: Map<string, OpenBookmarkEntry[]>,
  visitedStories: Set<string>,
  depth: number,
  out: WordDocBookmark[],
): void {
  if (depth > WORD_DOC_MAX_TABLE_DEPTH || visitedStories.has(sid)) return;
  visitedStories.add(sid);

  for (const block of listOrderedStoryBlocks(ydoc, sid)) {
    if (block.kind === "table") {
      const snapshot = readTableSnapshot(ydoc, sid, block.blockId);
      if (!snapshot) continue;
      for (const row of snapshot.rows) {
        const rowCells = snapshot.cellsByRow.get(row.rowId) ?? [];
        for (const cell of rowCells) {
          scanStoryBookmarks(
            ydoc,
            cell.storyId,
            objects,
            openByPair,
            openUnkeyedByName,
            visitedStories,
            depth + 1,
            out,
          );
        }
      }
      continue;
    }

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
          if (type === "bookmarkStart") {
            const name =
              typeof obj.get("name") === "string"
                ? (obj.get("name") as string)
                : "";
            const pairId =
              typeof obj.get("pairId") === "string"
                ? (obj.get("pairId") as string)
                : "";
            const entry: OpenBookmarkEntry = {
              objId,
              name,
              storyId: sid,
              blockId: block.blockId,
              offset,
            };
            if (pairId) {
              const stack = openByPair.get(pairId) ?? [];
              stack.push(entry);
              openByPair.set(pairId, stack);
            } else {
              const list = openUnkeyedByName.get(name) ?? [];
              list.push(entry);
              openUnkeyedByName.set(name, list);
            }
          } else if (type === "bookmarkEnd") {
            const pairId =
              typeof obj.get("pairId") === "string"
                ? (obj.get("pairId") as string)
                : "";
            const name =
              typeof obj.get("name") === "string"
                ? (obj.get("name") as string)
                : "";
            const start = pairId
              ? openByPair.get(pairId)?.pop()
              : openUnkeyedByName.get(name)?.pop();
            if (start) {
              out.push({
                pairId: pairId || start.objId,
                name: start.name || name,
                storyId: start.storyId,
                startStoryId: start.storyId,
                endStoryId: sid,
                startObjId: start.objId,
                endObjId: objId,
                startBlockId: start.blockId,
                startOffset: start.offset,
                endBlockId: block.blockId,
                endOffset: offset,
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

export function listWordBookmarks(
  ydoc: Y.Doc,
  storyId?: string,
): WordDocBookmark[] {
  const objects = getWordDocObjects(ydoc);
  const out: WordDocBookmark[] = [];
  if (!objects) return out;

  const rootStories =
    storyId !== undefined
      ? [storyId]
      : collectStoryIds(ydoc).filter(
          (sid) => !sid.startsWith(CELL_STORY_PREFIX),
        );

  for (const sid of rootStories) {
    const openByPair = new Map<string, OpenBookmarkEntry[]>();
    const openUnkeyedByName = new Map<string, OpenBookmarkEntry[]>();
    scanStoryBookmarks(
      ydoc,
      sid,
      objects,
      openByPair,
      openUnkeyedByName,
      new Set<string>(),
      0,
      out,
    );
  }

  return out;
}

export function findWordBookmark(
  ydoc: Y.Doc,
  name: string,
): WordDocBookmark | null {
  const needle = name.trim().toLowerCase();
  if (!needle) return null;
  return (
    listWordBookmarks(ydoc).find((b) => b.name.toLowerCase() === needle) ?? null
  );
}

/**
 * Insert a paired `bookmarkStart` / `bookmarkEnd` marker pair with a shared
 * UUID `pairId`. Rejects invalid or duplicate bookmark names.
 */
export function insertWordBookmark(
  ydoc: Y.Doc,
  storyId: string,
  startBlockId: string,
  startOffset: number,
  endBlockId: string,
  endOffset: number,
  rawName: string,
  options: { readonly pairId?: string; readonly origin?: unknown } = {},
): { pairId: string; name: string; startObjId: string; endObjId: string } {
  ensureWordDocRoot(ydoc, options.origin);
  const name = normalizeBookmarkName(rawName);
  if (!name) {
    throw new Error(`Invalid Word bookmark name: "${rawName}"`);
  }
  if (findWordBookmark(ydoc, name)) {
    throw new Error(`Bookmark "${name}" already exists`);
  }
  const startText = getParagraphYText(ydoc, storyId, startBlockId);
  const endText = getParagraphYText(ydoc, storyId, endBlockId);
  if (!startText || !endText) {
    throw new Error(`Bookmark paragraphs not found in story ${storyId}`);
  }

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
        { type: "bookmarkEnd", pairId, name },
        { objId: endObjId, origin: options.origin },
      );
      startObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        startBlockId,
        a,
        { type: "bookmarkStart", pairId, name },
        { objId: startObjId, origin: options.origin },
      );
    } else {
      const ordered = listOrderedStoryBlocks(ydoc, storyId);
      const sIdx = ordered.findIndex((b) => b.blockId === startBlockId);
      const eIdx = ordered.findIndex((b) => b.blockId === endBlockId);
      if (sIdx === -1 || eIdx === -1) {
        throw new Error(`Bookmark paragraphs not indexed in story ${storyId}`);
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
        { type: "bookmarkEnd", pairId, name },
        { objId: endObjId, origin: options.origin },
      );
      startObjId = insertInlineObjectInParagraph(
        ydoc,
        storyId,
        firstBlockId,
        clampUtf16Offset(firstText, firstOffset),
        { type: "bookmarkStart", pairId, name },
        { objId: startObjId, origin: options.origin },
      );
    }
  }, options.origin);

  return { pairId, name, startObjId, endObjId };
}

export function deleteWordBookmark(
  ydoc: Y.Doc,
  nameOrPairId: string,
  origin?: unknown,
): boolean {
  const bookmarks = listWordBookmarks(ydoc);
  const needle = nameOrPairId.trim().toLowerCase();
  const target = bookmarks.find(
    (b) => b.pairId === nameOrPairId || b.name.toLowerCase() === needle,
  );
  if (!target) return false;

  ydoc.transact(() => {
    // Delete end marker first so same-paragraph startOffset stays valid.
    deleteInlineEmbedAtOffset(
      ydoc,
      target.endStoryId,
      target.endBlockId,
      target.endOffset,
      origin,
    );
    deleteInlineEmbedAtOffset(
      ydoc,
      target.startStoryId,
      target.startBlockId,
      target.startOffset,
      origin,
    );
  }, origin);

  return true;
}

/**
 * Insert a Unicode symbol or `w:sym` symbol-font character into a paragraph,
 * sanitizing `symFont` via `sanitizeWordFontName`.
 */
export function insertWordSymbol(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  symbol: { readonly char: string; readonly symFont?: string },
  options: {
    readonly attrs?: WordDocCharProps;
    readonly origin?: unknown;
  } = {},
): number {
  if (!symbol.char || symbol.char.includes("\uFFFC")) {
    throw new Error("Symbol character must be non-empty and not U+FFFC");
  }
  const attrs: WordDocCharProps = { ...options.attrs };
  const rawSymFont =
    symbol.symFont !== undefined
      ? symbol.symFont
      : typeof attrs.symFont === "string"
        ? attrs.symFont
        : undefined;
  if (rawSymFont !== undefined && rawSymFont.length > 0) {
    const cleanFont = sanitizeWordFontName(rawSymFont);
    if (!cleanFont) {
      throw new Error(`Invalid symbol font name: ${rawSymFont}`);
    }
    attrs.symFont = cleanFont;
  } else {
    delete attrs.symFont;
  }
  return insertTextInParagraph(
    ydoc,
    storyId,
    blockId,
    utf16Offset,
    symbol.char,
    Object.keys(attrs).length > 0 ? attrs : undefined,
    options.origin,
  );
}

/**
 * Insert an OMML / LaTeX equation object (`InlineObject::Equation`) into a
 * paragraph (`WD-09b-2`).
 */
export function insertWordEquation(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  options: {
    readonly linear: string;
    readonly latex?: string;
    readonly display?: boolean;
    readonly math?: unknown;
    readonly attrs?: WordDocCharProps;
    readonly objId?: string;
    readonly origin?: unknown;
  },
): { objId: string; offset: number } {
  ensureWordDocRoot(ydoc, options.origin);
  const linear = options.linear.trim();
  const latex = options.latex?.trim();
  if (!linear) {
    throw new Error("Equation source must be non-empty");
  }
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  let insertedAt = 0;
  let objId = options.objId ?? createWordDocId();
  ydoc.transact(() => {
    insertedAt = clampUtf16Offset(ytext, utf16Offset);
    objId = insertInlineObjectInParagraph(
      ydoc,
      storyId,
      blockId,
      insertedAt,
      {
        type: "equation",
        linear,
        ...(latex ? { latex } : {}),
        ...(options.display ? { display: true } : {}),
        ...(options.math !== undefined && options.math !== null
          ? { math: structuredClone(options.math) }
          : {}),
      },
      { objId, attrs: options.attrs, origin: options.origin },
    );
  }, options.origin);

  return { objId, offset: insertedAt };
}

export function getWordEquation(
  ydoc: Y.Doc,
  objId: string,
): WordDocEquationObject | null {
  const objects = getWordDocObjects(ydoc);
  const obj = objects?.get(objId);
  if (!(obj instanceof Y.Map) || obj.get("type") !== "equation") return null;
  const rawMath = obj.get("math");
  const rawLatex = obj.get("latex");
  return {
    objId,
    linear:
      typeof obj.get("linear") === "string"
        ? (obj.get("linear") as string)
        : "",
    ...(typeof rawLatex === "string" && rawLatex.trim().length > 0
      ? { latex: rawLatex.trim() }
      : {}),
    display: obj.get("display") === true,
    ...(rawMath !== undefined
      ? { math: toPlainObject(rawMath) ?? rawMath }
      : {}),
  };
}

/**
 * Update an equation's `linear`/`latex` source and/or `display` mode. When
 * source changes without an explicit `math` payload, stale cached OMML `math`
 * is cleared so server materialization re-parses the updated equation cleanly.
 */
export function updateWordEquation(
  ydoc: Y.Doc,
  objId: string,
  patch: {
    readonly linear?: string;
    readonly latex?: string;
    readonly display?: boolean;
    readonly math?: unknown | null;
    readonly origin?: unknown;
  },
): WordDocEquationObject | null {
  const objects = getWordDocObjects(ydoc);
  const obj = objects?.get(objId);
  if (!(obj instanceof Y.Map) || obj.get("type") !== "equation") return null;

  ydoc.transact(() => {
    if (patch.linear !== undefined) {
      const nextLinear = patch.linear.trim();
      if (!nextLinear) {
        throw new Error("Equation source must be non-empty");
      }
      obj.set("linear", nextLinear);
      if (patch.math === undefined) {
        obj.delete("math");
      }
    }
    if (patch.latex !== undefined) {
      const nextLatex = patch.latex.trim();
      if (!nextLatex) {
        throw new Error("Equation LaTeX source must be non-empty");
      }
      obj.set("latex", nextLatex);
      if (patch.linear === undefined) {
        obj.set("linear", nextLatex);
      }
      if (patch.math === undefined) {
        obj.delete("math");
      }
    }
    if (patch.display !== undefined) {
      if (patch.display) {
        obj.set("display", true);
      } else {
        obj.delete("display");
      }
    }
    if (patch.math !== undefined) {
      if (patch.math === null) {
        obj.delete("math");
      } else {
        obj.set("math", structuredClone(patch.math));
      }
    }
  }, patch.origin);

  return getWordEquation(ydoc, objId);
}
