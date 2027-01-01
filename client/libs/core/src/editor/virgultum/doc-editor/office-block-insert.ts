// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Boxed, type Store, Text } from "@virgultum/core/store";
import { nanoid } from "nanoid";

import type { ConversionWarning } from "../../../modules/doc/services/docs";
import { isWorkbookFile } from "../../../modules/workbook/preview";

const TEXT_MARKER = "$virgultum:internal:text$";
const NATIVE_MARKER = "$virgultum:internal:native$";

export type PortableSnapshotBlock = {
  id: string;
  flavour: string;
  version?: number;
  props: Record<string, unknown>;
  children: string[];
};

export type OfficeBlocksPayload = {
  title: string;
  contentRootIds: string[];
  footnoteDefinitionIds: string[];
  blocks: PortableSnapshotBlock[];
  warnings: ConversionWarning[];
  bestEffort: boolean;
};

const SUPPORTED_PAGE_OFFICE_EXTENSIONS = [
  ".docx",
  ".doc",
  ".odt",
  ".fodt",
  ".rtf",
] as const;
const SUPPORTED_WORD_ONLY_EXTENSIONS = [".docm", ".dotx", ".dotm"] as const;
const SUPPORTED_OFFICE_EXTENSIONS = [
  ...SUPPORTED_PAGE_OFFICE_EXTENSIONS,
  ...SUPPORTED_WORD_ONLY_EXTENSIONS,
] as const;
const SUPPORTED_PAGE_OFFICE_MIMES = new Set([
  "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  "application/msword",
  "application/vnd.oasis.opendocument.text",
  "application/vnd.oasis.opendocument.text-flat-xml",
  "application/rtf",
  "text/rtf",
]);
const SUPPORTED_WORD_ONLY_MIMES = new Set([
  "application/vnd.ms-word.document.macroenabled.12",
  "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
  "application/vnd.ms-word.template.macroenabled.12",
]);
const SUPPORTED_OFFICE_MIMES = new Set([
  ...SUPPORTED_PAGE_OFFICE_MIMES,
  ...SUPPORTED_WORD_ONLY_MIMES,
]);

/** Returns true when a dropped/pasted/attached file is a supported Office document. */
export function isSupportedOfficeFile(file: {
  name?: string | null;
  type?: string | null;
}): boolean {
  const name = (file.name ?? "").trim().toLowerCase();
  if (SUPPORTED_OFFICE_EXTENSIONS.some((ext) => name.endsWith(ext))) {
    return true;
  }
  const mime = (file.type ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  return SUPPORTED_OFFICE_MIMES.has(mime);
}

/**
 * Returns true when an Office text file is supported by the Myoxus Page
 * conversion/preview routes (`.docx`, `.doc`, `.odt`, `.fodt`, `.rtf`).
 * Macro-enabled and template formats (`.docm`, `.dotx`, `.dotm`) are handled
 * exclusively by the native Text document import routes.
 */
export function isPageConvertibleOfficeFile(file: {
  name?: string | null;
  type?: string | null;
}): boolean {
  const name = (file.name ?? "").trim().toLowerCase();
  if (SUPPORTED_WORD_ONLY_EXTENSIONS.some((ext) => name.endsWith(ext))) {
    return false;
  }
  if (SUPPORTED_PAGE_OFFICE_EXTENSIONS.some((ext) => name.endsWith(ext))) {
    return true;
  }
  const mime = (file.type ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  return SUPPORTED_PAGE_OFFICE_MIMES.has(mime);
}

/**
 * Ensures an Office filename always carries a matching supported extension for
 * server routes that validate filenames, inferring from MIME when missing.
 */
export function normalizeOfficeFilename(
  name?: string | null,
  mime?: string | null,
): string {
  const trimmed = (name ?? "").trim();
  const lower = trimmed.toLowerCase();
  if (SUPPORTED_OFFICE_EXTENSIONS.some((ext) => lower.endsWith(ext))) {
    return trimmed;
  }
  const normalizedMime = (mime ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  const inferredExt =
    normalizedMime === "application/vnd.ms-word.document.macroenabled.12"
      ? ".docm"
      : normalizedMime ===
          "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
        ? ".dotx"
        : normalizedMime === "application/vnd.ms-word.template.macroenabled.12"
          ? ".dotm"
          : normalizedMime === "application/msword"
            ? ".doc"
            : normalizedMime === "application/vnd.oasis.opendocument.text"
              ? ".odt"
              : normalizedMime ===
                  "application/vnd.oasis.opendocument.text-flat-xml"
                ? ".fodt"
                : normalizedMime === "application/rtf" ||
                    normalizedMime === "text/rtf"
                  ? ".rtf"
                  : ".docx";
  const base = trimmed.replace(/\.+$/, "") || "document";
  return `${base}${inferredExt}`;
}

const SUPPORTED_PRESENTATION_EXTENSIONS = [
  ".pptx",
  ".potx",
  ".ppsx",
  ".ppt",
  ".pot",
  ".pps",
] as const;
const SUPPORTED_PRESENTATION_MIMES = new Set([
  "application/vnd.openxmlformats-officedocument.presentationml.presentation",
  "application/vnd.openxmlformats-officedocument.presentationml.template",
  "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
  "application/vnd.ms-powerpoint",
  "application/mspowerpoint",
  "application/powerpoint",
  "application/x-mspowerpoint",
]);

/** Returns true when a dropped/pasted/attached file is a supported PowerPoint presentation. */
export function isSupportedPresentationFile(file: {
  name?: string | null;
  type?: string | null;
}): boolean {
  const name = (file.name ?? "").trim().toLowerCase();
  if (SUPPORTED_PRESENTATION_EXTENSIONS.some((ext) => name.endsWith(ext))) {
    return true;
  }
  const mime = (file.type ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  return SUPPORTED_PRESENTATION_MIMES.has(mime);
}

/** Returns true when a dropped/pasted file should open the Office Smart-Drop modal. */
export function isSupportedSmartDropOfficeFile(file: {
  name?: string | null;
  type?: string | null;
}): boolean {
  // An XLSX remains an attachment, even with a conflicting clipboard MIME.
  return (
    !isWorkbookFile(file) &&
    (isSupportedOfficeFile(file) || isSupportedPresentationFile(file))
  );
}

/**
 * Ensures a PowerPoint filename always carries a supported presentation
 * extension for server routes, inferring from MIME when omitted.
 */
export function normalizePresentationFilename(
  name?: string | null,
  mime?: string | null,
): string {
  const trimmed = (name ?? "").trim();
  const lower = trimmed.toLowerCase();
  if (SUPPORTED_PRESENTATION_EXTENSIONS.some((ext) => lower.endsWith(ext))) {
    return trimmed;
  }
  const normalizedMime = (mime ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  const inferredExt =
    normalizedMime ===
    "application/vnd.openxmlformats-officedocument.presentationml.template"
      ? ".potx"
      : normalizedMime ===
          "application/vnd.openxmlformats-officedocument.presentationml.slideshow"
        ? ".ppsx"
        : normalizedMime === "application/vnd.ms-powerpoint" ||
            normalizedMime === "application/mspowerpoint" ||
            normalizedMime === "application/powerpoint" ||
            normalizedMime === "application/x-mspowerpoint"
          ? ".ppt"
          : ".pptx";
  const base = trimmed.replace(/\.+$/, "") || "presentation";
  return `${base}${inferredExt}`;
}

/** Short uppercase format badge (`PPTX`, `POTX`, `PPSX`, `PPT`, `POT`, `PPS`). */
export function presentationFileFormatBadge(
  filename?: string | null,
  mime?: string | null,
): "PPTX" | "POTX" | "PPSX" | "PPT" | "POT" | "PPS" | null {
  const lower = (filename ?? "").trim().toLowerCase();
  if (lower.endsWith(".pptx")) return "PPTX";
  if (lower.endsWith(".potx")) return "POTX";
  if (lower.endsWith(".ppsx")) return "PPSX";
  if (lower.endsWith(".ppt")) return "PPT";
  if (lower.endsWith(".pot")) return "POT";
  if (lower.endsWith(".pps")) return "PPS";
  const normalizedMime = (mime ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  if (
    normalizedMime ===
    "application/vnd.openxmlformats-officedocument.presentationml.presentation"
  ) {
    return "PPTX";
  }
  if (
    normalizedMime ===
    "application/vnd.openxmlformats-officedocument.presentationml.template"
  ) {
    return "POTX";
  }
  if (
    normalizedMime ===
    "application/vnd.openxmlformats-officedocument.presentationml.slideshow"
  ) {
    return "PPSX";
  }
  if (
    normalizedMime === "application/vnd.ms-powerpoint" ||
    normalizedMime === "application/mspowerpoint" ||
    normalizedMime === "application/powerpoint" ||
    normalizedMime === "application/x-mspowerpoint"
  ) {
    return "PPT";
  }
  return null;
}

/** Short uppercase format badge label derived from filename or MIME. */
export function officeFileFormatBadge(
  filename?: string | null,
  mime?: string | null,
): "DOCX" | "DOCM" | "DOTX" | "DOTM" | "DOC" | "ODT" | "RTF" | null {
  const lower = (filename ?? "").trim().toLowerCase();
  if (lower.endsWith(".docx")) return "DOCX";
  if (lower.endsWith(".docm")) return "DOCM";
  if (lower.endsWith(".dotx")) return "DOTX";
  if (lower.endsWith(".dotm")) return "DOTM";
  if (lower.endsWith(".doc")) return "DOC";
  if (lower.endsWith(".odt") || lower.endsWith(".fodt")) return "ODT";
  if (lower.endsWith(".rtf")) return "RTF";
  const normalizedMime = (mime ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  if (
    normalizedMime ===
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
  ) {
    return "DOCX";
  }
  if (normalizedMime === "application/vnd.ms-word.document.macroenabled.12") {
    return "DOCM";
  }
  if (
    normalizedMime ===
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template"
  ) {
    return "DOTX";
  }
  if (normalizedMime === "application/vnd.ms-word.template.macroenabled.12") {
    return "DOTM";
  }
  if (normalizedMime === "application/msword") return "DOC";
  if (
    normalizedMime === "application/vnd.oasis.opendocument.text" ||
    normalizedMime === "application/vnd.oasis.opendocument.text-flat-xml"
  ) {
    return "ODT";
  }
  if (normalizedMime === "application/rtf" || normalizedMime === "text/rtf") {
    return "RTF";
  }
  return null;
}

function rewriteLinkTarget(
  link: string,
  idMap: ReadonlyMap<string, string>,
): string {
  if (link.startsWith("#")) {
    const raw = link.slice(1);
    const mapped = idMap.get(raw);
    return mapped ? `#${mapped}` : link;
  }
  if (link.startsWith("?blockIds=")) {
    const raw = link.slice("?blockIds=".length);
    const decoded = (() => {
      try {
        return decodeURIComponent(raw);
      } catch {
        return raw;
      }
    })();
    const mapped = idMap.get(decoded);
    return mapped ? `?blockIds=${encodeURIComponent(mapped)}` : link;
  }
  return link;
}

function rewriteDelta(
  delta: unknown,
  idMap: ReadonlyMap<string, string>,
  footnoteLabelByOldDefId: ReadonlyMap<string, string>,
): Array<Record<string, unknown>> {
  if (!Array.isArray(delta)) return [];
  return delta.map((op) => {
    if (!op || typeof op !== "object") return op as Record<string, unknown>;
    const record = op as Record<string, unknown>;
    const attrs = record.attributes;
    if (!attrs || typeof attrs !== "object" || Array.isArray(attrs)) {
      return { ...record };
    }
    const nextAttrs: Record<string, unknown> = {
      ...(attrs as Record<string, unknown>),
    };
    const footnote = nextAttrs.footnote;
    if (footnote && typeof footnote === "object" && !Array.isArray(footnote)) {
      const fn = footnote as Record<string, unknown>;
      if (typeof fn.definitionId === "string") {
        const mappedId = idMap.get(fn.definitionId);
        const mappedLabel = footnoteLabelByOldDefId.get(fn.definitionId);
        if (mappedId || mappedLabel) {
          nextAttrs.footnote = {
            ...fn,
            ...(mappedId ? { definitionId: mappedId } : {}),
            ...(mappedLabel ? { label: mappedLabel } : {}),
          };
        }
      }
    }
    if (typeof nextAttrs.link === "string") {
      nextAttrs.link = rewriteLinkTarget(nextAttrs.link, idMap);
    }
    return { ...record, attributes: nextAttrs };
  });
}

function hydrateSnapshotValue(
  value: unknown,
  idMap: ReadonlyMap<string, string>,
  footnoteLabelByOldDefId: ReadonlyMap<string, string>,
): unknown {
  if (Array.isArray(value)) {
    return value.map((item) =>
      hydrateSnapshotValue(item, idMap, footnoteLabelByOldDefId),
    );
  }
  if (value && typeof value === "object") {
    const record = value as Record<string, unknown>;
    if (NATIVE_MARKER in record) {
      return new Boxed(record.value);
    }
    if (TEXT_MARKER in record) {
      const rewritten = rewriteDelta(
        record.delta,
        idMap,
        footnoteLabelByOldDefId,
      );
      return new Text(rewritten as never);
    }
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(record)) {
      out[k] = hydrateSnapshotValue(v, idMap, footnoteLabelByOldDefId);
    }
    return out;
  }
  return value;
}

function normalizeFootnoteLabel(label: string): string {
  return label
    .trim()
    .replace(/\s+/g, " ")
    .toLowerCase()
    .toUpperCase()
    .toLowerCase();
}

function collectOccupiedFootnoteLabels(store: Store): Set<string> {
  const occupied = new Set<string>();
  const addLabel = (raw: unknown) => {
    if (typeof raw !== "string") return;
    const normalized = normalizeFootnoteLabel(raw);
    if (normalized.length > 0) {
      occupied.add(normalized);
    }
  };
  const collectFromText = (text: unknown) => {
    const delta = (
      text as { toDelta?: () => unknown } | undefined
    )?.toDelta?.();
    if (!Array.isArray(delta)) return;
    for (const op of delta) {
      addLabel(
        (op as { attributes?: { footnote?: { label?: unknown } } } | null)
          ?.attributes?.footnote?.label,
      );
    }
  };

  const definitions =
    typeof store.getBlocksByFlavour === "function"
      ? store.getBlocksByFlavour("myoxus:footnote-definition")
      : [];
  for (const entry of definitions) {
    const model =
      (entry as { model?: { props?: { label?: unknown } } } | undefined)
        ?.model ?? (entry as { props?: { label?: unknown } } | undefined);
    addLabel(model?.props?.label);
  }
  const allBlocks =
    typeof store.getAllModels === "function" ? store.getAllModels() : [];
  for (const model of allBlocks) {
    const record = model as
      | {
          text?: unknown;
          props?: {
            text?: unknown;
            title?: unknown;
            footnoteIdentifier?: unknown;
            cells?: Record<string, { text?: unknown } | undefined>;
          };
        }
      | undefined;
    collectFromText(record?.props?.text ?? record?.text);
    collectFromText(record?.props?.title);
    addLabel(record?.props?.footnoteIdentifier);
    if (record?.props?.cells && typeof record.props.cells === "object") {
      for (const cell of Object.values(record.props.cells)) {
        collectFromText(cell?.text);
      }
    }
  }
  return occupied;
}

function allocateUniqueFootnoteLabel(
  requested: string,
  occupied: Set<string>,
): string {
  const trimmed = requested.trim() || "1";
  const normalized = normalizeFootnoteLabel(trimmed);
  if (!occupied.has(normalized)) {
    occupied.add(normalized);
    return trimmed;
  }
  if (/^\d+$/.test(trimmed)) {
    let n = Math.max(1, Number.parseInt(trimmed, 10));
    while (occupied.has(String(n))) {
      n += 1;
    }
    const next = String(n);
    occupied.add(next);
    return next;
  }
  let suffix = 2;
  while (occupied.has(normalizeFootnoteLabel(`${trimmed}-${suffix}`))) {
    suffix += 1;
  }
  const next = `${trimmed}-${suffix}`;
  occupied.add(normalizeFootnoteLabel(next));
  return next;
}

function valueHasInlineFootnote(value: unknown): boolean {
  if (Array.isArray(value)) {
    return value.some(valueHasInlineFootnote);
  }
  if (!value || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  if (TEXT_MARKER in record && Array.isArray(record.delta)) {
    return record.delta.some((op) => {
      const fn = (op as { attributes?: { footnote?: unknown } } | null)
        ?.attributes?.footnote;
      return Boolean(fn && typeof fn === "object" && !Array.isArray(fn));
    });
  }
  return Object.values(record).some(valueHasInlineFootnote);
}

function isInsideFootnoteDefinition(
  store: Store,
  targetParentId: string,
): boolean {
  let cursor = store.getModelById(targetParentId);
  while (cursor) {
    if (cursor.flavour === "myoxus:footnote-definition") return true;
    cursor = store.getParent(cursor);
  }
  return false;
}

function resolveBodyInsertIndexBeforeFootnotes(
  store: Store,
  owningNoteId: string,
): number {
  const owningNote = store.getModelById(owningNoteId);
  if (!owningNote) return 0;
  const firstFootnote = owningNote.children.findIndex(
    (child) => child.flavour === "myoxus:footnote-definition",
  );
  return firstFootnote >= 0 ? firstFootnote : owningNote.children.length;
}

function resolveOwningNoteId(store: Store, targetParentId: string): string {
  let cursor = store.getModelById(targetParentId);
  while (cursor) {
    if (cursor.flavour === "myoxus:note") return cursor.id;
    cursor = store.getParent(cursor);
  }
  const fallbackNote = store.getBlocksByFlavour("myoxus:note")[0];
  return fallbackNote?.id ?? targetParentId;
}

function resolveHoistIndexInNote(
  store: Store,
  targetParentId: string,
  owningNoteId: string,
): number {
  const owningNote = store.getModelById(owningNoteId);
  if (!owningNote) return 0;
  let cursor = store.getModelById(targetParentId);
  while (cursor) {
    const parent = store.getParent(cursor);
    if (parent?.id === owningNoteId) {
      const pos = owningNote.children.findIndex(
        (child) => child.id === cursor?.id,
      );
      return pos >= 0 ? pos + 1 : owningNote.children.length;
    }
    cursor = parent;
  }
  return owningNote.children.length;
}

function canAcceptChildFlavour(
  store: Store,
  childFlavour: string,
  parentFlavour: string | undefined,
): boolean {
  if (!parentFlavour) return false;
  if (!store.schema.flavourSchemaMap.has(childFlavour)) return false;
  if (typeof store.schema.safeValidate !== "function") return true;
  return store.schema.safeValidate(childFlavour, parentFlavour, []);
}

/**
 * Materialize server-extracted Office blocks directly into an open Page in a
 * single Undo transaction.
 *
 * Every incoming block ID is remapped through `store.workspace.idGenerator()`
 * (rewriting child trees, inline `footnote.definitionId` deltas, and local
 * `#bookmark` / `?blockIds=` links) so repeated insertions never collide.
 * Root blocks that are disallowed under a nested target container (such as a
 * table or image inside a callout or list item) are hoisted cleanly to the
 * owning `myoxus:note` right after the containing top-level block so the
 * transaction never throws mid-flight.
 * Footnote definitions are always appended to the target Page's owning
 * `myoxus:note` root rather than nested inside lists or callouts.
 */
export function insertOfficeBlocksIntoPage(
  store: Store,
  targetParentId: string,
  insertIndex: number,
  payload: OfficeBlocksPayload,
): { insertedContentIds: string[]; insertedFootnoteIds: string[] } {
  if (store.readonly) {
    throw new Error("Cannot insert Office blocks into a read-only document");
  }
  const byId = new Map<string, PortableSnapshotBlock>();
  const idMap = new Map<string, string>();
  const generateId =
    typeof store.workspace?.idGenerator === "function"
      ? () => store.workspace.idGenerator()
      : () => nanoid();

  for (const block of payload.blocks) {
    if (
      block.flavour === "myoxus:page" ||
      block.flavour === "myoxus:surface" ||
      block.flavour === "myoxus:note"
    ) {
      continue;
    }
    byId.set(block.id, block);
    idMap.set(block.id, generateId());
  }

  const owningNoteId = resolveOwningNoteId(store, targetParentId);
  const occupiedLabels = collectOccupiedFootnoteLabels(store);
  const footnoteLabelByOldDefId = new Map<string, string>();
  for (const footnoteId of payload.footnoteDefinitionIds) {
    const defBlock = byId.get(footnoteId);
    if (!defBlock || defBlock.flavour !== "myoxus:footnote-definition") {
      continue;
    }
    const rawLabel =
      typeof defBlock.props?.label === "string" ? defBlock.props.label : "1";
    const uniqueLabel = allocateUniqueFootnoteLabel(rawLabel, occupiedLabels);
    footnoteLabelByOldDefId.set(footnoteId, uniqueLabel);
  }
  const payloadHasFootnotes =
    payload.footnoteDefinitionIds.length > 0 ||
    payload.blocks.some((b) => valueHasInlineFootnote(b.props));
  const hoistOutOfFootnote =
    payloadHasFootnotes && isInsideFootnoteDefinition(store, targetParentId);
  const effectiveTargetParentId = hoistOutOfFootnote
    ? owningNoteId
    : targetParentId;
  const effectiveInsertIndex = hoistOutOfFootnote
    ? resolveBodyInsertIndexBeforeFootnotes(store, owningNoteId)
    : insertIndex;
  // Resolve existing parent flavours up front: inside `store.transact(...)`,
  // Yjs defers `_yBlocks.observeDeep`, so `store.getModelById(newId)` is null
  // for newly created parents until the transaction finishes, whereas
  // `store.addBlock` validates directly against `_yBlocks`.
  const targetParentFlavour = store.getModelById(
    effectiveTargetParentId,
  )?.flavour;
  const targetInsideFootnote = isInsideFootnoteDefinition(
    store,
    effectiveTargetParentId,
  );
  const owningNoteFlavour = store.getModelById(owningNoteId)?.flavour;
  const insertedContentIds: string[] = [];
  const insertedFootnoteIds: string[] = [];
  const visited = new Set<string>();

  store.captureSync();
  store.transact(() => {
    let targetOffset = 0;
    const noteHoistBase = resolveHoistIndexInNote(
      store,
      effectiveTargetParentId,
      owningNoteId,
    );
    let noteHoistOffset = 0;

    const allocateTargetIndex = () => {
      const idx = effectiveInsertIndex + targetOffset;
      targetOffset += 1;
      return idx;
    };

    const allocateNoteIndex = () => {
      if (effectiveTargetParentId === owningNoteId) {
        return allocateTargetIndex();
      }
      const idx = noteHoistBase + noteHoistOffset;
      noteHoistOffset += 1;
      return idx;
    };

    const insertSubtree = (
      oldId: string,
      parentId: string,
      parentFlavour: string | undefined,
      parentInFootnote: boolean,
      ancestors: ReadonlyArray<{
        readonly id: string;
        readonly flavour: string;
        readonly inFootnote: boolean;
      }>,
      options: {
        readonly isRootContent?: boolean;
        readonly allowNoteHoist?: boolean;
      } = {},
    ): string | null => {
      if (visited.has(oldId)) return null;
      const block = byId.get(oldId);
      const nextId = idMap.get(oldId);
      if (!block || !nextId) return null;

      let destParentId = parentId;
      let destParentFlavour = parentFlavour;
      let destParentInFootnote = parentInFootnote;
      let destIndex: number | undefined;
      let destAncestors = ancestors;

      const allowedInsideFootnote =
        !store.schema.flavourSchemaMap.has("myoxus:footnote-definition") ||
        canAcceptChildFlavour(
          store,
          block.flavour,
          "myoxus:footnote-definition",
        );
      const insideFootnoteContext =
        parentInFootnote || parentFlavour === "myoxus:footnote-definition";
      const allowedInCurrentParent =
        canAcceptChildFlavour(store, block.flavour, parentFlavour) &&
        (!insideFootnoteContext || allowedInsideFootnote);

      if (allowedInCurrentParent) {
        if (options.isRootContent) {
          destIndex = allocateTargetIndex();
        }
      } else {
        // Walk inward-to-outward ancestors first (e.g., keeping a table inside a
        // callout inside a footnote definition within that footnote definition)
        // before hoisting to the owning `myoxus:note`.
        let matched = false;
        for (let i = ancestors.length - 1; i >= 0; i -= 1) {
          const ancestor = ancestors[i]!;
          if (!options.allowNoteHoist && ancestor.id === owningNoteId) {
            continue;
          }
          if (ancestor.inFootnote && !allowedInsideFootnote) {
            continue;
          }
          if (canAcceptChildFlavour(store, block.flavour, ancestor.flavour)) {
            destParentId = ancestor.id;
            destParentFlavour = ancestor.flavour;
            destParentInFootnote = ancestor.inFootnote;
            destAncestors = ancestors.slice(0, i);
            if (ancestor.id === owningNoteId && options.allowNoteHoist) {
              destIndex = allocateNoteIndex();
            } else if (
              options.allowNoteHoist &&
              ancestor.id === effectiveTargetParentId
            ) {
              destIndex = allocateTargetIndex();
            }
            matched = true;
            break;
          }
        }
        if (!matched) {
          if (
            options.allowNoteHoist &&
            owningNoteFlavour &&
            canAcceptChildFlavour(store, block.flavour, owningNoteFlavour)
          ) {
            destParentId = owningNoteId;
            destParentFlavour = owningNoteFlavour;
            destParentInFootnote = false;
            destAncestors = [];
            destIndex = allocateNoteIndex();
          } else {
            return null;
          }
        }
      }

      visited.add(oldId);
      const hydratedProps = hydrateSnapshotValue(
        block.props ?? {},
        idMap,
        footnoteLabelByOldDefId,
      ) as Record<string, unknown>;
      if (block.flavour === "myoxus:footnote-definition") {
        const mappedLabel = footnoteLabelByOldDefId.get(oldId);
        if (mappedLabel) {
          hydratedProps.label = mappedLabel;
        }
      }
      store.addBlock(
        block.flavour,
        { ...hydratedProps, id: nextId },
        destParentId,
        destIndex,
      );

      const childInFootnote =
        destParentInFootnote || block.flavour === "myoxus:footnote-definition";
      const childAncestors =
        destParentFlavour &&
        (options.allowNoteHoist || destParentId !== owningNoteId)
          ? [
              ...destAncestors,
              {
                id: destParentId,
                flavour: destParentFlavour,
                inFootnote: destParentInFootnote,
              },
            ]
          : destAncestors;
      for (const childOldId of block.children ?? []) {
        insertSubtree(
          childOldId,
          nextId,
          block.flavour,
          childInFootnote,
          childAncestors,
          { allowNoteHoist: options.allowNoteHoist },
        );
      }
      return nextId;
    };

    for (const rootId of payload.contentRootIds) {
      const created = insertSubtree(
        rootId,
        effectiveTargetParentId,
        targetParentFlavour,
        targetInsideFootnote,
        [],
        { isRootContent: true, allowNoteHoist: true },
      );
      if (created) {
        insertedContentIds.push(created);
      }
    }
    for (const footnoteId of payload.footnoteDefinitionIds) {
      const created = insertSubtree(
        footnoteId,
        owningNoteId,
        owningNoteFlavour,
        false,
        [],
        { allowNoteHoist: false },
      );
      if (created) {
        insertedFootnoteIds.push(created);
      }
    }
  });
  store.captureSync();

  return { insertedContentIds, insertedFootnoteIds };
}
