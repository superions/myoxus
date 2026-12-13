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
