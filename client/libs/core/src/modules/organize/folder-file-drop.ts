// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { isSupportedEmailFile } from "@myoxus/core/editor/attachment-viewer/attachment-actions";
import {
  isSupportedOfficeFile,
  isSupportedPresentationFile,
} from "@myoxus/core/editor/virgultum/doc-editor/office-block-insert";
import { isWorkbookFile } from "@myoxus/core/modules/workbook/preview";
import type { StructureTreeStateService } from "@myoxus/core/modules/structure-tree";
import { generateFractionalIndexingKeyBetween } from "@myoxus/infra";

import type { OrganizeService } from "./services/organize";

const ORGANIZE_ROOT_PATH = ["organize"];

export type FolderDropFileKind =
  | "text_doc"
  | "xlsx"
  | "pptx"
  | "email"
  | "markdown"
  | "html"
  | "mermaid"
  | "bpmn";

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
 * - Native Text document (`text_doc`, server-backed)
 * - Native Spreadsheet (`.xlsx`, server-backed)
 * - Native Presentation (`pptx`, server-backed)
 * - E-mail (`.eml` / `.msg`, server-backed)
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
  if (isSupportedEmailFile(file)) return "email";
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

/** Server-backed Office and e-mail formats require an online cloud workspace. */
export function isCloudOnlyFolderDropKind(kind: FolderDropFileKind): boolean {
  return (
    kind === "text_doc" ||
    kind === "xlsx" ||
    kind === "pptx" ||
    kind === "email"
  );
}

/**
 * Expands every ancestor branch up to `folderId` in the sidebar structure tree
 * so newly imported items become immediately visible in the Organizer.
 */
export function expandFolderBranchInSidebar(
  organizeService: OrganizeService | undefined,
  structureTreeStateService: StructureTreeStateService | undefined,
  folderId: string,
): void {
  if (!organizeService || !structureTreeStateService) return;
  const rows = organizeService.folderTree.allFolderRows$.value;
  const byId = new Map(rows.map((row) => [row.id, row]));
  const chain: string[] = [];
  const visited = new Set<string>();
  let cursor: string | null = folderId;
  while (cursor && !visited.has(cursor)) {
    visited.add(cursor);
    const row = byId.get(cursor);
    if (!row || row.type !== "folder") break;
    chain.unshift(row.id);
    cursor = row.parentId ?? null;
  }
  if (chain.length === 0) {
    chain.push(folderId);
  }
  let path = ORGANIZE_ROOT_PATH;
  for (const id of chain) {
    path = [...path, `folder-${id}`];
    structureTreeStateService.setCollapsed(path, false);
  }
}

/**
 * Links client-imported document IDs into `folderId` directly through
 * `FolderStore` (avoiding eager `FolderNode` hydration across collapsed
 * branches), expands the sidebar folder branch, and highlights imported rows.
 */
export function linkDocIdsIntoFolder(
  organizeService: OrganizeService | undefined,
  structureTreeStateService: StructureTreeStateService | undefined,
  folderId: string,
  docIds: readonly string[],
): string[] {
  if (!organizeService || docIds.length === 0) return [];
  const folderTree = organizeService.folderTree;
  const rows = folderTree.allFolderRows$.value;
  const folderRow = rows.find(
    (row) => row.id === folderId && row.type === "folder",
  );
  if (!folderRow) return [];

  let minIndex: string | null = null;
  for (const row of rows) {
    if (row.parentId === folderId && row.index) {
      if (minIndex === null || row.index < minIndex) {
        minIndex = row.index;
      }
    }
  }

  const linked: string[] = [];
  for (const docId of docIds) {
    try {
      const nextIndex = generateFractionalIndexingKeyBetween(null, minIndex);
      folderTree.rootFolder.store.createLink(folderId, "doc", docId, nextIndex);
      minIndex = nextIndex;
      linked.push(docId);
    } catch {
      // Folder may have been deleted concurrently; leave the document accessible in All content.
    }
  }

  if (linked.length > 0) {
    expandFolderBranchInSidebar(
      organizeService,
      structureTreeStateService,
      folderId,
    );
    organizeService.markRecentlyImportedDocs(linked);
    organizeService.notifyFolderImportCompleted();
  }
  return linked;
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
