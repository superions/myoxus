// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as Y from "yjs";

import {
  BODY_STORY_ID,
  clampUtf16Offset,
  collectReferencedObjectIds,
  compareOrderAndId,
  createWordDocId,
  ensureWordDocRoot,
  generateWordOrderKeyBetween,
  getParagraphYText,
  getStoryBlocksMap,
  getWordDocMeta,
  getWordDocObjects,
  getWordDocRevisions,
  getWordDocRoot,
  getWordDocStories,
  insertParagraph,
  type InsertParagraphOptions,
  type InsertParagraphResult,
  listOrderedStoryBlocks,
  mergeParagraphWithNext,
  readMapField,
  type SplitParagraphOptions,
  type SplitParagraphResult,
  toPlainObject,
  WORD_DOC_MAX_REVISIONS,
  WORD_DOC_MAX_TABLE_DEPTH,
  type WordDocCharProps,
  type WordDocInlineObject,
  type WordDocNumChange,
  type WordDocParaBlock,
  type WordDocParaProps,
  type WordDocPropChange,
  type WordDocRevisionKind,
  type WordDocRevisionMeta,
  type WordDocSectionProps,
  type WordDocTableBlock,
  type WordDocTextDeltaOp,
  type WordDocTextEmbed,
  type WordDocVMerge,
} from "./story-ops";
import {
  WORD_DOC_LOCAL_ORIGIN,
  WORD_DOC_REVISION_RECONCILE_ORIGIN,
  type WordDocUndoController,
} from "./undo";

export type WordDocMarkupViewMode = "all" | "simple" | "none" | "original";

export interface WordDocRevisionActor {
  readonly author: string;
  readonly date?: string;
  readonly dateUtc?: string;
  readonly moveName?: string;
}

export interface WordDocRevisionEntry {
  readonly revId: string;
  readonly meta: WordDocRevisionMeta;
}

export type WordDocRevisionTargetKind =
  | "run"
  | "paraMark"
  | "paraProps"
  | "sectionProps"
  | "tableProps"
  | "row"
  | "cellProps"
  | "style";

export interface WordDocRevisionOccurrence {
  readonly revId: string;
  readonly kind: WordDocRevisionKind;
  readonly targetKind: WordDocRevisionTargetKind;
  readonly storyId?: string;
  readonly blockId?: string;
  readonly utf16Offset?: number;
  readonly length?: number;
  readonly rowId?: string;
  readonly cellKey?: string;
  readonly styleId?: string;
  readonly styleSlot?: "paraChange" | "chrChange";
  readonly coexistingInsRevId?: string;
  readonly coexistingDelRevId?: string;
}

export type WordDocUndoTarget = WordDocUndoController | Y.UndoManager;

export interface WordDocTrackChangesOptions {
  readonly origin?: unknown;
  readonly revId?: string;
  readonly respectProtection?: boolean;
  readonly collapseOwnInsert?: boolean;
  readonly trackChanges?: boolean;
  /**
   * Explicitly clear formatting attributes present on the preceding `Y.Text`
   * character that are absent from `attrs`, preventing Yjs left-neighbor
   * inheritance from bleeding styles across adjacent pasted runs.
   */
  readonly exactAttrs?: boolean;
}

export interface WordDocAcceptRejectOptions {
  readonly origin?: unknown;
  readonly respectProtection?: boolean;
  readonly undo?: WordDocUndoTarget | null;
}

export interface WordDocRevisionMutationResult {
  readonly changed: boolean;
  readonly removedRevIds: readonly string[];
  readonly prunedUndoItems: number;
}

export interface WordDocProjectedRun {
  readonly insert: string | WordDocTextEmbed;
  readonly utf16Offset: number;
  readonly length: number;
  readonly props?: WordDocCharProps;
  readonly insRev?: WordDocRevisionEntry;
  readonly delRev?: WordDocRevisionEntry;
  readonly fmtChange?: WordDocPropChange<WordDocCharProps> & {
    readonly meta?: WordDocRevisionMeta;
  };
}

export interface WordDocRevisionSummary {
  readonly insertRevIds: readonly string[];
  readonly deleteRevIds: readonly string[];
  readonly formatRevIds: readonly string[];
}

export interface WordDocProjectedPara {
  readonly kind: "para";
  readonly blockId: string;
  readonly mergedBlockIds: readonly string[];
  readonly order: string;
  readonly props?: WordDocParaProps;
  readonly mark?: WordDocCharProps;
  readonly section?: WordDocSectionProps;
  readonly runs: readonly WordDocProjectedRun[];
  readonly text: string;
  readonly hasRevisionBar: boolean;
  readonly revisionSummary: WordDocRevisionSummary;
}

export interface WordDocProjectedTableCell {
  readonly cellKey: string;
  readonly rowId: string;
  readonly startColId: string;
  readonly endColId: string;
  readonly vmerge: WordDocVMerge;
  readonly props?: Record<string, unknown>;
  readonly controls?: Record<string, unknown>;
  readonly storyId: string;
  readonly fmtChange?: WordDocPropChange<Record<string, unknown>> & {
    readonly meta?: WordDocRevisionMeta;
  };
  readonly blocks: readonly WordDocProjectedBlock[];
}

export interface WordDocProjectedTableRow {
  readonly rowId: string;
  readonly order: string;
  readonly props?: Record<string, unknown>;
  readonly controls?: Record<string, unknown>;
  readonly deletedRev?: WordDocRevisionEntry;
  readonly fmtChange?: WordDocPropChange<Record<string, unknown>> & {
    readonly meta?: WordDocRevisionMeta;
  };
  readonly cells: readonly WordDocProjectedTableCell[];
  readonly hasRevisionBar: boolean;
}

export interface WordDocProjectedTable {
  readonly kind: "table";
  readonly blockId: string;
  readonly order: string;
  readonly props?: Record<string, unknown>;
  readonly controls?: Record<string, unknown>;
  readonly fmtChange?: WordDocPropChange<Record<string, unknown>> & {
    readonly meta?: WordDocRevisionMeta;
  };
  readonly gridCols: ReadonlyArray<{
    readonly colId: string;
    readonly order: string;
    readonly width: number;
  }>;
  readonly rows: readonly WordDocProjectedTableRow[];
  readonly hasRevisionBar: boolean;
}

export type WordDocProjectedBlock =
  WordDocProjectedPara | WordDocProjectedTable;

export interface WordDocTrackedInsertParagraphOptions extends Omit<
  InsertParagraphOptions,
  "origin"
> {
  readonly origin?: unknown;
  readonly revId?: string;
  readonly respectProtection?: boolean;
  readonly trackChanges?: boolean;
}

export interface WordDocTrackedSplitParagraphOptions extends Omit<
  SplitParagraphOptions,
  "origin"
> {
  readonly origin?: unknown;
  readonly revId?: string;
  readonly respectProtection?: boolean;
  readonly trackChanges?: boolean;
}

export interface WordDocTrackedSplitParagraphResult extends SplitParagraphResult {
  readonly revId?: string;
}

export interface WordDocTrackedInsertParagraphResult extends InsertParagraphResult {
  readonly revId?: string;
}

export type WordDocSectionTarget =
  | { readonly kind: "lastSection" }
  | {
      readonly kind: "para";
      readonly storyId: string;
      readonly blockId: string;
    };

const CHAR_NON_FORMATTING_KEYS = new Set([
  "ins",
  "del",
  "fmtChange",
  "link",
  "linkTooltip",
  "linkHistory",
]);

const PARA_NON_FORMATTING_KEYS = new Set([
  "ins",
  "del",
  "fmtChange",
  "numChange",
]);

const ROW_NON_FORMATTING_KEYS = new Set(["ins", "del", "fmtChange"]);
const GENERIC_NON_FORMATTING_KEYS = new Set(["fmtChange"]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function asNonEmptyString(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function readPropChange(
  raw: unknown,
): WordDocPropChange<Record<string, unknown>> | undefined {
  const plain = toPlainObject(raw);
  if (!plain) return undefined;
  const rev = asNonEmptyString(plain.rev);
  if (!rev) return undefined;
  const old = toPlainObject(plain.old) ?? {};
  return {
    rev,
    ...(typeof plain.author === "string" ? { author: plain.author } : {}),
    ...(typeof plain.date === "string" ? { date: plain.date } : {}),
    old,
  };
}

function readNumChange(raw: unknown): WordDocNumChange | undefined {
  const plain = toPlainObject(raw);
  if (!plain) return undefined;
  const rev = asNonEmptyString(plain.rev);
  if (!rev) return undefined;
  return {
    rev,
    ...(typeof plain.original === "string" ? { original: plain.original } : {}),
  };
}

function extractFormattingProps(
  props: Record<string, unknown> | undefined,
  excludedKeys: ReadonlySet<string>,
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (!props) return out;
  for (const [key, val] of Object.entries(props)) {
    if (excludedKeys.has(key) || val === undefined || val === null) continue;
    out[key] = structuredClone(val);
  }
  return out;
}

function stripRevisionKeysFromCharProps(
  props: WordDocCharProps | undefined,
): WordDocCharProps | undefined {
  if (!props) return undefined;
  const out: Record<string, unknown> = {};
  for (const [key, val] of Object.entries(props)) {
    if (
      key === "ins" ||
      key === "del" ||
      key === "fmtChange" ||
      val === undefined ||
      val === null
    ) {
      continue;
    }
    out[key] = structuredClone(val);
  }
  return Object.keys(out).length > 0 ? (out as WordDocCharProps) : undefined;
}

function stripRevisionKeysFromGenericProps(
  props: Record<string, unknown> | undefined,
  keysToStrip: readonly string[],
): Record<string, unknown> | undefined {
  if (!props) return undefined;
  const stripSet = new Set(keysToStrip);
  const out: Record<string, unknown> = {};
  for (const [key, val] of Object.entries(props)) {
    if (stripSet.has(key) || val === undefined || val === null) continue;
    out[key] = structuredClone(val);
  }
  return Object.keys(out).length > 0 ? out : undefined;
}

function restoreCharPropsFromOld(
  currentProps: Record<string, unknown> | undefined,
  oldProps: Record<string, unknown>,
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (currentProps) {
    for (const key of ["ins", "del", "link", "linkTooltip", "linkHistory"]) {
      if (currentProps[key] !== undefined && currentProps[key] !== null) {
        out[key] = structuredClone(currentProps[key]);
      }
    }
  }
  for (const [key, val] of Object.entries(oldProps)) {
    if (
      CHAR_NON_FORMATTING_KEYS.has(key) ||
      val === undefined ||
      val === null
    ) {
      continue;
    }
    out[key] = structuredClone(val);
  }
  return out;
}

function restoreGenericPropsFromOld(
  currentProps: Record<string, unknown> | undefined,
  oldProps: Record<string, unknown>,
  preservedKeys: readonly string[],
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  const preserved = new Set(preservedKeys);
  if (currentProps) {
    for (const key of preserved) {
      if (currentProps[key] !== undefined && currentProps[key] !== null) {
        out[key] = structuredClone(currentProps[key]);
      }
    }
  }
  for (const [key, val] of Object.entries(oldProps)) {
    if (
      preserved.has(key) ||
      key === "fmtChange" ||
      val === undefined ||
      val === null
    ) {
      continue;
    }
    out[key] = structuredClone(val);
  }
  return out;
}

function normalizeRevisionMeta(raw: unknown): WordDocRevisionMeta | undefined {
  const obj = toPlainObject(raw);
  if (!obj) return undefined;
  const kind = obj.kind;
  if (kind !== "insert" && kind !== "delete" && kind !== "format") {
    return undefined;
  }
  const author = typeof obj.author === "string" ? obj.author : "";
  const date = typeof obj.date === "string" ? obj.date : "";
  return {
    kind,
    author,
    date,
    ...(typeof obj.moveName === "string" && obj.moveName.length > 0
      ? { moveName: obj.moveName }
      : {}),
    ...(typeof obj.dateUtc === "string" && obj.dateUtc.length > 0
      ? { dateUtc: obj.dateUtc }
      : {}),
  };
}

function buildRevisionMeta(
  kind: WordDocRevisionKind,
  actor: WordDocRevisionActor,
): WordDocRevisionMeta {
  const now = new Date().toISOString();
  const date = actor.date ?? now;
  const dateUtc = actor.dateUtc ?? (actor.date ? undefined : now);
  return {
    kind,
    author: actor.author,
    date,
    ...(actor.moveName ? { moveName: actor.moveName } : {}),
    ...(dateUtc ? { dateUtc } : {}),
  };
}

function readSettingsObject(ydoc: Y.Doc): Record<string, unknown> | undefined {
  const meta = getWordDocMeta(ydoc);
  if (!meta) return undefined;
  return toPlainObject(meta.get("settings"));
}

export function isTrackChangesEnabled(ydoc: Y.Doc): boolean {
  const settings = readSettingsObject(ydoc);
  return settings?.trackChanges === true;
}

export function isTrackChangesLocked(ydoc: Y.Doc): boolean {
  const settings = readSettingsObject(ydoc);
  return settings?.protection === "trackedChanges";
}

function assertTrackChangesUnlocked(
  ydoc: Y.Doc,
  respectProtection = true,
): void {
  if (respectProtection && isTrackChangesLocked(ydoc)) {
    throw new Error(
      "Track Changes cannot be disabled or accepted/rejected while document protection is enforced",
    );
  }
}

export function setTrackChangesEnabled(
  ydoc: Y.Doc,
  enabled: boolean,
  options: {
    readonly origin?: unknown;
    readonly respectProtection?: boolean;
  } = {},
): void {
  if (!enabled) {
    assertTrackChangesUnlocked(ydoc, options.respectProtection !== false);
  }
  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  ensureWordDocRoot(ydoc, origin);
  const meta = getWordDocMeta(ydoc);
  if (!meta) return;

  ydoc.transact(() => {
    const rawSettings = meta.get("settings");
    if (rawSettings instanceof Y.Map) {
      rawSettings.set("trackChanges", enabled);
      return;
    }
    const settings = toPlainObject(rawSettings) ?? {};
    settings.trackChanges = enabled;
    meta.set("settings", settings);
  }, origin);
}

export function getRevisionMeta(
  ydoc: Y.Doc,
  revId: string,
): WordDocRevisionMeta | undefined {
  const revisions = getWordDocRevisions(ydoc);
  if (!revisions) return undefined;
  return normalizeRevisionMeta(revisions.get(revId));
}

export function listRevisions(ydoc: Y.Doc): WordDocRevisionEntry[] {
  const revisions = getWordDocRevisions(ydoc);
  if (!revisions) return [];
  const entries: WordDocRevisionEntry[] = [];
  revisions.forEach((raw, revId) => {
    const meta = normalizeRevisionMeta(raw);
    if (meta) {
      entries.push({ revId, meta });
    }
  });
  entries.sort((a, b) => {
    if (a.meta.date !== b.meta.date) return a.meta.date < b.meta.date ? -1 : 1;
    return a.revId < b.revId ? -1 : a.revId > b.revId ? 1 : 0;
  });
  return entries;
}

/**
 * Record a new revision entry in `myoxus:word-doc.revisions` (which sits
 * outside `Y.UndoManager` scope).
 */
export function createRevision(
  ydoc: Y.Doc,
  kind: WordDocRevisionKind,
  actor: WordDocRevisionActor,
  origin: unknown = WORD_DOC_LOCAL_ORIGIN,
  revId: string = createWordDocId(),
): string {
  ensureWordDocRoot(ydoc, origin);
  const revisions = getWordDocRevisions(ydoc);
  if (!revisions) {
    throw new Error("Missing WordDoc revisions map");
  }
  if (!revisions.has(revId) && revisions.size >= WORD_DOC_MAX_REVISIONS) {
    throw new Error(
      `Exceeded WORD_DOC_MAX_REVISIONS (${WORD_DOC_MAX_REVISIONS})`,
    );
  }
  const meta = buildRevisionMeta(kind, actor);
  ydoc.transact(() => {
    revisions.set(revId, meta);
  }, origin);
  return revId;
}

function ensureRevisionInTx(
  ydoc: Y.Doc,
  kind: WordDocRevisionKind,
  actor: WordDocRevisionActor,
  preferredRevId?: string,
): string {
  const revisions = getWordDocRevisions(ydoc);
  if (!revisions) {
    throw new Error("Missing WordDoc revisions map");
  }
  const revId = preferredRevId ?? createWordDocId();
  if (!revisions.has(revId)) {
    if (revisions.size >= WORD_DOC_MAX_REVISIONS) {
      throw new Error(
        `Exceeded WORD_DOC_MAX_REVISIONS (${WORD_DOC_MAX_REVISIONS})`,
      );
    }
    revisions.set(revId, buildRevisionMeta(kind, actor));
  }
  return revId;
}

function shouldTrackChanges(
  ydoc: Y.Doc,
  options?: {
    readonly trackChanges?: boolean;
    readonly respectProtection?: boolean;
  },
): boolean {
  if (options?.respectProtection !== false && isTrackChangesLocked(ydoc)) {
    if (options?.trackChanges === false) {
      throw new Error(
        "Untracked edits are forbidden while Track Changes protection is enforced",
      );
    }
    return true;
  }
  return options?.trackChanges ?? isTrackChangesEnabled(ydoc);
}

function getInlineObjPlainText(
  objects: Y.Map<unknown> | undefined,
  objId: string,
): string {
  const rawObj = objects?.get(objId);
  if (
    !(rawObj instanceof Y.Map) &&
    !(typeof rawObj === "object" && rawObj !== null)
  ) {
    return "";
  }
  const container = rawObj as Y.Map<unknown> | Record<string, unknown>;
  const objType = readMapField(container, "type");
  if (objType === "field") {
    const val = readMapField(container, "result");
    return typeof val === "string" ? val : "";
  }
  if (objType === "equation") {
    const val = readMapField(container, "linear");
    return typeof val === "string" ? val : "";
  }
  if (objType === "ruby") {
    const val = readMapField(container, "base");
    return typeof val === "string" ? val : "";
  }
  if (objType === "positionalTab") {
    return "\t";
  }
  if (objType === "opaque") {
    const val = readMapField(container, "text");
    return typeof val === "string" ? val : "";
  }
  return "";
}

function readBlockPlainMap(
  blockMap: Y.Map<unknown>,
  key: string,
): Record<string, unknown> | undefined {
  return toPlainObject(blockMap.get(key));
}

function writeBlockPlainMap(
  blockMap: Y.Map<unknown>,
  key: string,
  value: Record<string, unknown> | undefined,
): void {
  if (!value || Object.keys(value).length === 0) {
    blockMap.delete(key);
    return;
  }
  blockMap.set(key, structuredClone(value));
}

function setNestedEntryProps(
  containerMap: Y.Map<unknown>,
  entryKey: string,
  nextProps: Record<string, unknown> | undefined,
): void {
  const rawEntry = containerMap.get(entryKey);
  if (rawEntry instanceof Y.Map) {
    if (!nextProps || Object.keys(nextProps).length === 0) {
      rawEntry.delete("props");
    } else {
      rawEntry.set("props", structuredClone(nextProps));
    }
    return;
  }
  const plainEntry = toPlainObject(rawEntry);
  if (!plainEntry) return;
  if (!nextProps || Object.keys(nextProps).length === 0) {
    delete plainEntry.props;
  } else {
    plainEntry.props = structuredClone(nextProps);
  }
  containerMap.set(entryKey, plainEntry);
}

function applyTrackedFmtChangeToRecord(
  current: Record<string, unknown> | undefined,
  patch: Record<string, unknown>,
  excludedKeys: ReadonlySet<string>,
  revId: string,
): Record<string, unknown> | undefined {
  const next: Record<string, unknown> = current ? structuredClone(current) : {};
  const existingFmt = readPropChange(next.fmtChange);

  // Preserve earliest unaccepted `old` formatting properties!
  const earliestOld = existingFmt
    ? existingFmt.old
    : extractFormattingProps(current, excludedKeys);

  for (const [key, val] of Object.entries(patch)) {
    if (excludedKeys.has(key)) continue;
    if (val === undefined || val === null) {
      delete next[key];
    } else {
      next[key] = structuredClone(val);
    }
  }

  next.fmtChange = {
    rev: revId,
    old: earliestOld,
  };

  return Object.keys(next).length > 0 ? next : undefined;
}

function applyUntrackedPatchToRecord(
  current: Record<string, unknown> | undefined,
  patch: Record<string, unknown>,
  excludedKeys: ReadonlySet<string>,
): Record<string, unknown> | undefined {
  const next: Record<string, unknown> = current ? structuredClone(current) : {};
  for (const [key, val] of Object.entries(patch)) {
    if (excludedKeys.has(key)) continue;
    if (val === undefined || val === null) {
      delete next[key];
    } else {
      next[key] = structuredClone(val);
    }
  }
  return Object.keys(next).length > 0 ? next : undefined;
}

/**
 * Prevent `Y.Text` attribute inheritance from leaking adjacent `ins`, `del`,
 * or `fmtChange` attributes onto untracked text inserted right after a revised run.
 */
function buildInsertAttrsForTrackChanges(
  ytext: Y.Text,
  pos: number,
  attrs: WordDocCharProps | undefined,
  insRevId: string | undefined,
  exactAttrs = false,
): Record<string, unknown> | undefined {
  const out: Record<string, unknown> = {};
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) {
      if (k === "ins" || k === "del" || k === "fmtChange") continue;
      if (v !== undefined && v !== null) {
        out[k] = structuredClone(v);
      }
    }
  }
  if (insRevId) {
    out.ins = insRevId;
    if (!exactAttrs) {
      return out;
    }
  }

  if (pos > 0) {
    let cursor = 0;
    for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const opEnd = cursor + len;
      if (pos > cursor && pos <= opEnd) {
        if (exactAttrs && op.attributes) {
          for (const key of Object.keys(op.attributes)) {
            if (key === "ins" && insRevId) continue;
            if (!Object.prototype.hasOwnProperty.call(out, key)) {
              out[key] = null;
            }
          }
        } else {
          if (op.attributes?.ins) out.ins = null;
          if (op.attributes?.del) out.del = null;
          if (op.attributes?.fmtChange) out.fmtChange = null;
        }
        break;
      }
      cursor = opEnd;
    }
  }

  return Object.keys(out).length > 0 ? out : undefined;
}

export function trackedInsertText(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  text: string,
  attrs: WordDocCharProps | undefined,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly nextOffset: number; readonly revId?: string } {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }
  const clean = text.replaceAll("\uFFFC", "");
  if (!clean) {
    return { nextOffset: clampUtf16Offset(ytext, utf16Offset) };
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let insertedAt = 0;
  let revId: string | undefined;

  ydoc.transact(() => {
    insertedAt = clampUtf16Offset(ytext, utf16Offset);
    if (track) {
      revId = ensureRevisionInTx(ydoc, "insert", actor, options.revId);
    }
    const insertAttrs = buildInsertAttrsForTrackChanges(
      ytext,
      insertedAt,
      attrs,
      revId,
      Boolean(options.exactAttrs),
    );
    ytext.insert(insertedAt, clean, insertAttrs);
  }, origin);

  return {
    nextOffset: insertedAt + clean.length,
    ...(revId ? { revId } : {}),
  };
}

export function trackedInsertInlineObject(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  objectPayload: WordDocInlineObject,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions & {
    readonly objId?: string;
    readonly attrs?: WordDocCharProps;
  } = {},
): { readonly objId: string; readonly revId?: string } {
  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  ensureWordDocRoot(ydoc, origin);
  const objects = getWordDocObjects(ydoc);
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!objects || !ytext) {
    throw new Error(`Cannot insert inline object in ${storyId}/${blockId}`);
  }

  const objId = options.objId ?? createWordDocId();
  let revId: string | undefined;

  ydoc.transact(() => {
    if (track) {
      revId = ensureRevisionInTx(ydoc, "insert", actor, options.revId);
    }
    const objMap = new Y.Map<unknown>();
    for (const [key, val] of Object.entries(objectPayload)) {
      if (val !== undefined && val !== null) {
        objMap.set(key, structuredClone(val));
      }
    }
    objects.set(objId, objMap);

    const pos = clampUtf16Offset(ytext, utf16Offset);
    const insertAttrs = buildInsertAttrsForTrackChanges(
      ytext,
      pos,
      options.attrs,
      revId,
    );
    ytext.insertEmbed(pos, { objId }, insertAttrs);
  }, origin);

  return { objId, ...(revId ? { revId } : {}) };
}

export function trackedInsertBreak(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  breakType: "page" | "column",
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions & {
    readonly attrs?: WordDocCharProps;
  } = {},
): { readonly nextOffset: number; readonly revId?: string } {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let pos = 0;
  let revId: string | undefined;

  ydoc.transact(() => {
    pos = clampUtf16Offset(ytext, utf16Offset);
    if (track) {
      revId = ensureRevisionInTx(ydoc, "insert", actor, options.revId);
    }
    const insertAttrs = buildInsertAttrsForTrackChanges(
      ytext,
      pos,
      options.attrs,
      revId,
    );
    ytext.insertEmbed(pos, { kind: "break", breakType }, insertAttrs);
  }, origin);

  return { nextOffset: pos + 1, ...(revId ? { revId } : {}) };
}

/**
 * Delete a UTF-16 range `[utf16Offset, utf16Offset + length)` in a paragraph.
 * When Track Changes is active, marks non-deleted slices with `del: revId`
 * while preserving any existing `ins` revision (coexisting `revIns` + `revDel`),
 * unless `collapseOwnInsert` is true and the slice is an unaccepted `ins` by
 * the same author.
 */
export function trackedDeleteRange(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  length: number,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string; readonly deletedPhysically: boolean } {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext || length <= 0) {
    return { deletedPhysically: false };
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let createdRevId: string | undefined;
  let deletedPhysically = false;

  ydoc.transact(() => {
    const start = clampUtf16Offset(ytext, utf16Offset);
    const end = clampUtf16Offset(ytext, start + length);
    if (end <= start) return;

    if (!track) {
      const removedObjIds: string[] = [];
      let cursor = 0;
      for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
        const len = typeof op.insert === "string" ? op.insert.length : 1;
        const opEnd = cursor + len;
        if (
          opEnd > start &&
          cursor < end &&
          isRecord(op.insert) &&
          typeof op.insert.objId === "string"
        ) {
          removedObjIds.push(op.insert.objId);
        }
        cursor = opEnd;
      }
      ytext.delete(start, end - start);
      pruneObjectsIfUnreferenced(ydoc, removedObjIds);
      deletedPhysically = true;
      return;
    }

    const slices: Array<{
      start: number;
      len: number;
      ins?: string;
      del?: string;
      objId?: string;
    }> = [];
    let cursor = 0;
    for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const opEnd = cursor + len;
      if (opEnd > start && cursor < end) {
        const s = Math.max(start, cursor);
        const e = Math.min(end, opEnd);
        if (e > s) {
          slices.push({
            start: s,
            len: e - s,
            ins: asNonEmptyString(op.attributes?.ins),
            del: asNonEmptyString(op.attributes?.del),
            objId:
              isRecord(op.insert) && typeof op.insert.objId === "string"
                ? op.insert.objId
                : undefined,
          });
        }
      }
      cursor = opEnd;
    }

    const removedObjIds: string[] = [];
    for (let i = slices.length - 1; i >= 0; i--) {
      const slice = slices[i];
      if (
        options.collapseOwnInsert &&
        slice.ins &&
        !slice.del &&
        getRevisionMeta(ydoc, slice.ins)?.author === actor.author
      ) {
        ytext.delete(slice.start, slice.len);
        if (slice.objId) removedObjIds.push(slice.objId);
        deletedPhysically = true;
        continue;
      }
      if (!slice.del) {
        createdRevId =
          createdRevId ??
          ensureRevisionInTx(ydoc, "delete", actor, options.revId);
        ytext.format(slice.start, slice.len, { del: createdRevId });
      }
    }

    if (removedObjIds.length > 0) {
      pruneObjectsIfUnreferenced(ydoc, removedObjIds);
    }
    if (options.collapseOwnInsert && deletedPhysically) {
      pruneOrphanRevisionsInTx(ydoc);
    }
  }, origin);

  return {
    ...(createdRevId ? { revId: createdRevId } : {}),
    deletedPhysically,
  };
}

/**
 * Format a UTF-16 range `[utf16Offset, utf16Offset + length)` in a paragraph.
 * When Track Changes is active, preserves the earliest unaccepted `fmtChange.old`
 * properties per sub-run (updating `fmtChange.rev` to the new revision ID) and
 * records only formatting properties in `old` (never nested `ins`/`del`/`fmtChange`/links).
 */
export function trackedFormatRange(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  length: number,
  attrsPatch: Partial<Record<keyof WordDocCharProps, unknown>>,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string } {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext || length <= 0) return {};

  const sanitizedPatch: Record<string, unknown> = {};
  for (const [key, val] of Object.entries(attrsPatch)) {
    if (key === "ins" || key === "del" || key === "fmtChange") continue;
    sanitizedPatch[key] = val === undefined ? null : structuredClone(val);
  }
  if (Object.keys(sanitizedPatch).length === 0) return {};

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let revId: string | undefined;

  ydoc.transact(() => {
    const start = clampUtf16Offset(ytext, utf16Offset);
    const end = clampUtf16Offset(ytext, start + length);
    if (end <= start) return;

    if (!track) {
      ytext.format(start, end - start, sanitizedPatch);
      return;
    }

    const segments: Array<{
      start: number;
      len: number;
      attrs?: Readonly<WordDocCharProps>;
    }> = [];
    let cursor = 0;
    for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
      const len = typeof op.insert === "string" ? op.insert.length : 1;
      const opEnd = cursor + len;
      if (opEnd > start && cursor < end) {
        const s = Math.max(start, cursor);
        const e = Math.min(end, opEnd);
        if (e > s) {
          segments.push({ start: s, len: e - s, attrs: op.attributes });
        }
      }
      cursor = opEnd;
    }

    for (const seg of segments) {
      const insRev = asNonEmptyString(seg.attrs?.ins);
      const existingFmt = readPropChange(seg.attrs?.fmtChange);
      if (options.revId && insRev === options.revId && !existingFmt) {
        ytext.format(seg.start, seg.len, sanitizedPatch);
        continue;
      }

      revId = revId ?? ensureRevisionInTx(ydoc, "format", actor, options.revId);
      const earliestOld = existingFmt
        ? existingFmt.old
        : extractFormattingProps(
            seg.attrs as Record<string, unknown> | undefined,
            CHAR_NON_FORMATTING_KEYS,
          );

      ytext.format(seg.start, seg.len, {
        ...sanitizedPatch,
        fmtChange: {
          rev: revId,
          old: earliestOld,
        },
      });
    }
  }, origin);

  return revId ? { revId } : {};
}

export function trackedInsertParagraph(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
  actor: WordDocRevisionActor,
  options: WordDocTrackedInsertParagraphOptions = {},
): WordDocTrackedInsertParagraphResult {
  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);

  if (!track) {
    return insertParagraph(ydoc, storyId, { ...options, origin });
  }

  ensureWordDocRoot(ydoc, origin);
  let revId: string | undefined;
  let result!: InsertParagraphResult;

  ydoc.transact(() => {
    revId = ensureRevisionInTx(ydoc, "insert", actor, options.revId);
    const mark: WordDocCharProps = {
      ...(options.mark ? structuredClone(options.mark) : {}),
      ins: revId,
    };
    result = insertParagraph(ydoc, storyId, {
      ...options,
      mark,
      origin,
    });
  }, origin);

  return { ...result, ...(revId ? { revId } : {}) };
}

/**
 * Split a paragraph at `utf16Offset`. When Track Changes is active, marks the
 * newly created paragraph break on the left paragraph (`mark.ins = revId`) while
 * keeping the original paragraph mark on the right paragraph.
 */
export function trackedSplitParagraph(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  utf16Offset: number,
  actor: WordDocRevisionActor,
  options: WordDocTrackedSplitParagraphOptions = {},
): WordDocTrackedSplitParagraphResult {
  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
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
  const rightBlockId = options.rightBlockId ?? createWordDocId();
  let revId: string | undefined;

  ydoc.transact(() => {
    const splitAt = clampUtf16Offset(leftText, utf16Offset);
    const totalLen = leftText.length;
    const deltas = leftText.toDelta() as WordDocTextDeltaOp[];
    const rightDeltas: Array<{
      insert: string | WordDocTextEmbed;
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
              : (structuredClone(op.insert) as WordDocTextEmbed),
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

    const leftProps = readBlockPlainMap(rawLeft, "props");
    const applyNextStyle = Boolean(
      options.nextStyleId && rightDeltas.length === 0,
    );
    if (applyNextStyle) {
      // Start a clean following paragraph under `nextStyleId` without copying
      // heading direct overrides or historical `fmtChange`/`numChange` metadata.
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

    const leftMark = readBlockPlainMap(rawLeft, "mark");
    if (leftMark && Object.keys(leftMark).length > 0) {
      if (applyNextStyle) {
        const preservedMark: Record<string, unknown> = {};
        if (typeof leftMark.del === "string") preservedMark.del = leftMark.del;
        if (typeof leftMark.ins === "string") preservedMark.ins = leftMark.ins;
        if (Object.keys(preservedMark).length > 0) {
          rightBlock.set("mark", preservedMark);
        }
      } else {
        rightBlock.set("mark", structuredClone(leftMark));
      }
    }

    const leftSection = readBlockPlainMap(rawLeft, "section");
    if (leftSection && Object.keys(leftSection).length > 0) {
      rightBlock.set("section", leftSection);
      rawLeft.delete("section");
    }

    if (track) {
      revId = ensureRevisionInTx(ydoc, "insert", actor, options.revId);
      const cleanLeftMark =
        stripRevisionKeysFromCharProps(
          leftMark as WordDocCharProps | undefined,
        ) ?? {};
      cleanLeftMark.ins = revId;
      writeBlockPlainMap(rawLeft, "mark", cleanLeftMark);
    }

    const rightText = new Y.Text();
    if (rightDeltas.length > 0) {
      rightText.applyDelta(rightDeltas);
    }
    rightBlock.set("text", rightText);
    blocksMap!.set(rightBlockId, rightBlock);
  }, origin);

  return {
    leftBlockId: blockId,
    rightBlockId,
    rightOrder,
    ...(revId ? { revId } : {}),
  };
}

/**
 * Mark a paragraph's trailing paragraph mark (`para.mark.del`) as deleted when
 * Track Changes is active (preserving any existing `mark.ins` / `mark.fmtChange`),
 * or physically merge with the next paragraph when Track Changes is off.
 */
export function trackedDeleteParagraphMark(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string; readonly mergedPhysically: boolean } {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const blockMap = blocksMap?.get(blockId);
  if (!(blockMap instanceof Y.Map) || blockMap.get("kind") !== "para") {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);

  if (!track) {
    const merged = mergeParagraphWithNext(ydoc, storyId, blockId, origin);
    return { mergedPhysically: merged !== null };
  }

  let revId: string | undefined;
  ydoc.transact(() => {
    const mark = readBlockPlainMap(blockMap, "mark") ?? {};
    const existingDel = asNonEmptyString(mark.del);
    if (existingDel) {
      revId = existingDel;
      return;
    }
    revId = ensureRevisionInTx(ydoc, "delete", actor, options.revId);
    mark.del = revId;
    writeBlockPlainMap(blockMap, "mark", mark);
  }, origin);

  return { ...(revId ? { revId } : {}), mergedPhysically: false };
}

export function trackedFormatParagraphMark(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  patch: Partial<Record<keyof WordDocCharProps, unknown>>,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string } {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const blockMap = blocksMap?.get(blockId);
  if (!(blockMap instanceof Y.Map) || blockMap.get("kind") !== "para") {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let revId: string | undefined;

  ydoc.transact(() => {
    const current = readBlockPlainMap(blockMap, "mark");
    if (!track) {
      const next = applyUntrackedPatchToRecord(
        current,
        patch,
        CHAR_NON_FORMATTING_KEYS,
      );
      writeBlockPlainMap(blockMap, "mark", next);
      return;
    }
    revId = ensureRevisionInTx(ydoc, "format", actor, options.revId);
    const next = applyTrackedFmtChangeToRecord(
      current,
      patch,
      CHAR_NON_FORMATTING_KEYS,
      revId,
    );
    writeBlockPlainMap(blockMap, "mark", next);
  }, origin);

  return revId ? { revId } : {};
}

export function trackedFormatParagraphProps(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  patch: Partial<Record<keyof WordDocParaProps, unknown>>,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions & {
    readonly numChangeOriginal?: string;
  } = {},
): { readonly revId?: string } {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const blockMap = blocksMap?.get(blockId);
  if (!(blockMap instanceof Y.Map) || blockMap.get("kind") !== "para") {
    throw new Error(`Paragraph not found: ${storyId}/${blockId}`);
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let revId: string | undefined;

  ydoc.transact(() => {
    const current = readBlockPlainMap(blockMap, "props");
    if (!track) {
      const next = applyUntrackedPatchToRecord(
        current,
        patch,
        PARA_NON_FORMATTING_KEYS,
      );
      writeBlockPlainMap(blockMap, "props", next);
      return;
    }
    revId = ensureRevisionInTx(ydoc, "format", actor, options.revId);
    const next = applyTrackedFmtChangeToRecord(
      current,
      patch,
      PARA_NON_FORMATTING_KEYS,
      revId,
    );
    if (
      next &&
      "numbering" in patch &&
      options.numChangeOriginal !== undefined &&
      !readNumChange(next.numChange)
    ) {
      next.numChange = {
        rev: revId,
        original: options.numChangeOriginal,
      };
    }
    writeBlockPlainMap(blockMap, "props", next);
  }, origin);

  return revId ? { revId } : {};
}

export function trackedFormatSectionProps(
  ydoc: Y.Doc,
  target: WordDocSectionTarget,
  patch: Partial<Record<keyof WordDocSectionProps, unknown>>,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string } {
  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  ensureWordDocRoot(ydoc, origin);
  let revId: string | undefined;

  ydoc.transact(() => {
    let current: Record<string, unknown> | undefined;
    let writeBack: (next: Record<string, unknown> | undefined) => void;

    if (target.kind === "lastSection") {
      const meta = getWordDocMeta(ydoc);
      if (!meta) throw new Error("Missing WordDoc meta map");
      current = toPlainObject(meta.get("lastSection"));
      writeBack = (next) => {
        if (!next || Object.keys(next).length === 0) {
          meta.delete("lastSection");
        } else {
          meta.set("lastSection", next);
        }
      };
    } else {
      const blocksMap = getStoryBlocksMap(ydoc, target.storyId);
      const blockMap = blocksMap?.get(target.blockId);
      if (!(blockMap instanceof Y.Map) || blockMap.get("kind") !== "para") {
        throw new Error(
          `Paragraph not found: ${target.storyId}/${target.blockId}`,
        );
      }
      current = readBlockPlainMap(blockMap, "section");
      writeBack = (next) => writeBlockPlainMap(blockMap, "section", next);
    }

    if (!track) {
      writeBack(
        applyUntrackedPatchToRecord(
          current,
          patch,
          GENERIC_NON_FORMATTING_KEYS,
        ),
      );
      return;
    }
    revId = ensureRevisionInTx(ydoc, "format", actor, options.revId);
    writeBack(
      applyTrackedFmtChangeToRecord(
        current,
        patch,
        GENERIC_NON_FORMATTING_KEYS,
        revId,
      ),
    );
  }, origin);

  return revId ? { revId } : {};
}

export function trackedFormatTableProps(
  ydoc: Y.Doc,
  storyId: string,
  tableBlockId: string,
  patch: Record<string, unknown>,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string } {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const tableMap = blocksMap?.get(tableBlockId);
  if (!(tableMap instanceof Y.Map) || tableMap.get("kind") !== "table") {
    throw new Error(`Table not found: ${storyId}/${tableBlockId}`);
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let revId: string | undefined;

  ydoc.transact(() => {
    const current = readBlockPlainMap(tableMap, "props");
    if (!track) {
      writeBlockPlainMap(
        tableMap,
        "props",
        applyUntrackedPatchToRecord(
          current,
          patch,
          GENERIC_NON_FORMATTING_KEYS,
        ),
      );
      return;
    }
    revId = ensureRevisionInTx(ydoc, "format", actor, options.revId);
    writeBlockPlainMap(
      tableMap,
      "props",
      applyTrackedFmtChangeToRecord(
        current,
        patch,
        GENERIC_NON_FORMATTING_KEYS,
        revId,
      ),
    );
  }, origin);

  return revId ? { revId } : {};
}

export function trackedFormatRowProps(
  ydoc: Y.Doc,
  storyId: string,
  tableBlockId: string,
  rowId: string,
  patch: Record<string, unknown>,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string } {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const tableMap = blocksMap?.get(tableBlockId);
  const rowsMap = tableMap instanceof Y.Map ? tableMap.get("rows") : undefined;
  if (!(rowsMap instanceof Y.Map) || !rowsMap.has(rowId)) {
    throw new Error(`Table row not found: ${storyId}/${tableBlockId}/${rowId}`);
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let revId: string | undefined;

  ydoc.transact(() => {
    const rawRow = rowsMap.get(rowId) as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const current = toPlainObject(readMapField(rawRow, "props"));
    if (!track) {
      setNestedEntryProps(
        rowsMap,
        rowId,
        applyUntrackedPatchToRecord(current, patch, ROW_NON_FORMATTING_KEYS),
      );
      return;
    }
    revId = ensureRevisionInTx(ydoc, "format", actor, options.revId);
    setNestedEntryProps(
      rowsMap,
      rowId,
      applyTrackedFmtChangeToRecord(
        current,
        patch,
        ROW_NON_FORMATTING_KEYS,
        revId,
      ),
    );
  }, origin);

  return revId ? { revId } : {};
}

export function trackedDeleteTableRow(
  ydoc: Y.Doc,
  storyId: string,
  tableBlockId: string,
  rowId: string,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string; readonly deletedPhysically: boolean } {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const tableMap = blocksMap?.get(tableBlockId);
  if (!(tableMap instanceof Y.Map) || tableMap.get("kind") !== "table") {
    throw new Error(`Table not found: ${storyId}/${tableBlockId}`);
  }
  const rowsMap = tableMap.get("rows");
  if (!(rowsMap instanceof Y.Map) || !rowsMap.has(rowId)) {
    return { deletedPhysically: false };
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let revId: string | undefined;
  let deletedPhysically = false;

  ydoc.transact(() => {
    if (!track) {
      deletedPhysically = physicallyRemoveTableRowInTx(ydoc, tableMap, rowId);
      return;
    }

    const rawRow = rowsMap.get(rowId) as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const current = toPlainObject(readMapField(rawRow, "props")) ?? {};
    const existingDel = asNonEmptyString(current.del);
    if (existingDel) {
      revId = existingDel;
      return;
    }
    revId = ensureRevisionInTx(ydoc, "delete", actor, options.revId);
    current.del = revId;
    setNestedEntryProps(rowsMap, rowId, current);
  }, origin);

  return {
    ...(revId ? { revId } : {}),
    deletedPhysically,
  };
}

export function trackedFormatCellProps(
  ydoc: Y.Doc,
  storyId: string,
  tableBlockId: string,
  cellKey: string,
  patch: Record<string, unknown>,
  actor: WordDocRevisionActor,
  options: WordDocTrackChangesOptions = {},
): { readonly revId?: string } {
  const blocksMap = getStoryBlocksMap(ydoc, storyId);
  const tableMap = blocksMap?.get(tableBlockId);
  const cellsMap =
    tableMap instanceof Y.Map ? tableMap.get("cells") : undefined;
  if (!(cellsMap instanceof Y.Map) || !cellsMap.has(cellKey)) {
    throw new Error(
      `Table cell not found: ${storyId}/${tableBlockId}/${cellKey}`,
    );
  }

  const origin = options.origin ?? WORD_DOC_LOCAL_ORIGIN;
  const track = shouldTrackChanges(ydoc, options);
  let revId: string | undefined;

  ydoc.transact(() => {
    const rawCell = cellsMap.get(cellKey) as
      Y.Map<unknown> | Record<string, unknown> | undefined;
    const current = toPlainObject(readMapField(rawCell, "props"));
    if (!track) {
      setNestedEntryProps(
        cellsMap,
        cellKey,
        applyUntrackedPatchToRecord(
          current,
          patch,
          GENERIC_NON_FORMATTING_KEYS,
        ),
      );
      return;
    }
    revId = ensureRevisionInTx(ydoc, "format", actor, options.revId);
    setNestedEntryProps(
      cellsMap,
      cellKey,
      applyTrackedFmtChangeToRecord(
        current,
        patch,
        GENERIC_NON_FORMATTING_KEYS,
        revId,
      ),
    );
  }, origin);

  return revId ? { revId } : {};
}

// ---------------------------------------------------------------------------
// Markup View Projection ("all" | "simple" | "none" | "original")
// ---------------------------------------------------------------------------

function makeRevisionEntry(
  ydoc: Y.Doc,
  revId: string,
  fallbackKind: WordDocRevisionKind,
): WordDocRevisionEntry {
  const meta = getRevisionMeta(ydoc, revId) ?? {
    kind: fallbackKind,
    author: "",
    date: "",
  };
  return { revId, meta };
}

function projectCharPropsForMode(
  attrs: WordDocCharProps | undefined,
  mode: WordDocMarkupViewMode,
): WordDocCharProps | undefined {
  if (!attrs) return undefined;
  if (mode === "all") {
    return structuredClone(attrs);
  }
  if (mode === "original") {
    const fmt = readPropChange(attrs.fmtChange);
    if (fmt) {
      const restored = restoreCharPropsFromOld(
        attrs as Record<string, unknown>,
        fmt.old,
      );
      return stripRevisionKeysFromCharProps(restored as WordDocCharProps);
    }
  }
  return stripRevisionKeysFromCharProps(attrs);
}

function projectGenericPropsForMode(
  props: Record<string, unknown> | undefined,
  mode: WordDocMarkupViewMode,
  stripKeys: readonly string[],
  preservedOriginalKeys: readonly string[],
): Record<string, unknown> | undefined {
  if (!props) return undefined;
  if (mode === "all") {
    return structuredClone(props);
  }
  if (mode === "original") {
    const fmt = readPropChange(props.fmtChange);
    if (fmt) {
      const restored = restoreGenericPropsFromOld(
        props,
        fmt.old,
        preservedOriginalKeys,
      );
      return stripRevisionKeysFromGenericProps(restored, stripKeys);
    }
  }
  return stripRevisionKeysFromGenericProps(props, stripKeys);
}

export function projectSectionProps(
  section: WordDocSectionProps | undefined,
  mode: WordDocMarkupViewMode,
): WordDocSectionProps | undefined {
  return projectGenericPropsForMode(
    section as Record<string, unknown> | undefined,
    mode,
    ["fmtChange"],
    [],
  ) as WordDocSectionProps | undefined;
}

export function projectLastSection(
  ydoc: Y.Doc,
  mode: WordDocMarkupViewMode,
): WordDocSectionProps | undefined {
  const meta = getWordDocMeta(ydoc);
  if (!meta) return undefined;
  const raw = toPlainObject(meta.get("lastSection")) as
    WordDocSectionProps | undefined;
  return projectSectionProps(raw, mode);
}

export function projectStyles(
  ydoc: Y.Doc,
  mode: WordDocMarkupViewMode,
): Record<string, unknown> | undefined {
  const meta = getWordDocMeta(ydoc);
  if (!meta) return undefined;
  const raw = toPlainObject(meta.get("styles"));
  if (!raw) return undefined;
  if (mode === "all" || !Array.isArray(raw.styles)) {
    return raw;
  }

  for (const entry of raw.styles) {
    if (!isRecord(entry)) continue;
    const pChg = readPropChange(entry.paraChange);
    const cChg = readPropChange(entry.chrChange);
    if (mode === "original") {
      if (pChg) {
        entry.para = structuredClone(pChg.old);
      }
      if (cChg) {
        entry.chr = structuredClone(cChg.old);
      }
    }
    delete entry.paraChange;
    delete entry.chrChange;
  }

  return raw;
}

function emptyRevisionSummary(): WordDocRevisionSummary {
  return {
    insertRevIds: [],
    deleteRevIds: [],
    formatRevIds: [],
  };
}

function addSummaryRev(
  set: { ins: Set<string>; del: Set<string>; fmt: Set<string> },
  kind: "ins" | "del" | "fmt",
  revId: string | undefined,
): void {
  if (!revId) return;
  set[kind].add(revId);
}

function collectParaSummary(para: WordDocParaBlock): {
  ins: Set<string>;
  del: Set<string>;
  fmt: Set<string>;
} {
  const acc = {
    ins: new Set<string>(),
    del: new Set<string>(),
    fmt: new Set<string>(),
  };

  for (const op of para.text.toDelta() as WordDocTextDeltaOp[]) {
    if (!op.attributes) continue;
    addSummaryRev(acc, "ins", asNonEmptyString(op.attributes.ins));
    addSummaryRev(acc, "del", asNonEmptyString(op.attributes.del));
    addSummaryRev(acc, "fmt", readPropChange(op.attributes.fmtChange)?.rev);
  }

  addSummaryRev(acc, "ins", asNonEmptyString(para.mark?.ins));
  addSummaryRev(acc, "del", asNonEmptyString(para.mark?.del));
  addSummaryRev(acc, "fmt", readPropChange(para.mark?.fmtChange)?.rev);

  addSummaryRev(acc, "ins", asNonEmptyString(para.props?.ins));
  addSummaryRev(acc, "del", asNonEmptyString(para.props?.del));
  addSummaryRev(acc, "fmt", readPropChange(para.props?.fmtChange)?.rev);
  addSummaryRev(acc, "fmt", readNumChange(para.props?.numChange)?.rev);

  addSummaryRev(acc, "fmt", readPropChange(para.section?.fmtChange)?.rev);

  return acc;
}

function projectedRunsToPlainText(
  ydoc: Y.Doc,
  runs: readonly WordDocProjectedRun[],
): string {
  const objects = getWordDocObjects(ydoc);
  let out = "";
  for (const run of runs) {
    if (typeof run.insert === "string") {
      out += run.insert;
    } else if (isRecord(run.insert)) {
      if (typeof run.insert.objId === "string") {
        out += getInlineObjPlainText(objects, run.insert.objId);
      } else if (run.insert.kind === "break") {
        out += "\n";
      }
    }
  }
  return out;
}

function isRunVisibleInMode(
  attrs: WordDocCharProps | undefined,
  mode: WordDocMarkupViewMode,
): boolean {
  const insRev = asNonEmptyString(attrs?.ins);
  const delRev = asNonEmptyString(attrs?.del);
  if (mode === "all") return true;
  if (mode === "simple" || mode === "none") {
    return delRev === undefined;
  }
  // "original": hide inserted content (including coexisting ins+del), show deleted-only content
  return insRev === undefined;
}

export function projectParagraphRuns(
  ydoc: Y.Doc,
  para: WordDocParaBlock,
  mode: WordDocMarkupViewMode,
): WordDocProjectedRun[] {
  const projected: WordDocProjectedRun[] = [];
  let cursor = 0;

  for (const op of para.text.toDelta() as WordDocTextDeltaOp[]) {
    const len = typeof op.insert === "string" ? op.insert.length : 1;
    if (isRunVisibleInMode(op.attributes, mode)) {
      const insId = asNonEmptyString(op.attributes?.ins);
      const delId = asNonEmptyString(op.attributes?.del);
      const fmt = readPropChange(op.attributes?.fmtChange);
      const props = projectCharPropsForMode(op.attributes, mode);

      projected.push({
        insert:
          typeof op.insert === "string"
            ? op.insert
            : (structuredClone(op.insert) as WordDocTextEmbed),
        utf16Offset: cursor,
        length: len,
        ...(props ? { props } : {}),
        ...(mode === "all" && insId
          ? { insRev: makeRevisionEntry(ydoc, insId, "insert") }
          : {}),
        ...(mode === "all" && delId
          ? { delRev: makeRevisionEntry(ydoc, delId, "delete") }
          : {}),
        ...(mode === "all" && fmt
          ? {
              fmtChange: {
                rev: fmt.rev,
                old: fmt.old as WordDocCharProps,
                ...(getRevisionMeta(ydoc, fmt.rev)
                  ? { meta: getRevisionMeta(ydoc, fmt.rev) }
                  : {}),
              },
            }
          : {}),
      });
    }
    cursor += len;
  }

  return projected;
}

function projectSingleParagraph(
  ydoc: Y.Doc,
  para: WordDocParaBlock,
  mode: WordDocMarkupViewMode,
): WordDocProjectedPara {
  const runs = projectParagraphRuns(ydoc, para, mode);
  const props = projectGenericPropsForMode(
    para.props as Record<string, unknown> | undefined,
    mode,
    ["ins", "del", "fmtChange", "numChange"],
    [],
  ) as WordDocParaProps | undefined;
  const mark = projectCharPropsForMode(para.mark, mode);
  const section = projectSectionProps(para.section, mode);
  const summary = collectParaSummary(para);
  const hasRevs =
    summary.ins.size > 0 || summary.del.size > 0 || summary.fmt.size > 0;

  return {
    kind: "para",
    blockId: para.blockId,
    mergedBlockIds: [para.blockId],
    order: para.order,
    ...(props ? { props } : {}),
    ...(mark ? { mark } : {}),
    ...(section ? { section } : {}),
    runs,
    text: projectedRunsToPlainText(ydoc, runs),
    hasRevisionBar: (mode === "all" || mode === "simple") && hasRevs,
    revisionSummary:
      mode === "all" || mode === "simple"
        ? {
            insertRevIds: [...summary.ins],
            deleteRevIds: [...summary.del],
            formatRevIds: [...summary.fmt],
          }
        : emptyRevisionSummary(),
  };
}

function shouldMergeWithNextInMode(
  para: WordDocParaBlock,
  mode: WordDocMarkupViewMode,
): boolean {
  if (mode === "none" || mode === "simple") {
    return asNonEmptyString(para.mark?.del) !== undefined;
  }
  if (mode === "original") {
    return asNonEmptyString(para.mark?.ins) !== undefined;
  }
  return false;
}

export function projectTableView(
  ydoc: Y.Doc,
  table: WordDocTableBlock,
  mode: WordDocMarkupViewMode,
  depth = 0,
): WordDocProjectedTable {
  const gridColsMap = table.map.get("gridCols");
  const rowsMap = table.map.get("rows");
  const cellsMap = table.map.get("cells");

  const gridCols: Array<{ colId: string; order: string; width: number }> = [];
  const colOrderMap = new Map<string, [string, string]>();

  if (gridColsMap instanceof Y.Map) {
    gridColsMap.forEach((rawCol, colId) => {
      const colObj = rawCol as
        Y.Map<unknown> | Record<string, unknown> | undefined;
      const orderVal = readMapField(colObj, "order");
      const order = typeof orderVal === "string" ? orderVal : "";
      const widthVal = readMapField(colObj, "width");
      const width = typeof widthVal === "number" ? widthVal : 72;
      gridCols.push({ colId, order, width });
      colOrderMap.set(colId, [order, colId]);
    });
    gridCols.sort((a, b) =>
      compareOrderAndId(a.order, a.colId, b.order, b.colId),
    );
  }

  const orderedRows: Array<{
    rowId: string;
    order: string;
    props?: Record<string, unknown>;
    controls?: Record<string, unknown>;
  }> = [];

  if (rowsMap instanceof Y.Map) {
    rowsMap.forEach((rawRow, rowId) => {
      const rowObj = rawRow as
        Y.Map<unknown> | Record<string, unknown> | undefined;
      const orderVal = readMapField(rowObj, "order");
      orderedRows.push({
        rowId,
        order: typeof orderVal === "string" ? orderVal : "",
        props: toPlainObject(readMapField(rowObj, "props")),
        controls: toPlainObject(readMapField(rowObj, "controls")),
      });
    });
    orderedRows.sort((a, b) =>
      compareOrderAndId(a.order, a.rowId, b.order, b.rowId),
    );
  }

  const cellsByRow = new Map<
    string,
    Array<{
      cellKey: string;
      rowId: string;
      startColId: string;
      endColId: string;
      vmerge: WordDocVMerge;
      props?: Record<string, unknown>;
      controls?: Record<string, unknown>;
      storyId: string;
      colOrder: [string, string];
    }>
  >();

  if (cellsMap instanceof Y.Map) {
    cellsMap.forEach((rawCell, cellKey) => {
      const cellObj = rawCell as
        Y.Map<unknown> | Record<string, unknown> | undefined;
      const rowId = asNonEmptyString(readMapField(cellObj, "rowId"));
      const startColId = asNonEmptyString(readMapField(cellObj, "startColId"));
      const endColId = asNonEmptyString(readMapField(cellObj, "endColId"));
      const storyId = asNonEmptyString(readMapField(cellObj, "storyId"));
      const rawVmerge = readMapField(cellObj, "vmerge");
      const vmerge: WordDocVMerge =
        rawVmerge === "restart" || rawVmerge === "continue"
          ? rawVmerge
          : "none";
      if (!rowId || !startColId || !endColId || !storyId) return;
      const list = cellsByRow.get(rowId) ?? [];
      list.push({
        cellKey,
        rowId,
        startColId,
        endColId,
        vmerge,
        props: toPlainObject(readMapField(cellObj, "props")),
        controls: toPlainObject(readMapField(cellObj, "controls")),
        storyId,
        colOrder: colOrderMap.get(startColId) ?? ["", startColId],
      });
      cellsByRow.set(rowId, list);
    });
  }

  const tableFmt = readPropChange(table.props?.fmtChange);
  const projectedTableProps = projectGenericPropsForMode(
    table.props,
    mode,
    ["fmtChange"],
    [],
  );

  let tableHasRevs = tableFmt !== undefined;
  const projectedRows: WordDocProjectedTableRow[] = [];
  const droppedRestartCols = new Set<string>();

  for (const row of orderedRows) {
    const rowDelRevId = asNonEmptyString(row.props?.del);
    const rowFmt = readPropChange(row.props?.fmtChange);
    const rawCells = cellsByRow.get(row.rowId) ?? [];
    rawCells.sort((a, b) =>
      compareOrderAndId(
        a.colOrder[0],
        a.colOrder[1],
        b.colOrder[0],
        b.colOrder[1],
      ),
    );

    if (rowDelRevId || rowFmt) {
      tableHasRevs = true;
    }

    if ((mode === "none" || mode === "simple") && rowDelRevId) {
      for (const c of rawCells) {
        if (c.vmerge === "restart") {
          droppedRestartCols.add(c.startColId);
        } else if (c.vmerge === "none") {
          droppedRestartCols.delete(c.startColId);
        }
      }
      continue;
    }

    let rowHasRevs = rowDelRevId !== undefined || rowFmt !== undefined;
    const projectedCells: WordDocProjectedTableCell[] = rawCells.map((cell) => {
      let vmerge = cell.vmerge;
      if (droppedRestartCols.has(cell.startColId)) {
        if (vmerge === "continue") {
          vmerge = "restart";
        }
        droppedRestartCols.delete(cell.startColId);
      }

      const cellFmt = readPropChange(cell.props?.fmtChange);
      if (cellFmt) {
        rowHasRevs = true;
        tableHasRevs = true;
      }

      const cellBlocks =
        depth < WORD_DOC_MAX_TABLE_DEPTH
          ? projectStoryView(ydoc, cell.storyId, mode, depth + 1)
          : [];
      if (cellBlocks.some((b) => b.hasRevisionBar)) {
        rowHasRevs = true;
        tableHasRevs = true;
      }

      const projectedCellProps = projectGenericPropsForMode(
        cell.props,
        mode,
        ["fmtChange"],
        [],
      );

      return {
        cellKey: cell.cellKey,
        rowId: cell.rowId,
        startColId: cell.startColId,
        endColId: cell.endColId,
        vmerge,
        ...(projectedCellProps ? { props: projectedCellProps } : {}),
        ...(cell.controls ? { controls: structuredClone(cell.controls) } : {}),
        storyId: cell.storyId,
        ...(mode === "all" && cellFmt
          ? {
              fmtChange: {
                rev: cellFmt.rev,
                old: cellFmt.old,
                ...(getRevisionMeta(ydoc, cellFmt.rev)
                  ? { meta: getRevisionMeta(ydoc, cellFmt.rev) }
                  : {}),
              },
            }
          : {}),
        blocks: cellBlocks,
      };
    });

    const projectedRowProps = projectGenericPropsForMode(
      row.props,
      mode,
      ["ins", "del", "fmtChange"],
      [],
    );

    projectedRows.push({
      rowId: row.rowId,
      order: row.order,
      ...(projectedRowProps ? { props: projectedRowProps } : {}),
      ...(row.controls ? { controls: structuredClone(row.controls) } : {}),
      ...(mode === "all" && rowDelRevId
        ? { deletedRev: makeRevisionEntry(ydoc, rowDelRevId, "delete") }
        : {}),
      ...(mode === "all" && rowFmt
        ? {
            fmtChange: {
              rev: rowFmt.rev,
              old: rowFmt.old,
              ...(getRevisionMeta(ydoc, rowFmt.rev)
                ? { meta: getRevisionMeta(ydoc, rowFmt.rev) }
                : {}),
            },
          }
        : {}),
      cells: projectedCells,
      hasRevisionBar: (mode === "all" || mode === "simple") && rowHasRevs,
    });
  }

  return {
    kind: "table",
    blockId: table.blockId,
    order: table.order,
    ...(projectedTableProps ? { props: projectedTableProps } : {}),
    ...(table.controls ? { controls: structuredClone(table.controls) } : {}),
    ...(mode === "all" && tableFmt
      ? {
          fmtChange: {
            rev: tableFmt.rev,
            old: tableFmt.old,
            ...(getRevisionMeta(ydoc, tableFmt.rev)
              ? { meta: getRevisionMeta(ydoc, tableFmt.rev) }
              : {}),
          },
        }
      : {}),
    gridCols,
    rows: projectedRows,
    hasRevisionBar: (mode === "all" || mode === "simple") && tableHasRevs,
  };
}

export function projectStoryView(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
  mode: WordDocMarkupViewMode = "all",
  depth = 0,
): WordDocProjectedBlock[] {
  const blocks = listOrderedStoryBlocks(ydoc, storyId);
  const out: WordDocProjectedBlock[] = [];

  let i = 0;
  while (i < blocks.length) {
    const block = blocks[i];
    if (block.kind === "table") {
      out.push(projectTableView(ydoc, block, mode, depth));
      i += 1;
      continue;
    }

    let current = projectSingleParagraph(ydoc, block, mode);
    let tailRawPara = block;

    while (
      shouldMergeWithNextInMode(tailRawPara, mode) &&
      i + 1 < blocks.length &&
      blocks[i + 1].kind === "para"
    ) {
      i += 1;
      const nextRawPara = blocks[i] as WordDocParaBlock;
      const nextProjected = projectSingleParagraph(ydoc, nextRawPara, mode);

      const mergedRuns = [...current.runs, ...nextProjected.runs];
      const insSet = new Set([
        ...current.revisionSummary.insertRevIds,
        ...nextProjected.revisionSummary.insertRevIds,
      ]);
      const delSet = new Set([
        ...current.revisionSummary.deleteRevIds,
        ...nextProjected.revisionSummary.deleteRevIds,
      ]);
      const fmtSet = new Set([
        ...current.revisionSummary.formatRevIds,
        ...nextProjected.revisionSummary.formatRevIds,
      ]);

      current = {
        kind: "para",
        blockId: current.blockId,
        mergedBlockIds: [
          ...current.mergedBlockIds,
          ...nextProjected.mergedBlockIds,
        ],
        order: current.order,
        ...(current.props
          ? { props: current.props }
          : nextProjected.props
            ? { props: nextProjected.props }
            : {}),
        ...(nextProjected.mark ? { mark: nextProjected.mark } : {}),
        ...(nextProjected.section ? { section: nextProjected.section } : {}),
        runs: mergedRuns,
        text: current.text + nextProjected.text,
        hasRevisionBar:
          (mode === "all" || mode === "simple") &&
          (current.hasRevisionBar || nextProjected.hasRevisionBar),
        revisionSummary:
          mode === "all" || mode === "simple"
            ? {
                insertRevIds: [...insSet],
                deleteRevIds: [...delSet],
                formatRevIds: [...fmtSet],
              }
            : emptyRevisionSummary(),
      };

      tailRawPara = nextRawPara;
    }

    out.push(current);
    i += 1;
  }

  return out;
}

export function projectStoryText(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
  mode: WordDocMarkupViewMode = "all",
  depth = 0,
): string {
  const projected = projectStoryView(ydoc, storyId, mode, depth);
  const lines: string[] = [];
  for (const block of projected) {
    if (block.kind === "para") {
      if (block.text.length > 0) {
        lines.push(block.text);
      }
      continue;
    }
    const rowLines: string[] = [];
    for (const row of block.rows) {
      const cellTexts = row.cells.map((cell) =>
        projectStoryText(ydoc, cell.storyId, mode, depth + 1),
      );
      rowLines.push(cellTexts.join("\t"));
    }
    const tblText = rowLines.join("\n");
    if (tblText.length > 0) {
      lines.push(tblText);
    }
  }
  return lines.join("\n");
}

// ---------------------------------------------------------------------------
// Revision Inspection & Accept / Reject
// ---------------------------------------------------------------------------

export function listRevisionOccurrences(
  ydoc: Y.Doc,
  filterRevId?: string,
): WordDocRevisionOccurrence[] {
  const out: WordDocRevisionOccurrence[] = [];
  const stories = getWordDocStories(ydoc);

  if (stories) {
    stories.forEach((_rawStory, storyId) => {
      const blocks = listOrderedStoryBlocks(ydoc, storyId);
      for (const block of blocks) {
        if (block.kind === "para") {
          let cursor = 0;
          for (const op of block.text.toDelta() as WordDocTextDeltaOp[]) {
            const len = typeof op.insert === "string" ? op.insert.length : 1;
            const insId = asNonEmptyString(op.attributes?.ins);
            const delId = asNonEmptyString(op.attributes?.del);
            const fmt = readPropChange(op.attributes?.fmtChange);
            if (insId && (!filterRevId || insId === filterRevId)) {
              out.push({
                revId: insId,
                kind: "insert",
                targetKind: "run",
                storyId,
                blockId: block.blockId,
                utf16Offset: cursor,
                length: len,
                ...(delId ? { coexistingDelRevId: delId } : {}),
              });
            }
            if (delId && (!filterRevId || delId === filterRevId)) {
              out.push({
                revId: delId,
                kind: "delete",
                targetKind: "run",
                storyId,
                blockId: block.blockId,
                utf16Offset: cursor,
                length: len,
                ...(insId ? { coexistingInsRevId: insId } : {}),
              });
            }
            if (fmt && (!filterRevId || fmt.rev === filterRevId)) {
              out.push({
                revId: fmt.rev,
                kind: "format",
                targetKind: "run",
                storyId,
                blockId: block.blockId,
                utf16Offset: cursor,
                length: len,
              });
            }
            cursor += len;
          }

          const markIns = asNonEmptyString(block.mark?.ins);
          const markDel = asNonEmptyString(block.mark?.del);
          const markFmt = readPropChange(block.mark?.fmtChange);
          if (markIns && (!filterRevId || markIns === filterRevId)) {
            out.push({
              revId: markIns,
              kind: "insert",
              targetKind: "paraMark",
              storyId,
              blockId: block.blockId,
              ...(markDel ? { coexistingDelRevId: markDel } : {}),
            });
          }
          if (markDel && (!filterRevId || markDel === filterRevId)) {
            out.push({
              revId: markDel,
              kind: "delete",
              targetKind: "paraMark",
              storyId,
              blockId: block.blockId,
              ...(markIns ? { coexistingInsRevId: markIns } : {}),
            });
          }
          if (markFmt && (!filterRevId || markFmt.rev === filterRevId)) {
            out.push({
              revId: markFmt.rev,
              kind: "format",
              targetKind: "paraMark",
              storyId,
              blockId: block.blockId,
            });
          }

          const pIns = asNonEmptyString(block.props?.ins);
          const pDel = asNonEmptyString(block.props?.del);
          const pFmt = readPropChange(block.props?.fmtChange);
          const pNum = readNumChange(block.props?.numChange);
          if (pIns && (!filterRevId || pIns === filterRevId)) {
            out.push({
              revId: pIns,
              kind: "insert",
              targetKind: "paraProps",
              storyId,
              blockId: block.blockId,
            });
          }
          if (pDel && (!filterRevId || pDel === filterRevId)) {
            out.push({
              revId: pDel,
              kind: "delete",
              targetKind: "paraProps",
              storyId,
              blockId: block.blockId,
            });
          }
          if (pFmt && (!filterRevId || pFmt.rev === filterRevId)) {
            out.push({
              revId: pFmt.rev,
              kind: "format",
              targetKind: "paraProps",
              storyId,
              blockId: block.blockId,
            });
          }
          if (pNum && (!filterRevId || pNum.rev === filterRevId)) {
            out.push({
              revId: pNum.rev,
              kind: "format",
              targetKind: "paraProps",
              storyId,
              blockId: block.blockId,
            });
          }

          const sFmt = readPropChange(block.section?.fmtChange);
          if (sFmt && (!filterRevId || sFmt.rev === filterRevId)) {
            out.push({
              revId: sFmt.rev,
              kind: "format",
              targetKind: "sectionProps",
              storyId,
              blockId: block.blockId,
            });
          }
          continue;
        }

        const tFmt = readPropChange(block.props?.fmtChange);
        if (tFmt && (!filterRevId || tFmt.rev === filterRevId)) {
          out.push({
            revId: tFmt.rev,
            kind: "format",
            targetKind: "tableProps",
            storyId,
            blockId: block.blockId,
          });
        }

        const rowsMap = block.map.get("rows");
        if (rowsMap instanceof Y.Map) {
          rowsMap.forEach((rawRow, rowId) => {
            const rProps = toPlainObject(
              readMapField(
                rawRow as Y.Map<unknown> | Record<string, unknown>,
                "props",
              ),
            );
            const rDel = asNonEmptyString(rProps?.del);
            const rFmt = readPropChange(rProps?.fmtChange);
            if (rDel && (!filterRevId || rDel === filterRevId)) {
              out.push({
                revId: rDel,
                kind: "delete",
                targetKind: "row",
                storyId,
                blockId: block.blockId,
                rowId,
              });
            }
            if (rFmt && (!filterRevId || rFmt.rev === filterRevId)) {
              out.push({
                revId: rFmt.rev,
                kind: "format",
                targetKind: "row",
                storyId,
                blockId: block.blockId,
                rowId,
              });
            }
          });
        }

        const cellsMap = block.map.get("cells");
        if (cellsMap instanceof Y.Map) {
          cellsMap.forEach((rawCell, cellKey) => {
            const cProps = toPlainObject(
              readMapField(
                rawCell as Y.Map<unknown> | Record<string, unknown>,
                "props",
              ),
            );
            const cFmt = readPropChange(cProps?.fmtChange);
            if (cFmt && (!filterRevId || cFmt.rev === filterRevId)) {
              out.push({
                revId: cFmt.rev,
                kind: "format",
                targetKind: "cellProps",
                storyId,
                blockId: block.blockId,
                cellKey,
              });
            }
          });
        }
      }
    });
  }

  const meta = getWordDocMeta(ydoc);
  if (meta) {
    const lastSec = toPlainObject(meta.get("lastSection"));
    const lastSecFmt = readPropChange(lastSec?.fmtChange);
    if (lastSecFmt && (!filterRevId || lastSecFmt.rev === filterRevId)) {
      out.push({
        revId: lastSecFmt.rev,
        kind: "format",
        targetKind: "sectionProps",
      });
    }

    const styles = toPlainObject(meta.get("styles"));
    if (Array.isArray(styles?.styles)) {
      for (const rawStyle of styles.styles) {
        if (!isRecord(rawStyle)) continue;
        const styleId =
          typeof rawStyle.id === "string" ? rawStyle.id : undefined;
        const pChg = readPropChange(rawStyle.paraChange);
        if (pChg && (!filterRevId || pChg.rev === filterRevId)) {
          out.push({
            revId: pChg.rev,
            kind: "format",
            targetKind: "style",
            styleId,
            styleSlot: "paraChange",
          });
        }
        const cChg = readPropChange(rawStyle.chrChange);
        if (cChg && (!filterRevId || cChg.rev === filterRevId)) {
          out.push({
            revId: cChg.rev,
            kind: "format",
            targetKind: "style",
            styleId,
            styleSlot: "chrChange",
          });
        }
      }
    }
  }

  return out;
}

function collectReferencedRevisionIds(ydoc: Y.Doc): Set<string> {
  const used = new Set<string>();
  for (const occ of listRevisionOccurrences(ydoc)) {
    used.add(occ.revId);
  }
  return used;
}

function pruneOrphanRevisionsInTx(ydoc: Y.Doc): string[] {
  const revisions = getWordDocRevisions(ydoc);
  if (!revisions || revisions.size === 0) return [];
  const used = collectReferencedRevisionIds(ydoc);
  const removed: string[] = [];
  for (const revId of Array.from(revisions.keys())) {
    if (!used.has(revId)) {
      revisions.delete(revId);
      removed.push(revId);
    }
  }
  return removed;
}

function pruneObjectsIfUnreferenced(
  ydoc: Y.Doc,
  candidateIds: readonly string[],
): void {
  if (candidateIds.length === 0) return;
  const objects = getWordDocObjects(ydoc);
  if (!objects) return;
  const stillReferenced = collectReferencedObjectIds(ydoc);
  for (const objId of candidateIds) {
    if (!stillReferenced.has(objId)) {
      objects.delete(objId);
    }
  }
}

function collectStorySubtreeIds(
  ydoc: Y.Doc,
  rootStoryId: string,
  outStories: Set<string>,
  outObjIds: string[],
  depth = 0,
): void {
  if (outStories.has(rootStoryId) || depth > WORD_DOC_MAX_TABLE_DEPTH + 1) {
    return;
  }
  outStories.add(rootStoryId);
  const blocks = listOrderedStoryBlocks(ydoc, rootStoryId);
  for (const block of blocks) {
    if (block.kind === "para") {
      for (const op of block.text.toDelta() as WordDocTextDeltaOp[]) {
        if (isRecord(op.insert) && typeof op.insert.objId === "string") {
          outObjIds.push(op.insert.objId);
        }
      }
      continue;
    }
    const cellsMap = block.map.get("cells");
    if (cellsMap instanceof Y.Map) {
      cellsMap.forEach((rawCell) => {
        const cellStoryId = asNonEmptyString(
          readMapField(
            rawCell as Y.Map<unknown> | Record<string, unknown>,
            "storyId",
          ),
        );
        if (cellStoryId) {
          collectStorySubtreeIds(
            ydoc,
            cellStoryId,
            outStories,
            outObjIds,
            depth + 1,
          );
        }
      });
    }
  }
}

function physicallyRemoveTableRowInTx(
  ydoc: Y.Doc,
  tableMap: Y.Map<unknown>,
  rowId: string,
): boolean {
  const rowsMap = tableMap.get("rows");
  const cellsMap = tableMap.get("cells");
  const storiesMap = getWordDocStories(ydoc);
  if (!(rowsMap instanceof Y.Map) || !rowsMap.has(rowId)) {
    return false;
  }

  const orderedRowIds: Array<{ rowId: string; order: string }> = [];
  rowsMap.forEach((rawRow, id) => {
    const ord = readMapField(
      rawRow as Y.Map<unknown> | Record<string, unknown>,
      "order",
    );
    orderedRowIds.push({
      rowId: id,
      order: typeof ord === "string" ? ord : "",
    });
  });
  orderedRowIds.sort((a, b) =>
    compareOrderAndId(a.order, a.rowId, b.order, b.rowId),
  );
  const deletedRowIdx = orderedRowIds.findIndex((r) => r.rowId === rowId);
  const nextRowId =
    deletedRowIdx >= 0 && deletedRowIdx + 1 < orderedRowIds.length
      ? orderedRowIds[deletedRowIdx + 1].rowId
      : undefined;

  const deletedCellKeys: string[] = [];
  const deletedStoryIds = new Set<string>();
  const candidateObjIds: string[] = [];
  const restartColsToPromote = new Set<string>();

  if (cellsMap instanceof Y.Map) {
    cellsMap.forEach((rawCell, cellKey) => {
      const cObj = rawCell as Y.Map<unknown> | Record<string, unknown>;
      if (readMapField(cObj, "rowId") !== rowId) return;
      deletedCellKeys.push(cellKey);
      if (readMapField(cObj, "vmerge") === "restart") {
        const startColId = asNonEmptyString(readMapField(cObj, "startColId"));
        if (startColId) restartColsToPromote.add(startColId);
      }
      const cellStoryId = asNonEmptyString(readMapField(cObj, "storyId"));
      if (cellStoryId) {
        collectStorySubtreeIds(
          ydoc,
          cellStoryId,
          deletedStoryIds,
          candidateObjIds,
        );
      }
    });

    if (nextRowId && restartColsToPromote.size > 0) {
      cellsMap.forEach((rawCell, cellKey) => {
        const cObj = rawCell as Y.Map<unknown> | Record<string, unknown>;
        if (readMapField(cObj, "rowId") !== nextRowId) return;
        const startColId = asNonEmptyString(readMapField(cObj, "startColId"));
        if (
          startColId &&
          restartColsToPromote.has(startColId) &&
          readMapField(cObj, "vmerge") === "continue"
        ) {
          if (rawCell instanceof Y.Map) {
            rawCell.set("vmerge", "restart");
          } else {
            const plain = toPlainObject(rawCell);
            if (plain) {
              plain.vmerge = "restart";
              cellsMap.set(cellKey, plain);
            }
          }
        }
      });
    }

    for (const key of deletedCellKeys) {
      cellsMap.delete(key);
    }
  }

  rowsMap.delete(rowId);

  if (storiesMap) {
    for (const sId of deletedStoryIds) {
      storiesMap.delete(sId);
    }
  }
  if (candidateObjIds.length > 0) {
    pruneObjectsIfUnreferenced(ydoc, candidateObjIds);
  }
  return true;
}

function applyAcceptOrRejectForSetInTx(
  ydoc: Y.Doc,
  targetRevIds: ReadonlySet<string>,
  mode: "accept" | "reject",
  origin: unknown,
): boolean {
  if (targetRevIds.size === 0) return false;
  let anyChanged = false;
  const candidateRemovedObjIds: string[] = [];
  const stories = getWordDocStories(ydoc);

  if (stories) {
    for (const storyId of Array.from(stories.keys())) {
      const blocksMap = getStoryBlocksMap(ydoc, storyId);
      if (!blocksMap) continue;
      const ordered = listOrderedStoryBlocks(ydoc, storyId);
      const mergeBlockIds: string[] = [];

      for (const block of ordered) {
        if (block.kind === "para") {
          const rawBlock = blocksMap.get(block.blockId);
          if (!(rawBlock instanceof Y.Map)) continue;
          const ytext = block.text;
          const deltas = ytext.toDelta() as WordDocTextDeltaOp[];

          const ops: Array<{
            cursor: number;
            len: number;
            op: WordDocTextDeltaOp;
          }> = [];
          let cursor = 0;
          for (const op of deltas) {
            const len = typeof op.insert === "string" ? op.insert.length : 1;
            ops.push({ cursor, len, op });
            cursor += len;
          }

          for (let i = ops.length - 1; i >= 0; i--) {
            const { cursor: start, len, op } = ops[i];
            const attrs = op.attributes;
            if (!attrs) continue;
            const insId = asNonEmptyString(attrs.ins);
            const delId = asNonEmptyString(attrs.del);
            const fmt = readPropChange(attrs.fmtChange);

            const shouldDeleteRun =
              (mode === "accept" &&
                delId !== undefined &&
                targetRevIds.has(delId)) ||
              (mode === "reject" &&
                insId !== undefined &&
                targetRevIds.has(insId));

            if (shouldDeleteRun) {
              if (isRecord(op.insert) && typeof op.insert.objId === "string") {
                candidateRemovedObjIds.push(op.insert.objId);
              }
              ytext.delete(start, len);
              anyChanged = true;
              continue;
            }

            const patch: Record<string, unknown> = {};
            let hasPatch = false;

            if (mode === "accept") {
              if (insId !== undefined && targetRevIds.has(insId)) {
                patch.ins = null;
                hasPatch = true;
              }
              if (fmt && targetRevIds.has(fmt.rev)) {
                patch.fmtChange = null;
                hasPatch = true;
              }
            } else {
              if (delId !== undefined && targetRevIds.has(delId)) {
                patch.del = null;
                hasPatch = true;
              }
              if (fmt && targetRevIds.has(fmt.rev)) {
                for (const key of Object.keys(attrs)) {
                  if (!CHAR_NON_FORMATTING_KEYS.has(key)) {
                    patch[key] = null;
                  }
                }
                for (const [key, val] of Object.entries(fmt.old)) {
                  if (
                    !CHAR_NON_FORMATTING_KEYS.has(key) &&
                    val !== undefined &&
                    val !== null
                  ) {
                    patch[key] = structuredClone(val);
                  }
                }
                patch.fmtChange = null;
                hasPatch = true;
              }
            }

            if (hasPatch) {
              ytext.format(start, len, patch);
              anyChanged = true;
            }
          }

          const pProps = readBlockPlainMap(rawBlock, "props");
          if (pProps) {
            const pIns = asNonEmptyString(pProps.ins);
            const pDel = asNonEmptyString(pProps.del);
            const pFmt = readPropChange(pProps.fmtChange);
            const pNum = readNumChange(pProps.numChange);
            let nextProps: Record<string, unknown> | undefined = pProps;
            let propsDirty = false;

            if (mode === "accept") {
              const updated = structuredClone(pProps);
              if (pIns && targetRevIds.has(pIns)) {
                delete updated.ins;
                propsDirty = true;
              }
              if (pDel && targetRevIds.has(pDel)) {
                delete updated.del;
                propsDirty = true;
              }
              if (pFmt && targetRevIds.has(pFmt.rev)) {
                delete updated.fmtChange;
                propsDirty = true;
              }
              if (pNum && targetRevIds.has(pNum.rev)) {
                delete updated.numChange;
                propsDirty = true;
              }
              nextProps = updated;
            } else {
              const updated = structuredClone(pProps);
              if (pIns && targetRevIds.has(pIns)) {
                delete updated.ins;
                propsDirty = true;
              }
              if (pDel && targetRevIds.has(pDel)) {
                delete updated.del;
                propsDirty = true;
              }
              if (pNum && targetRevIds.has(pNum.rev)) {
                delete updated.numChange;
                propsDirty = true;
              }
              nextProps = updated;
              if (pFmt && targetRevIds.has(pFmt.rev)) {
                const preserved: string[] = [];
                if (pIns && !targetRevIds.has(pIns)) preserved.push("ins");
                if (pDel && !targetRevIds.has(pDel)) preserved.push("del");
                if (pNum && !targetRevIds.has(pNum.rev)) {
                  preserved.push("numChange");
                }
                nextProps = restoreGenericPropsFromOld(
                  nextProps,
                  pFmt.old,
                  preserved,
                );
                propsDirty = true;
              }
            }

            if (propsDirty) {
              writeBlockPlainMap(rawBlock, "props", nextProps);
              anyChanged = true;
            }
          }

          const pSection = readBlockPlainMap(rawBlock, "section");
          if (pSection) {
            const sFmt = readPropChange(pSection.fmtChange);
            if (sFmt && targetRevIds.has(sFmt.rev)) {
              if (mode === "accept") {
                const updated = structuredClone(pSection);
                delete updated.fmtChange;
                writeBlockPlainMap(rawBlock, "section", updated);
              } else {
                writeBlockPlainMap(
                  rawBlock,
                  "section",
                  restoreGenericPropsFromOld(pSection, sFmt.old, []),
                );
              }
              anyChanged = true;
            }
          }

          const pMark = readBlockPlainMap(rawBlock, "mark");
          if (pMark) {
            const mIns = asNonEmptyString(pMark.ins);
            const mDel = asNonEmptyString(pMark.del);
            const mFmt = readPropChange(pMark.fmtChange);
            let nextMark: Record<string, unknown> | undefined = pMark;
            let markDirty = false;
            let triggerMerge = false;

            if (mode === "accept") {
              const updated = structuredClone(pMark);
              if (mIns && targetRevIds.has(mIns)) {
                delete updated.ins;
                markDirty = true;
              }
              if (mFmt && targetRevIds.has(mFmt.rev)) {
                delete updated.fmtChange;
                markDirty = true;
              }
              if (mDel && targetRevIds.has(mDel)) {
                delete updated.del;
                markDirty = true;
                triggerMerge = true;
              }
              nextMark = updated;
            } else {
              if (mDel && targetRevIds.has(mDel)) {
                const updated = structuredClone(pMark);
                delete updated.del;
                nextMark = updated;
                markDirty = true;
              }
              if (mFmt && targetRevIds.has(mFmt.rev)) {
                const preserved: string[] = [];
                if (mIns && !targetRevIds.has(mIns)) preserved.push("ins");
                if (mDel && !targetRevIds.has(mDel)) preserved.push("del");
                nextMark = restoreGenericPropsFromOld(
                  nextMark,
                  mFmt.old,
                  preserved,
                );
                markDirty = true;
              }
              if (mIns && targetRevIds.has(mIns)) {
                const updated = structuredClone(nextMark ?? {});
                delete updated.ins;
                nextMark = updated;
                markDirty = true;
                triggerMerge = true;
              }
            }

            if (markDirty) {
              writeBlockPlainMap(rawBlock, "mark", nextMark);
              anyChanged = true;
            }
            if (triggerMerge) {
              mergeBlockIds.push(block.blockId);
            }
          }

          continue;
        }

        const tProps = readBlockPlainMap(block.map, "props");
        if (tProps) {
          const tFmt = readPropChange(tProps.fmtChange);
          if (tFmt && targetRevIds.has(tFmt.rev)) {
            if (mode === "accept") {
              const updated = structuredClone(tProps);
              delete updated.fmtChange;
              writeBlockPlainMap(block.map, "props", updated);
            } else {
              writeBlockPlainMap(
                block.map,
                "props",
                restoreGenericPropsFromOld(tProps, tFmt.old, []),
              );
            }
            anyChanged = true;
          }
        }

        const rowsMap = block.map.get("rows");
        if (rowsMap instanceof Y.Map) {
          for (const rowId of Array.from(rowsMap.keys())) {
            const rawRow = rowsMap.get(rowId) as
              Y.Map<unknown> | Record<string, unknown> | undefined;
            const rProps = toPlainObject(readMapField(rawRow, "props"));
            if (!rProps) continue;

            const rDel = asNonEmptyString(rProps.del);
            const rFmt = readPropChange(rProps.fmtChange);

            if (mode === "accept" && rDel && targetRevIds.has(rDel)) {
              if (physicallyRemoveTableRowInTx(ydoc, block.map, rowId)) {
                anyChanged = true;
              }
              continue;
            }

            if (mode === "accept") {
              if (rFmt && targetRevIds.has(rFmt.rev)) {
                const updated = structuredClone(rProps);
                delete updated.fmtChange;
                setNestedEntryProps(rowsMap, rowId, updated);
                anyChanged = true;
              }
            } else {
              let nextRowProps: Record<string, unknown> | undefined = rProps;
              let rowDirty = false;
              if (rDel && targetRevIds.has(rDel)) {
                const updated = structuredClone(rProps);
                delete updated.del;
                nextRowProps = updated;
                rowDirty = true;
              }
              if (rFmt && targetRevIds.has(rFmt.rev)) {
                const preserved =
                  rDel && !targetRevIds.has(rDel) ? ["del"] : [];
                nextRowProps = restoreGenericPropsFromOld(
                  nextRowProps,
                  rFmt.old,
                  preserved,
                );
                rowDirty = true;
              }
              if (rowDirty) {
                setNestedEntryProps(rowsMap, rowId, nextRowProps);
                anyChanged = true;
              }
            }
          }
        }

        const cellsMap = block.map.get("cells");
        if (cellsMap instanceof Y.Map) {
          for (const cellKey of Array.from(cellsMap.keys())) {
            const rawCell = cellsMap.get(cellKey) as
              Y.Map<unknown> | Record<string, unknown> | undefined;
            const cProps = toPlainObject(readMapField(rawCell, "props"));
            if (!cProps) continue;
            const cFmt = readPropChange(cProps.fmtChange);
            if (cFmt && targetRevIds.has(cFmt.rev)) {
              if (mode === "accept") {
                const updated = structuredClone(cProps);
                delete updated.fmtChange;
                setNestedEntryProps(cellsMap, cellKey, updated);
              } else {
                setNestedEntryProps(
                  cellsMap,
                  cellKey,
                  restoreGenericPropsFromOld(cProps, cFmt.old, []),
                );
              }
              anyChanged = true;
            }
          }
        }
      }

      for (let i = mergeBlockIds.length - 1; i >= 0; i--) {
        const blockId = mergeBlockIds[i];
        const currentOrdered = listOrderedStoryBlocks(ydoc, storyId);
        const idx = currentOrdered.findIndex((b) => b.blockId === blockId);
        const nextBlock =
          idx >= 0 && idx + 1 < currentOrdered.length
            ? currentOrdered[idx + 1]
            : undefined;
        const nextRaw =
          nextBlock?.kind === "para"
            ? blocksMap.get(nextBlock.blockId)
            : undefined;
        const nextMark =
          nextRaw instanceof Y.Map
            ? readBlockPlainMap(nextRaw, "mark")
            : undefined;
        const nextSection =
          nextRaw instanceof Y.Map
            ? readBlockPlainMap(nextRaw, "section")
            : undefined;

        const merged = mergeParagraphWithNext(ydoc, storyId, blockId, origin);
        if (merged) {
          const targetRaw = blocksMap.get(merged.mergedBlockId);
          if (targetRaw instanceof Y.Map) {
            writeBlockPlainMap(targetRaw, "mark", nextMark);
            writeBlockPlainMap(targetRaw, "section", nextSection);
          }
          anyChanged = true;
        }
      }
    }
  }

  const meta = getWordDocMeta(ydoc);
  if (meta) {
    const lastSection = toPlainObject(meta.get("lastSection"));
    if (lastSection) {
      const sFmt = readPropChange(lastSection.fmtChange);
      if (sFmt && targetRevIds.has(sFmt.rev)) {
        if (mode === "accept") {
          const updated = structuredClone(lastSection);
          delete updated.fmtChange;
          meta.set("lastSection", updated);
        } else {
          meta.set(
            "lastSection",
            restoreGenericPropsFromOld(lastSection, sFmt.old, []),
          );
        }
        anyChanged = true;
      }
    }

    const styles = toPlainObject(meta.get("styles"));
    if (styles && Array.isArray(styles.styles)) {
      let stylesDirty = false;
      for (const rawStyle of styles.styles) {
        if (!isRecord(rawStyle)) continue;
        const pChg = readPropChange(rawStyle.paraChange);
        if (pChg && targetRevIds.has(pChg.rev)) {
          if (mode === "accept") {
            delete rawStyle.paraChange;
          } else {
            rawStyle.para = structuredClone(pChg.old);
            delete rawStyle.paraChange;
          }
          stylesDirty = true;
        }
        const cChg = readPropChange(rawStyle.chrChange);
        if (cChg && targetRevIds.has(cChg.rev)) {
          if (mode === "accept") {
            delete rawStyle.chrChange;
          } else {
            rawStyle.chr = structuredClone(cChg.old);
            delete rawStyle.chrChange;
          }
          stylesDirty = true;
        }
      }
      if (stylesDirty) {
        meta.set("styles", styles);
        anyChanged = true;
      }
    }
  }

  if (candidateRemovedObjIds.length > 0) {
    pruneObjectsIfUnreferenced(ydoc, candidateRemovedObjIds);
  }

  return anyChanged;
}

function acceptOrReject(
  ydoc: Y.Doc,
  targetRevIds: ReadonlySet<string>,
  mode: "accept" | "reject",
  options: WordDocAcceptRejectOptions = {},
): WordDocRevisionMutationResult {
  assertTrackChangesUnlocked(ydoc, options.respectProtection !== false);
  const origin = options.origin ?? WORD_DOC_REVISION_RECONCILE_ORIGIN;

  let changed = false;
  let removedRevIds: string[] = [];

  ydoc.transact(() => {
    changed = applyAcceptOrRejectForSetInTx(ydoc, targetRevIds, mode, origin);

    const revisions = getWordDocRevisions(ydoc);
    const pruned = pruneOrphanRevisionsInTx(ydoc);
    const removedSet = new Set(pruned);
    if (revisions) {
      for (const revId of targetRevIds) {
        if (
          revisions.has(revId) &&
          listRevisionOccurrences(ydoc, revId).length === 0
        ) {
          revisions.delete(revId);
          removedSet.add(revId);
          changed = true;
        }
      }
    }
    removedRevIds = [...removedSet];
  }, origin);

  let prunedUndoItems = 0;
  if (options.undo) {
    prunedUndoItems = reconcileUndoStackAfterRevisionChange(
      ydoc,
      options.undo,
      {
        removedRevIds,
        isRevisionReconcile: true,
      },
    );
  }

  return {
    changed,
    removedRevIds,
    prunedUndoItems,
  };
}

export function acceptRevision(
  ydoc: Y.Doc,
  revId: string,
  options: WordDocAcceptRejectOptions = {},
): WordDocRevisionMutationResult {
  return acceptOrReject(ydoc, new Set([revId]), "accept", options);
}

export function rejectRevision(
  ydoc: Y.Doc,
  revId: string,
  options: WordDocAcceptRejectOptions = {},
): WordDocRevisionMutationResult {
  return acceptOrReject(ydoc, new Set([revId]), "reject", options);
}

function collectAllRevisionIds(ydoc: Y.Doc): Set<string> {
  const all = new Set<string>();
  const revisions = getWordDocRevisions(ydoc);
  if (revisions) {
    for (const revId of revisions.keys()) {
      all.add(revId);
    }
  }
  for (const occ of listRevisionOccurrences(ydoc)) {
    all.add(occ.revId);
  }
  return all;
}

export function acceptAllRevisions(
  ydoc: Y.Doc,
  options: WordDocAcceptRejectOptions = {},
): WordDocRevisionMutationResult {
  return acceptOrReject(ydoc, collectAllRevisionIds(ydoc), "accept", options);
}

export function rejectAllRevisions(
  ydoc: Y.Doc,
  options: WordDocAcceptRejectOptions = {},
): WordDocRevisionMutationResult {
  return acceptOrReject(ydoc, collectAllRevisionIds(ydoc), "reject", options);
}

// ---------------------------------------------------------------------------
// Local Y.UndoManager Stack Reconciliation on Remote / Reconcile Changes
// ---------------------------------------------------------------------------

interface YDeleteItemLike {
  readonly clock: number;
  readonly len: number;
}

interface YDeleteSetLike {
  readonly clients: Map<number, readonly YDeleteItemLike[]>;
}

interface YItemLike {
  readonly id: { readonly client: number; readonly clock: number };
  readonly length: number;
  readonly deleted: boolean;
  readonly parent: unknown;
  readonly content?: {
    readonly key?: string;
    readonly value?: unknown;
    readonly arr?: readonly unknown[];
  };
}

interface YStackItemLike {
  readonly insertions: YDeleteSetLike;
  readonly deletions: YDeleteSetLike;
  readonly meta: Map<unknown, unknown>;
}

interface YUndoManagerInternals {
  readonly undoStack: YStackItemLike[];
  readonly redoStack: YStackItemLike[];
  readonly trackedOrigins: Set<unknown>;
  emit?: (name: string, args: unknown[]) => void;
}

export interface WordDocRevisionReconcileContext {
  readonly deleteSet?: YDeleteSetLike;
  readonly removedRevIds?: readonly string[];
  readonly touchedParents?: ReadonlySet<unknown>;
  readonly isRevisionReconcile?: boolean;
}

function resolveUndoManager(
  target: WordDocUndoTarget | null | undefined,
): YUndoManagerInternals | null {
  if (!target) return null;
  if ("undoManager" in target) {
    return (target.undoManager as YUndoManagerInternals | null) ?? null;
  }
  return target as unknown as YUndoManagerInternals;
}

function deleteSetsOverlap(a: YDeleteSetLike, b: YDeleteSetLike): boolean {
  if (a.clients.size === 0 || b.clients.size === 0) return false;
  for (const [client, itemsA] of a.clients.entries()) {
    const itemsB = b.clients.get(client);
    if (!itemsB || itemsB.length === 0 || itemsA.length === 0) continue;
    let ia = 0;
    let ib = 0;
    while (ia < itemsA.length && ib < itemsB.length) {
      const da = itemsA[ia];
      const db = itemsB[ib];
      const aEnd = da.clock + da.len;
      const bEnd = db.clock + db.len;
      if (da.clock < bEnd && db.clock < aEnd) {
        return true;
      }
      if (aEnd <= db.clock) {
        ia += 1;
      } else {
        ib += 1;
      }
    }
  }
  return false;
}

function findOverlappingStructs(
  structs: readonly YItemLike[],
  clock: number,
  len: number,
): YItemLike[] {
  const end = clock + len;
  let lo = 0;
  let hi = structs.length - 1;
  let startIdx = structs.length;

  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const item = structs[mid];
    const itemEnd = item.id.clock + item.length;
    if (itemEnd > clock) {
      startIdx = mid;
      hi = mid - 1;
    } else {
      lo = mid + 1;
    }
  }

  const matches: YItemLike[] = [];
  for (let i = startIdx; i < structs.length; i++) {
    const item = structs[i];
    if (item.id.clock >= end) break;
    matches.push(item);
  }
  return matches;
}

function extractRevisionIdsFromUnknown(value: unknown, out: Set<string>): void {
  if (!isRecord(value)) return;
  const ins = asNonEmptyString(value.ins);
  if (ins) out.add(ins);
  const del = asNonEmptyString(value.del);
  if (del) out.add(del);

  const fmt = readPropChange(value.fmtChange);
  if (fmt) out.add(fmt.rev);

  const num = readNumChange(value.numChange);
  if (num) out.add(num.rev);

  const pChg = readPropChange(value.paraChange);
  if (pChg) out.add(pChg.rev);

  const cChg = readPropChange(value.chrChange);
  if (cChg) out.add(cChg.rev);

  if (value.props !== undefined) {
    extractRevisionIdsFromUnknown(value.props, out);
  }
  if (value.controls !== undefined) {
    extractRevisionIdsFromUnknown(value.controls, out);
  }

  if (Array.isArray(value.styles)) {
    for (const st of value.styles) {
      extractRevisionIdsFromUnknown(st, out);
    }
  }
}

function extractRevisionIdsFromItem(item: YItemLike, out: Set<string>): void {
  const content = item.content;
  if (!content) return;

  if (typeof content.key === "string") {
    if (content.key === "ins" || content.key === "del") {
      const revId = asNonEmptyString(content.value);
      if (revId) out.add(revId);
    } else if (
      content.key === "fmtChange" ||
      content.key === "numChange" ||
      content.key === "paraChange" ||
      content.key === "chrChange"
    ) {
      const fmt = readPropChange(content.value);
      if (fmt) out.add(fmt.rev);
      const num = readNumChange(content.value);
      if (num) out.add(num.rev);
    }
  }

  if (Array.isArray(content.arr)) {
    for (const val of content.arr) {
      extractRevisionIdsFromUnknown(val, out);
    }
  }
}

function isTypeAttachedToWordDocRoot(
  ydoc: Y.Doc,
  abstractType: unknown,
): boolean {
  const root = getWordDocRoot(ydoc);
  if (!root || !abstractType || typeof abstractType !== "object") {
    return false;
  }
  let curr: unknown = abstractType;
  let hops = 0;
  while (curr && typeof curr === "object" && hops < 64) {
    if (curr === root) return true;
    const item = (curr as { _item?: { parent?: unknown; deleted?: boolean } })
      ._item;
    if (!item || item.deleted) return false;
    curr = item.parent;
    hops += 1;
  }
  return false;
}

function shouldPruneStackItem(
  ydoc: Y.Doc,
  stackItem: YStackItemLike,
  context: WordDocRevisionReconcileContext,
): boolean {
  if (context.deleteSet) {
    if (
      deleteSetsOverlap(stackItem.insertions, context.deleteSet) ||
      deleteSetsOverlap(stackItem.deletions, context.deleteSet)
    ) {
      return true;
    }
  }

  const removedRevSet = new Set(context.removedRevIds ?? []);
  const activeRevisions = getWordDocRevisions(ydoc);
  const storeClients = (
    ydoc.store as unknown as {
      readonly clients: Map<number, readonly YItemLike[]>;
    }
  ).clients;

  const inspectDeleteSet = (
    ds: YDeleteSetLike,
    isInsertions: boolean,
  ): boolean => {
    for (const [client, entries] of ds.clients.entries()) {
      const structs = storeClients.get(client);
      if (!structs || structs.length === 0) continue;
      for (const entry of entries) {
        const items = findOverlappingStructs(structs, entry.clock, entry.len);
        for (const item of items) {
          if (isInsertions && item.deleted) {
            return true;
          }

          if (item.parent && !isTypeAttachedToWordDocRoot(ydoc, item.parent)) {
            return true;
          }

          if (
            item.parent !== activeRevisions &&
            context.touchedParents &&
            context.touchedParents.has(item.parent) &&
            (context.isRevisionReconcile || removedRevSet.size > 0)
          ) {
            return true;
          }

          const itemRevIds = new Set<string>();
          if (
            item.parent === activeRevisions &&
            typeof item.content?.key === "string"
          ) {
            itemRevIds.add(item.content.key);
          }
          extractRevisionIdsFromItem(item, itemRevIds);
          for (const revId of itemRevIds) {
            if (
              removedRevSet.has(revId) ||
              (activeRevisions && !activeRevisions.has(revId))
            ) {
              return true;
            }
          }
        }
      }
    }
    return false;
  };

  if (inspectDeleteSet(stackItem.insertions, true)) return true;
  if (inspectDeleteSet(stackItem.deletions, false)) return true;

  return false;
}

/**
 * Reconcile local `undoStack` and `redoStack` after a local or remote revision
 * acceptance/rejection so Undo/Redo never resurrects accepted deletions or
 * restores dangling revision references.
 */
export function reconcileUndoStackAfterRevisionChange(
  ydoc: Y.Doc,
  undoTarget: WordDocUndoTarget | null | undefined,
  context: WordDocRevisionReconcileContext = {},
): number {
  const manager = resolveUndoManager(undoTarget);
  if (!manager) return 0;

  let prunedUndoCount = 0;
  let prunedRedoCount = 0;

  const keptUndo = manager.undoStack.filter((item) => {
    if (shouldPruneStackItem(ydoc, item, context)) {
      prunedUndoCount += 1;
      return false;
    }
    return true;
  });

  const keptRedo = manager.redoStack.filter((item) => {
    if (shouldPruneStackItem(ydoc, item, context)) {
      prunedRedoCount += 1;
      return false;
    }
    return true;
  });

  const prunedCount = prunedUndoCount + prunedRedoCount;
  if (prunedCount > 0) {
    manager.undoStack.splice(0, manager.undoStack.length, ...keptUndo);
    manager.redoStack.splice(0, manager.redoStack.length, ...keptRedo);
    manager.emit?.("stack-cleared", [
      {
        undoStackCleared: prunedUndoCount > 0,
        redoStackCleared: prunedRedoCount > 0,
      },
    ]);
  }

  return prunedCount;
}

const REVISION_TEXT_ATTR_KEYS = new Set(["ins", "del", "fmtChange"]);

function hasRevisionTextAttr(
  attrs: Record<string, unknown> | undefined,
): boolean {
  if (!attrs) return false;
  for (const key of Object.keys(attrs)) {
    if (REVISION_TEXT_ATTR_KEYS.has(key) && attrs[key] === null) {
      return true;
    }
  }
  return false;
}

function transactionTouchedRevisionAttrs(txn: Y.Transaction): boolean {
  let touched = false;
  txn.changed.forEach((keys, type) => {
    if (touched) return;
    if (type instanceof Y.Text) {
      const item = (type as { _item?: { readonly deleted?: boolean } })._item;
      if (item?.deleted) return;
      const event = new Y.YTextEvent(type, txn, keys);
      for (const op of event.delta as Array<{
        readonly attributes?: Record<string, unknown>;
      }>) {
        if (hasRevisionTextAttr(op.attributes)) {
          touched = true;
          return;
        }
      }
      return;
    }
    if (type instanceof Y.Map) {
      if (
        keys.has("mark") ||
        keys.has("props") ||
        keys.has("section") ||
        keys.has("lastSection") ||
        keys.has("styles")
      ) {
        touched = true;
        return;
      }
      if (
        (keys.has("rows") || keys.has("cells")) &&
        type.get("kind") === "table"
      ) {
        touched = true;
        return;
      }
      const item = (
        type as {
          _item?: { readonly parent?: unknown; readonly parentSub?: unknown };
        }
      )._item;
      if (
        (item?.parentSub === "rows" || item?.parentSub === "cells") &&
        item.parent instanceof Y.Map &&
        item.parent.get("kind") === "table" &&
        keys.size > 0
      ) {
        touched = true;
      }
    }
  });
  return touched;
}

/**
 * Subscribe to `ydoc` transactions and automatically reconcile local
 * `Y.UndoManager` stacks whenever a remote update or
 * `WORD_DOC_REVISION_RECONCILE_ORIGIN` transaction accepts/rejects revisions
 * or deletes locally-tracked items.
 */
export function attachRevisionUndoReconciler(
  ydoc: Y.Doc,
  undoTarget: WordDocUndoTarget,
): () => void {
  const handleAfterTransaction = (txn: Y.Transaction) => {
    const manager = resolveUndoManager(undoTarget);
    if (!manager) return;

    const isTrackedOrigin = manager.trackedOrigins.has(txn.origin);
    if (isTrackedOrigin) return;

    const revisions = getWordDocRevisions(ydoc);
    let revChanges: Set<string | null> | undefined;
    if (revisions) {
      txn.changed.forEach((keys, target) => {
        if ((target as unknown) === revisions) {
          revChanges = keys;
        }
      });
    }
    const removedRevIds: string[] = [];
    if (revisions && revChanges) {
      revChanges.forEach((key) => {
        if (typeof key === "string" && !revisions.has(key)) {
          removedRevIds.push(key);
        }
      });
    }

    const isRevisionReconcile =
      txn.origin === WORD_DOC_REVISION_RECONCILE_ORIGIN ||
      removedRevIds.length > 0 ||
      transactionTouchedRevisionAttrs(txn);

    const hasDeletions = txn.deleteSet.clients.size > 0;
    if (!isRevisionReconcile && !hasDeletions) {
      return;
    }

    const touchedParents = new Set<unknown>();
    txn.changed.forEach((_keys, target) => {
      touchedParents.add(target);
    });

    reconcileUndoStackAfterRevisionChange(ydoc, undoTarget, {
      deleteSet: txn.deleteSet,
      removedRevIds,
      touchedParents,
      isRevisionReconcile,
    });
  };

  ydoc.on("afterTransaction", handleAfterTransaction);
  return () => {
    ydoc.off("afterTransaction", handleAfterTransaction);
  };
}
