// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  isSupportedOfficeFile,
  isSupportedPresentationFile,
} from "@myoxus/core/editor/virgultum/doc-editor/office-block-insert";
import { isWorkbookFile } from "@myoxus/core/modules/workbook/preview";

export type FolderDropFileKind =
  "text_doc" | "xlsx" | "pptx" | "markdown" | "html" | "mermaid" | "bpmn";

export interface ExtractedDroppedFiles {
  readonly files: File[];
  readonly directoryCount: number;
}

type WebkitEntryLike = {
  readonly isDirectory?: boolean;
};

type DataTransferItemWithEntry = DataTransferItem & {
  webkitGetAsEntry?: () => WebkitEntryLike | null;
};

/**
 * Classifies one dropped OS file into its single-document Myoxus import kind,
 * or `null` when the file is unsupported for direct folder import.
 *
 * Matches the authoritative single-file import matrix:
 * - Native Word / Office text (`text_doc`, server-backed)
 * - Native Spreadsheet (`.xlsx`, server-backed)
 * - Native Presentation (`pptx`, server-backed)
 * - Client-imported single documents (`markdown`, `html`, `mermaid`, `bpmn`)
 */
export function classifyFolderDropFile(
  file: Pick<File, "name" | "type">,
): FolderDropFileKind | null {
  const lower = file.name.trim().toLowerCase();
  if (!lower) return null;
  if (isWorkbookFile(file)) return "xlsx";
  if (isSupportedPresentationFile(file)) return "pptx";
  if (isSupportedOfficeFile(file)) return "text_doc";
  if (lower.endsWith(".md") || lower.endsWith(".markdown")) return "markdown";
  if (lower.endsWith(".html") || lower.endsWith(".htm")) return "html";
  if (lower.endsWith(".mmd") || lower.endsWith(".mermaid")) return "mermaid";
  if (lower.endsWith(".bpmn")) return "bpmn";
  if (!lower.includes(".")) {
    const mime = (file.type ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
    if (mime === "text/markdown" || mime === "text/x-markdown") {
      return "markdown";
    }
    if (mime === "text/html") {
      return "html";
    }
  }
  return null;
}

/** Server-backed Office formats require an online cloud workspace. */
export function isCloudOnlyFolderDropKind(kind: FolderDropFileKind): boolean {
  return kind === "text_doc" || kind === "xlsx" || kind === "pptx";
}

/** Checks whether a drag payload advertises OS files (`Files` MIME token). */
export function isExternalFileDragTypes(
  types: readonly string[] | DOMStringList | null | undefined,
): boolean {
  if (!types) return false;
  for (const type of Array.from(types)) {
    if (type === "Files") return true;
  }
  return false;
}

/**
 * Synchronously extracts dropped `File` objects and counts OS directories from
 * a `DataTransferItemList` (or `FileList` fallback). Must be invoked inside the
 * synchronous `drop` event turn before the browser clears `DataTransfer`.
 */
function extractFromItemsAndFallback(
  items: ArrayLike<DataTransferItem> | null | undefined,
  fallbackFiles: readonly File[],
): ExtractedDroppedFiles {
  if (items && items.length > 0) {
    const files: File[] = [];
    let directoryCount = 0;
    let sawFileItem = false;
    for (const rawItem of Array.from(items)) {
      const item = rawItem as DataTransferItemWithEntry | undefined;
      if (!item || item.kind !== "file") continue;
      sawFileItem = true;
      const entry =
        typeof item.webkitGetAsEntry === "function"
          ? item.webkitGetAsEntry()
          : null;
      if (entry?.isDirectory) {
        directoryCount += 1;
        continue;
      }
      const file = item.getAsFile();
      if (file) {
        files.push(file);
      }
    }
    if (sawFileItem) {
      return { files, directoryCount };
    }
  }
  return {
    files: [...fallbackFiles],
    directoryCount: 0,
  };
}

export function extractDroppedFilesFromDataTransfer(
  dataTransfer: DataTransfer | null | undefined,
): ExtractedDroppedFiles {
  if (!dataTransfer) return { files: [], directoryCount: 0 };
  const fallback = dataTransfer.files ? Array.from(dataTransfer.files) : [];
  return extractFromItemsAndFallback(dataTransfer.items, fallback);
}

export function extractDroppedFilesFromExternalSource(source: {
  readonly items?: readonly DataTransferItem[];
  readonly types?: readonly string[];
}): ExtractedDroppedFiles {
  return extractFromItemsAndFallback(source.items, []);
}
