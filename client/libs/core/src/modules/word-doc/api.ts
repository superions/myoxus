// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type CreateWordDocInput,
  type CreateWordDocMutation,
  createWordDocMutation,
  type DuplicateWordDocInput,
  type DuplicateWordDocMutation,
  duplicateWordDocMutation,
  type InstantiateWordDocTemplateInput,
  type InstantiateWordDocTemplateMutation,
  instantiateWordDocTemplateMutation,
  type RenameWordDocInput,
  type RenameWordDocMutation,
  renameWordDocMutation,
  type UnlockWordDocProtectionInput,
  type UnlockWordDocProtectionMutation,
  unlockWordDocProtectionMutation,
  type WordDocInfoQuery,
  wordDocInfoQuery,
  WordDocEditProtection,
  type WordDocPackageFlavor,
} from "@myoxus/graphql";

import type { Server } from "../server/entities/server";

export type WordDocInfo = WordDocInfoQuery["wordDocInfo"];
export type WordDocProtectedFlags = WordDocInfo["protectedFlags"];
export type WordDocMutationResult = CreateWordDocMutation["createWordDoc"];
export type WordDocRenameResult = RenameWordDocMutation["renameWordDoc"];
export type WordDocUnlockResult =
  UnlockWordDocProtectionMutation["unlockWordDocProtection"];

export type WordDocMarkupViewMode =
  "all_markup" | "simple_markup" | "no_markup" | "original";

export type WordDocFlavorExtension = "docx" | "docm" | "dotx" | "dotm";

export type WordDocPackageSelection =
  | { selection: "current" }
  | { selection: "original" }
  | { selection: "history"; historyId: number };

export type WordDocHttpEditProtection =
  "readOnly" | "comments" | "trackedChanges" | "forms" | "formattingOnly";

/** Raw JSON protection flags serialized by `WD-04b` HTTP import routes (`skip_serializing_if` omits false/none). */
export interface WordDocHttpProtectedFlags {
  readonly signed?: boolean;
  readonly writeProtected?: boolean;
  readonly editRestriction?: WordDocHttpEditProtection | null;
  readonly protectFormatting?: boolean;
  readonly hasPasswordHash?: boolean;
}

/** Exact JSON diagnostics returned by `POST /docs/import/word-doc[/from-blob]` (`WD-04b`). */
export interface WordDocImportDiagnostics {
  readonly hasMailMerge: boolean;
  readonly removePersonalInfo: boolean;
  readonly removeDateTime: boolean;
  readonly wasEncrypted: boolean;
  readonly convertedFromFormat?: string;
}

export interface WordDocImportResponse {
  readonly id: string;
  readonly title: string;
  readonly packageFlavor: WordDocFlavorExtension;
  readonly protectedFlags: WordDocHttpProtectedFlags;
  readonly diagnostics: WordDocImportDiagnostics;
}

const HTTP_EDIT_PROTECTION_TO_GQL: Readonly<
  Record<WordDocHttpEditProtection, WordDocEditProtection>
> = {
  readOnly: WordDocEditProtection.ReadOnly,
  comments: WordDocEditProtection.Comments,
  trackedChanges: WordDocEditProtection.TrackedChanges,
  forms: WordDocEditProtection.Forms,
  formattingOnly: WordDocEditProtection.FormattingOnly,
};

/** Normalize sparse HTTP `protectedFlags` JSON into the complete GraphQL `WordDocProtectedFlags` shape. */
export function normalizeWordDocProtectedFlags(
  raw: WordDocHttpProtectedFlags | null | undefined,
): WordDocProtectedFlags {
  const signed = raw?.signed === true;
  const writeProtected = raw?.writeProtected === true;
  const editRestriction = raw?.editRestriction
    ? (HTTP_EDIT_PROTECTION_TO_GQL[raw.editRestriction] ?? null)
    : null;
  const protectFormatting = raw?.protectFormatting === true;
  const hasPasswordHash = raw?.hasPasswordHash === true;
  const isProtected =
    signed ||
    writeProtected ||
    editRestriction !== null ||
    protectFormatting ||
    hasPasswordHash;
  const canUnlockInPlace = isProtected && !signed && !writeProtected;
  return {
    signed,
    writeProtected,
    editRestriction,
    protectFormatting,
    hasPasswordHash,
    isProtected,
    canUnlockInPlace,
  };
}

/** Normalize a GraphQL `WordDocPackageFlavor`, HTTP header, or file suffix into a closed extension. */
export function packageFlavorToExtension(
  flavor: WordDocPackageFlavor | string | null | undefined,
): WordDocFlavorExtension | null {
  if (!flavor) return null;
  switch (String(flavor).trim().replace(/^\./, "").toLowerCase()) {
    case "docx":
      return "docx";
    case "docm":
      return "docm";
    case "dotx":
      return "dotx";
    case "dotm":
      return "dotm";
    default:
      return null;
  }
}

/** Read authoritative metadata and protection flags for one `WordDocument`. */
export async function fetchWordDocInfo(
  server: Pick<Server, "gql">,
  workspaceId: string,
  docId: string,
  signal?: AbortSignal,
): Promise<WordDocInfo> {
  const { wordDocInfo } = await server.gql({
    query: wordDocInfoQuery,
    variables: { workspaceId, docId },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return wordDocInfo;
}

/** Atomically create a blank `WordDocument` on the server. */
export async function createWordDoc(
  server: Pick<Server, "gql">,
  input: CreateWordDocInput,
  signal?: AbortSignal,
): Promise<WordDocMutationResult> {
  const { createWordDoc: created } = await server.gql({
    query: createWordDocMutation,
    variables: { input },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return created;
}

/** Rename a `WordDocument` without mutating original package bytes when unedited. */
export async function renameWordDoc(
  server: Pick<Server, "gql">,
  input: RenameWordDocInput,
  signal?: AbortSignal,
): Promise<WordDocRenameResult> {
  const { renameWordDoc: renamed } = await server.gql({
    query: renameWordDocMutation,
    variables: { input },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return renamed;
}

/** Duplicate a `WordDocument` (or create an unprotected editable copy when `editCopy` is true). */
export async function duplicateWordDoc(
  server: Pick<Server, "gql">,
  input: DuplicateWordDocInput,
  signal?: AbortSignal,
): Promise<DuplicateWordDocMutation["duplicateWordDoc"]> {
  const { duplicateWordDoc: duplicated } = await server.gql({
    query: duplicateWordDocMutation,
    variables: {
      input: {
        ...input,
        editCopy: input.editCopy ?? false,
        discardMailMerge: input.discardMailMerge ?? false,
      },
    },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return duplicated;
}

/** Instantiate a new `.docx` `WordDocument` from a workspace template or `.dotx` document. */
export async function instantiateWordDocTemplate(
  server: Pick<Server, "gql">,
  input: InstantiateWordDocTemplateInput,
  signal?: AbortSignal,
): Promise<InstantiateWordDocTemplateMutation["instantiateWordDocTemplate"]> {
  const { instantiateWordDocTemplate: created } = await server.gql({
    query: instantiateWordDocTemplateMutation,
    variables: { input },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return created;
}

/** One heading/outline entry returned by `POST /word-fields/refresh` (`WD-09b-1`). */
export interface WordDocServerTocEntry {
  readonly level: number;
  readonly title: string;
  readonly pageIndex: number;
  readonly pageNumber: number;
  readonly bookmark?: string | null;
}

/** One resolved `PAGEREF` target returned by `POST /word-fields/refresh` (`WD-09b-1`). */
export interface WordDocServerPageRefEntry {
  readonly bookmark: string;
  readonly pageIndex: number;
  readonly pageNumber: number;
  readonly formattedPage?: string | null;
}

/** Body block span for an imported simple TOC (`TOCHeading` + contiguous `TOC*`). */
export interface WordDocServerTocSpan {
  readonly startBlock: number;
  readonly endBlock: number;
  readonly inSdt: boolean;
}

/** Server response from `POST /api/workspaces/{ws}/docs/{docId}/word-fields/refresh`. */
export interface WordDocFieldRefreshResponse {
  readonly tocEntries: readonly WordDocServerTocEntry[];
  readonly pageRefs: readonly WordDocServerPageRefEntry[];
  readonly pageCount: number;
  readonly tocSpan?: WordDocServerTocSpan | null;
}

export class WordDocFieldRefreshHttpError extends Error {
  readonly status: number;
  readonly code?: string;
  constructor(status: number, message: string, code?: string) {
    super(message);
    this.name = "WordDocFieldRefreshHttpError";
    this.status = status;
    this.code = code;
  }
}

/**
 * Compute authoritative TOC entries, `PAGEREF` page numbers, and total page
 * count via server `wordcraft-layout` (`WD-09b-1` / `WD-09b-2`).
 */
export async function refreshWordDocFields(
  workspaceId: string,
  docId: string,
  options: {
    readonly markupMode?: WordDocMarkupViewMode;
    readonly showComments?: boolean;
    readonly signal?: AbortSignal;
  } = {},
): Promise<WordDocFieldRefreshResponse> {
  const params = new URLSearchParams();
  if (options.markupMode) {
    params.set("markup_mode", options.markupMode);
  }
  if (options.showComments) {
    params.set("show_comments", "true");
  }
  const qs = params.toString();
  const url = `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}/word-fields/refresh${qs ? `?${qs}` : ""}`;
  const resp = await fetch(url, {
    method: "POST",
    credentials: "include",
    signal: options.signal,
  });
  if (!resp.ok) {
    let code: string | undefined;
    let message = `Word field refresh failed (HTTP ${resp.status})`;
    try {
      const body = (await resp.json()) as {
        code?: string;
        message?: string;
      };
      if (typeof body.code === "string") code = body.code;
      if (typeof body.message === "string" && body.message.trim().length > 0) {
        message = body.message;
      }
    } catch {
      // Fall back to status-based error text.
    }
    throw new WordDocFieldRefreshHttpError(resp.status, message, code);
  }
  return (await resp.json()) as WordDocFieldRefreshResponse;
}

/** Verify an enforcement password (or unlock an unprotected `w:documentProtection` lock) in place. */
export async function unlockWordDocProtection(
  server: Pick<Server, "gql">,
  input: UnlockWordDocProtectionInput,
  signal?: AbortSignal,
): Promise<WordDocUnlockResult> {
  const { unlockWordDocProtection: result } = await server.gql({
    query: unlockWordDocProtectionMutation,
    variables: { input },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return result;
}
