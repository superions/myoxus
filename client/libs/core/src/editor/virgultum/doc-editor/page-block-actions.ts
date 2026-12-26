// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
import type { CSSProperties } from "react";

import type { FrameworkProvider } from "@myoxus/infra";
import {
  downloadBlobUrl as triggerBlobUrlDownload,
  notify,
} from "@myoxus/ui-facade";
import {
  Text,
  type BlockModel,
  type DeltaInsert,
  type Store,
} from "@virgultum/core/store";
import { isValidUrl, normalizeUrl, readImageSize } from "@virgultum/core/utils";
import {
  loomUrlRegex,
  parseGitForgeUrl,
  youtubeUrlRegex,
} from "@virgultum/embeds/provider-data";

import { attachmentFileLimit } from "../../view-extensions/editor-view/file-size-limit";
import { resolveInsertParent } from "./page-slash-registry";
import { restorePageRange } from "./plain-page-input";

const FIGMA_URL_RE =
  /^https:\/\/(?:[\w.-]+\.)?figma\.com\/(?:file|proto|design|board|deck|slides)\//i;

export function embedFlavourForUrl(url: string): string {
  if (youtubeUrlRegex.test(url)) return "myoxus:embed-youtube";
  if (loomUrlRegex.test(url)) return "myoxus:embed-loom";
  if (FIGMA_URL_RE.test(url)) return "myoxus:embed-figma";
  if (parseGitForgeUrl(url)) return "myoxus:embed-github";
  return "myoxus:bookmark";
}

export function downloadBlobUrl(url: string, filename: string) {
  triggerBlobUrlDownload(url, filename);
}

export function deletePageBlock(model: BlockModel) {
  const store = model.store;
  if (store.readonly || store.getModelById(model.id) !== model) return false;
  store.captureSync();
  store.deleteBlock(model);
  store.captureSync();
  return true;
}

function cloneBlockValue(value: unknown): unknown {
  if (value instanceof Text) {
    return new Text(value.toDelta() as DeltaInsert[]);
  }
  if (Array.isArray(value)) {
    return value.map((item) => cloneBlockValue(item));
  }
  if (value && typeof value === "object") {
    const prototype = Object.getPrototypeOf(value);
    if (prototype === Object.prototype || prototype === null) {
      const cloned: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(value)) {
        cloned[k] = cloneBlockValue(v);
      }
      return cloned;
    }
  }
  return value;
}

function cloneBlockProps(model: BlockModel): Record<string, unknown> {
  const props: Record<string, unknown> = {};
  const isMermaid = model.flavour === "myoxus:mermaid";
  for (const [key, value] of Object.entries(
    model.props as Record<string, unknown>,
  )) {
    if (key.endsWith("$")) continue;
    // Duplicated Mermaid blocks must never alias the original block's Surface
    // elements or legacy frame; mount reconciliation materializes fresh ones.
    if (isMermaid && key === "childElementIds") {
      props.childElementIds = Object.create(null);
      continue;
    }
    if (isMermaid && key === "reference") continue;
    if (key === "text" && model.text) {
      props.text = new Text(model.text.toDelta() as DeltaInsert[]);
    } else if (value !== undefined) {
      props[key] = cloneBlockValue(value);
    }
  }
  return props;
}

function cloneBlockSubtree(
  store: Store,
  source: BlockModel,
  parent: BlockModel,
  index: number,
): string {
  const createdId = store.addBlock(
    source.flavour,
    cloneBlockProps(source),
    parent,
    index,
  );
  const createdModel = store.getModelById(createdId);
  if (createdModel && source.children.length) {
    source.children.forEach((child, childIndex) => {
      cloneBlockSubtree(store, child, createdModel, childIndex);
    });
  }
  return createdId;
}

export function duplicatePageBlock(model: BlockModel): string | null {
  const store = model.store;
  if (store.readonly || store.getModelById(model.id) !== model) return null;
  const parent = store.getParent(model);
  if (!parent) return null;
  const index = parent.children.indexOf(model);
  if (index < 0) return null;
  let created: string | null = null;
  store.captureSync();
  store.transact(() => {
    created = cloneBlockSubtree(store, model, parent, index + 1);
  });
  store.captureSync();
  return created;
}

/**
 * Keyboard navigation / removal / Enter-insert for focused atomic blocks
 * (images, attachments, bookmarks, embeds, dividers) in Page mode.
 */
export function leaveAtomicPageBlock(
  root: HTMLElement | null,
  model: BlockModel,
  direction: -1 | 1,
  remove: boolean,
  insertAfter = false,
) {
  const store = model.store;
  const parent = store.getParent(model);
  if (!parent || store.getModelById(model.id) !== model) return;
  if ((remove || insertAfter) && store.readonly) return;
  const siblings = parent.children;
  const index = siblings.indexOf(model);
  if (index < 0) return;
  let next: BlockModel | undefined =
    siblings[index + direction] ?? siblings[index - direction];
  let targetId = next?.id;
  if (remove || insertAfter) {
    store.captureSync();
    store.transact(() => {
      if (remove) store.deleteBlock(model);
      if (insertAfter || !next) {
        targetId = store.addBlock(
          "myoxus:paragraph",
          {},
          parent,
          index + (insertAfter ? 1 : 0),
        );
        next = undefined;
      }
    });
    store.captureSync();
  }
  if (!root || !targetId) return;
  const targetModel = store.getModelById(targetId);
  requestAnimationFrame(() => {
    if (!root.isConnected) return;
    if (targetModel?.text) {
      const point = {
        id: targetId!,
        offset:
          next && next === siblings[index - 1]
            ? (targetModel.text.length ?? 0)
            : 0,
      };
      root
        .querySelector<HTMLElement>("[data-page-body]")
        ?.focus({ preventScroll: true });
      restorePageRange(root, { anchor: point, focus: point });
    } else {
      root
        .querySelector<HTMLElement>(
          `[data-block-id="${CSS.escape(targetId!)}"]`,
        )
        ?.focus({ preventScroll: true });
    }
  });
}

export async function copyOrCutPageBlock(
  model: BlockModel,
  action: "copy" | "cut",
  framework: FrameworkProvider,
  signal: AbortSignal,
) {
  const { copyPageBlock } = await import("./page-block-copy");
  await copyPageBlock(model, framework, signal);
  if (action === "cut" && !signal.aborted) {
    deletePageBlock(model);
  }
}

/**
 * Upload and insert dropped or pasted files directly after an anchor Page block.
 * Shared by clipboard paste, Page-level OS file drop, and the Office Smart Insert
 * dialog's "Keep as file attachment" fallback.
 */
export async function insertFilesAfterPageBlock(
  model: BlockModel,
  files: File[],
): Promise<boolean> {
  const store = model.store;
  if (store.readonly || store.getModelById(model.id) !== model) return false;
  if (!files.length) return false;
  const prepared: Array<{
    flavour: string;
    props: Record<string, unknown>;
  }> = [];
  for (const file of files) {
    if (file.size > attachmentFileLimit.maxFileSize) {
      attachmentFileLimit.onOverFileSize();
      continue;
    }
    if (
      file.type.startsWith("image/") &&
      store.schema.flavourSchemaMap.has("myoxus:image")
    ) {
      const [imageSize, sourceId] = await Promise.all([
        readImageSize(file),
        store.blobSync.set(file),
      ]);
      prepared.push({
        flavour: "myoxus:image",
        props: { size: file.size, sourceId, ...imageSize },
      });
    } else if (store.schema.flavourSchemaMap.has("myoxus:attachment")) {
      const sourceId = await store.blobSync.set(file);
      prepared.push({
        flavour: "myoxus:attachment",
        props: {
          name: file.name,
          size: file.size,
          type: file.type || "application/octet-stream",
          sourceId,
        },
      });
    }
  }
  if (!prepared.length) return true;
  if (store.readonly || store.getModelById(model.id) !== model) return false;
  const fallbackNote = store.getBlocksByFlavour("myoxus:note")[0]?.model;
  // Resolve each prepared entry's parent independently so mixed batches (e.g. an
  // image allowed inside a footnote followed by an attachment that must hoist to
  // the owning note) never throw SchemaValidateError mid-transaction.
  const resolveTargetForFlavour = (flavour: string) =>
    resolveInsertParent(store, model, flavour) ??
    (store.schema.safeValidate(flavour, model.flavour, [])
      ? { parent: model, anchor: model, index: model.children.length - 1 }
      : fallbackNote &&
          store.schema.safeValidate(flavour, fallbackNote.flavour, [])
        ? {
            parent: fallbackNote,
            anchor: fallbackNote,
            index: fallbackNote.children.length - 1,
          }
        : null);
  const resolvedEntries = prepared
    .map((entry) => ({
      entry,
      target: resolveTargetForFlavour(entry.flavour),
    }))
    .filter(
      (
        item,
      ): item is {
        entry: { flavour: string; props: Record<string, unknown> };
        target: { parent: BlockModel; anchor: BlockModel; index: number };
      } => item.target !== null,
    );
  if (!resolvedEntries.length) return false;
  const nextIndexByParent = new Map<string, number>();
  store.captureSync();
  store.transact(() => {
    for (const { entry, target } of resolvedEntries) {
      const insertAt =
        nextIndexByParent.get(target.parent.id) ?? target.index + 1;
      store.addBlock(entry.flavour, entry.props, target.parent, insertAt);
      nextIndexByParent.set(target.parent.id, insertAt + 1);
    }
  });
  store.captureSync();
  return true;
}

/**
 * Paste files, URLs, or plain text directly after a focused atomic Page block
 * without handing off to VirgultumEditor.
 */
export async function pasteAfterPageBlock(
  model: BlockModel,
  data: DataTransfer,
): Promise<boolean> {
  const store = model.store;
  if (store.readonly || store.getModelById(model.id) !== model) return false;
  const files = Array.from(data.files ?? []);
  if (files.length && !isPairedSpreadsheetPreviewPaste(data)) {
    return insertFilesAfterPageBlock(model, files);
  }

  const rawText = data.getData("text/plain");
  if (!rawText) return false;
  const trimmed = rawText.trim();
  if (trimmed && !trimmed.includes("\n") && isValidUrl(trimmed)) {
    const normalized = normalizeUrl(trimmed);
    const flavour = embedFlavourForUrl(normalized);
    const resolvedFlavour = store.schema.flavourSchemaMap.has(flavour)
      ? flavour
      : "myoxus:bookmark";
    const target = resolveInsertParent(store, model, resolvedFlavour);
    if (target) {
      store.captureSync();
      store.transact(() => {
        store.addBlock(
          resolvedFlavour,
          { url: normalized },
          target.parent,
          target.index + 1,
        );
      });
      store.captureSync();
      return true;
    }
  }

  const lines = rawText.replaceAll("\r\n", "\n").split("\n");
  const target = resolveInsertParent(store, model, "myoxus:paragraph");
  if (!target) return false;
  store.captureSync();
  store.transact(() => {
    lines.forEach((line, i) => {
      store.addBlock(
        "myoxus:paragraph",
        { text: new Text(line) },
        target.parent,
        target.index + 1 + i,
      );
    });
  });
  store.captureSync();
  return true;
}

/**
 * Convert an inline link run into a Bookmark / Embed card block in one atomic
 * Store transaction without handing off to VirgultumEditor.
 */
export function convertLinkToEmbedCard(
  store: Store,
  model: BlockModel,
  start: number,
  end: number,
  rawUrl: string,
): string | null {
  if (
    store.readonly ||
    store.hasFixedText(model) ||
    store.getModelById(model.id) !== model ||
    !model.text
  )
    return null;
  const url = normalizeUrl(rawUrl.trim());
  if (!isValidUrl(url)) return null;
  const preferred = embedFlavourForUrl(url);
  const flavour = store.schema.flavourSchemaMap.has(preferred)
    ? preferred
    : "myoxus:bookmark";
  const target = resolveInsertParent(store, model, flavour);
  if (!target) return null;
  let blockId: string | null = null;
  store.captureSync();
  store.transact(() => {
    if (end > start) model.text!.delete(start, end - start);
    blockId = store.addBlock(flavour, { url }, target.parent, target.index + 1);
    if (
      target.anchor === model &&
      model.text?.yText.length === 0 &&
      model.children.length === 0
    ) {
      store.deleteBlock(model);
    }
  });
  store.captureSync();
  return blockId;
}

/**
 * Convert an external embed/bookmark card block back to an inline link paragraph.
 */
export function convertCardBlockToInlineLink(
  model: BlockModel,
  rawUrl: string,
  title?: string | null,
): string | null {
  const store = model.store;
  if (store.readonly || store.getModelById(model.id) !== model) return null;
  const parent = store.getParent(model);
  if (!parent) return null;
  const index = parent.children.indexOf(model);
  if (index < 0) return null;
  const url = normalizeUrl(rawUrl.trim());
  const label = title?.trim() || url;
  let paragraphId: string | null = null;
  store.captureSync();
  store.transact(() => {
    paragraphId = store.addBlock(
      "myoxus:paragraph",
      { text: new Text([{ insert: label, attributes: { link: url } }]) },
      parent,
      index,
    );
    store.deleteBlock(model);
  });
  store.captureSync();
  return paragraphId;
}

export function notifyCopied(message: string) {
  notify.success({ title: message });
}

/**
 * Spreadsheets (Excel, LibreOffice Calc, Apple Numbers) attach a synthesized
 * preview PNG in `clipboardData.files` alongside tabular `text/html` (`<table>`)
 * or TSV `text/plain`. Let those pastes fall through to table cell/area paste
 * instead of inserting the synthesized bitmap as a detached image block.
 */
export function isPairedSpreadsheetPreviewPaste(
  data: DataTransfer | null | undefined,
): boolean {
  if (!data?.files?.length) return false;
  const allImages = Array.from(data.files).every((file) =>
    file.type.startsWith("image/"),
  );
  if (!allImages) return false;
  const html = data.getData("text/html");
  const plain = data.getData("text/plain");
  return /<table[\s>]/i.test(html) || plain.includes("\t");
}

/** Returns true when stored image dimensions are finite and positive. */
export function hasPositiveImageDimensions(
  width?: number,
  height?: number,
): boolean {
  return (
    typeof width === "number" &&
    Number.isFinite(width) &&
    width > 0 &&
    typeof height === "number" &&
    Number.isFinite(height) &&
    height > 0
  );
}

/**
 * Reserves a stable themed frame for image blocks across lazy chunk loading,
 * blob retrieval, and browser decoding so async image mounts cause zero CLS.
 */
export function getImagePlaceholderStyle(
  width?: number,
  height?: number,
): CSSProperties {
  if (hasPositiveImageDimensions(width, height)) {
    return {
      width: `min(100%, ${width}px)`,
      aspectRatio: `${width} / ${height}`,
    };
  }
  return {
    width: "100%",
    minHeight: "12rem",
    aspectRatio: "16 / 9",
  };
}
