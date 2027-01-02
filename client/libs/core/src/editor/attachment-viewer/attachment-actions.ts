// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { isWorkbookFile } from "@myoxus/core/modules/workbook/preview";
import { downloadBlob } from "@myoxus/core/utils/resource";
import { formatSize } from "@virgultum/editor/shared/utils";
import type { AttachmentBlockModel } from "@virgultum/editor/model";

import {
  isSupportedOfficeFile,
  isSupportedPresentationFile,
} from "../virgultum/doc-editor/office-block-insert";
import type { AttachmentPreviewKind } from "./contracts";

export interface AttachmentNameParts {
  readonly stem: string;
  readonly extension: string;
}

/**
 * Splits a filename into display stem and lowercase extension without leading dot.
 */
export function splitAttachmentFilename(rawName: string): AttachmentNameParts {
  const trimmed = rawName.trim();
  const dotIndex = trimmed.lastIndexOf(".");
  if (dotIndex <= 0 || dotIndex === trimmed.length - 1) {
    return { stem: trimmed || "file", extension: "" };
  }
  return {
    stem: trimmed.slice(0, dotIndex),
    extension: trimmed.slice(dotIndex + 1),
  };
}

export function formatAttachmentSize(size: number | undefined): string {
  if (typeof size !== "number" || !Number.isFinite(size) || size < 0) {
    return "";
  }
  return formatSize(size) ?? "";
}

const AUDIO_EXTENSIONS = new Set([
  "mp3",
  "wav",
  "ogg",
  "flac",
  "m4a",
  "aac",
  "opus",
]);

const SUPPORTED_EMAIL_EXTENSIONS = new Set(["eml", "msg"]);
const SUPPORTED_EMAIL_MIMES = new Set([
  "message/rfc822",
  "application/vnd.ms-outlook",
]);

/**
 * Returns true when an attachment or dropped file is an RFC 5322 `.eml` or
 * Outlook `.msg` message. Rejects stemless dotfiles (`.eml`/`.msg`) and only
 * consults MIME fallback when the filename carries no extension so spoofed
 * `message/rfc822` MIME metadata never overrides explicit non-email extensions.
 */
export function isSupportedEmailFile(file: {
  readonly name?: string | null;
  readonly type?: string | null;
}): boolean {
  const name = (file.name ?? "").trim().toLowerCase();
  const ext = splitAttachmentFilename(name).extension.toLowerCase();
  if (SUPPORTED_EMAIL_EXTENSIONS.has(ext)) {
    return true;
  }
  if (name.includes(".")) {
    return false;
  }
  const mime = (file.type ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  return SUPPORTED_EMAIL_MIMES.has(mime);
}

/**
 * Resolves a normalized `.eml` or `.msg` leaf filename for server preview and
 * import requests when attachment or dropped-file metadata only carries a MIME
 * type or a stemless dotfile name.
 */
export function normalizeEmailFilename(
  name?: string | null,
  mime?: string | null,
): string {
  const leaf = ((name ?? "").trim().split(/[\\/]/).pop() ?? "").trim();
  const lower = leaf.toLowerCase();
  if (lower.endsWith(".eml") || lower.endsWith(".msg")) {
    const ext = lower.slice(-4);
    const stem = leaf.slice(0, -4).trim();
    if (stem.length > 0 && !/^\.+$/.test(stem)) {
      return leaf;
    }
    return `message${ext}`;
  }
  const normalizedMime = (mime ?? "")
    .trim()
    .toLowerCase()
    .split(";")[0]
    ?.trim();
  const ext = normalizedMime === "application/vnd.ms-outlook" ? ".msg" : ".eml";
  const cleanedStem = leaf.replace(/\.+$/, "").trim();
  return cleanedStem.length > 0 && !/^\.+$/.test(cleanedStem)
    ? `${cleanedStem}${ext}`
    : `message${ext}`;
}

/**
 * Short uppercase format badge (`EML` or `MSG`) for header, embedded card, and
 * import result chrome.
 */
export function emailFileFormatBadge(
  name?: string | null,
  mime?: string | null,
): "EML" | "MSG" | null {
  const leaf = ((name ?? "").trim().split(/[\\/]/).pop() ?? "").trim();
  const lower = leaf.toLowerCase();
  if (lower.endsWith(".msg")) return "MSG";
  if (lower.endsWith(".eml")) return "EML";
  const normalizedMime = (mime ?? "")
    .trim()
    .toLowerCase()
    .split(";")[0]
    ?.trim();
  if (normalizedMime === "application/vnd.ms-outlook") return "MSG";
  if (normalizedMime === "message/rfc822") return "EML";
  return null;
}

export function classifyAttachment(
  model: AttachmentBlockModel,
): AttachmentPreviewKind {
  const mime = (model.props?.type ?? "").toLowerCase();
  const name = (model.props?.name ?? "").toLowerCase();
  const ext = splitAttachmentFilename(name).extension.toLowerCase();
  if (isWorkbookFile({ name, type: mime })) return "workbook";
  if (mime === "application/pdf" || ext === "pdf") {
    return "pdf";
  }
  if (mime.startsWith("audio/") || AUDIO_EXTENSIONS.has(ext)) {
    return "audio";
  }
  if (
    isSupportedOfficeFile({
      name: model.props?.name,
      type: model.props?.type,
    })
  ) {
    return "office";
  }
  if (
    isSupportedPresentationFile({
      name: model.props?.name,
      type: model.props?.type,
    })
  ) {
    return "presentation";
  }
  if (
    isSupportedEmailFile({
      name: model.props?.name,
      type: model.props?.type,
    })
  ) {
    return "email";
  }
  return "unsupported";
}

/**
 * Downloads the binary payload of an attachment block from its document blob store.
 */
export async function download(model: AttachmentBlockModel): Promise<void> {
  const sourceId = model.props.sourceId;
  if (!sourceId) return;
  const blob = await model.store.blobSync.get(sourceId);
  if (!blob) return;
  const fileName = model.props.name || "attachment";
  const typedBlob =
    blob.type || !model.props.type
      ? blob
      : new Blob([blob], { type: model.props.type });
  downloadBlob(typedBlob, fileName);
}
