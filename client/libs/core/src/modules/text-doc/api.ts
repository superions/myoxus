// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type CreateTextDocInput,
  type CreateTextDocMutation,
  createTextDocMutation,
  type DuplicateTextDocInput,
  type DuplicateTextDocMutation,
  duplicateTextDocMutation,
  type InstantiateTextDocTemplateInput,
  type InstantiateTextDocTemplateMutation,
  instantiateTextDocTemplateMutation,
  type RenameTextDocInput,
  type RenameTextDocMutation,
  renameTextDocMutation,
  type UnlockTextDocProtectionInput,
  type UnlockTextDocProtectionMutation,
  unlockTextDocProtectionMutation,
  type TextDocInfoQuery,
  textDocInfoQuery,
  TextDocEditProtection,
  type TextDocPackageFlavor,
} from "@myoxus/graphql";

import type { Server } from "../server/entities/server";

export type TextDocInfo = TextDocInfoQuery["textDocInfo"];
export type TextDocProtectedFlags = TextDocInfo["protectedFlags"];
export type TextDocMutationResult = CreateTextDocMutation["createTextDoc"];
export type TextDocRenameResult = RenameTextDocMutation["renameTextDoc"];
export type TextDocUnlockResult =
  UnlockTextDocProtectionMutation["unlockTextDocProtection"];

export type TextDocMarkupViewMode =
  "all_markup" | "simple_markup" | "no_markup" | "original";

export type TextDocFlavorExtension = "docx" | "docm" | "dotx" | "dotm";

export type TextDocPackageSelection =
  | { selection: "current" }
  | { selection: "original" }
  | { selection: "history"; historyId: number };

export type TextDocHttpEditProtection =
  "readOnly" | "comments" | "trackedChanges" | "forms" | "formattingOnly";

/** Raw JSON protection flags serialized by `WD-04b` HTTP import routes (`skip_serializing_if` omits false/none). */
export interface TextDocHttpProtectedFlags {
  readonly signed?: boolean;
  readonly writeProtected?: boolean;
  readonly editRestriction?: TextDocHttpEditProtection | null;
  readonly protectFormatting?: boolean;
  readonly hasPasswordHash?: boolean;
}

/** Exact JSON diagnostics returned by `POST /docs/import/text-doc[/from-blob]` (`WD-04b`). */
export interface TextDocImportDiagnostics {
  readonly hasMailMerge: boolean;
  readonly removePersonalInfo: boolean;
  readonly removeDateTime: boolean;
  readonly wasEncrypted: boolean;
  readonly convertedFromFormat?: string;
}

export interface TextDocImportResponse {
  readonly id: string;
  readonly title: string;
  readonly packageFlavor: TextDocFlavorExtension;
  readonly protectedFlags: TextDocHttpProtectedFlags;
  readonly diagnostics: TextDocImportDiagnostics;
}

const HTTP_EDIT_PROTECTION_TO_GQL: Readonly<
  Record<TextDocHttpEditProtection, TextDocEditProtection>
> = {
  readOnly: TextDocEditProtection.ReadOnly,
  comments: TextDocEditProtection.Comments,
  trackedChanges: TextDocEditProtection.TrackedChanges,
  forms: TextDocEditProtection.Forms,
  formattingOnly: TextDocEditProtection.FormattingOnly,
};

/** Normalize sparse HTTP `protectedFlags` JSON into the complete GraphQL `TextDocProtectedFlags` shape. */
export function normalizeTextDocProtectedFlags(
  raw: TextDocHttpProtectedFlags | null | undefined,
): TextDocProtectedFlags {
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

/** Normalize a GraphQL `TextDocPackageFlavor`, HTTP header, or file suffix into a closed extension. */
export function packageFlavorToExtension(
  flavor: TextDocPackageFlavor | string | null | undefined,
): TextDocFlavorExtension | null {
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

/** Read authoritative metadata and protection flags for one `TextDocument`. */
export async function fetchTextDocInfo(
  server: Pick<Server, "gql">,
  workspaceId: string,
  docId: string,
  signal?: AbortSignal,
): Promise<TextDocInfo> {
  const { textDocInfo } = await server.gql({
    query: textDocInfoQuery,
    variables: { workspaceId, docId },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return textDocInfo;
}

/** Atomically create a blank `TextDocument` on the server. */
export async function createTextDoc(
  server: Pick<Server, "gql">,
  input: CreateTextDocInput,
  signal?: AbortSignal,
): Promise<TextDocMutationResult> {
  const { createTextDoc: created } = await server.gql({
    query: createTextDocMutation,
    variables: { input },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return created;
}

/** Rename a `TextDocument` without mutating original package bytes when unedited. */
export async function renameTextDoc(
  server: Pick<Server, "gql">,
  input: RenameTextDocInput,
  signal?: AbortSignal,
): Promise<TextDocRenameResult> {
  const { renameTextDoc: renamed } = await server.gql({
    query: renameTextDocMutation,
    variables: { input },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return renamed;
}

/** Duplicate a `TextDocument` (or create an unprotected editable copy when `editCopy` is true). */
export async function duplicateTextDoc(
  server: Pick<Server, "gql">,
  input: DuplicateTextDocInput,
  signal?: AbortSignal,
): Promise<DuplicateTextDocMutation["duplicateTextDoc"]> {
  const { duplicateTextDoc: duplicated } = await server.gql({
    query: duplicateTextDocMutation,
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

/** Instantiate a new `.docx` `TextDocument` from a workspace template or `.dotx` document. */
export async function instantiateTextDocTemplate(
  server: Pick<Server, "gql">,
  input: InstantiateTextDocTemplateInput,
  signal?: AbortSignal,
): Promise<InstantiateTextDocTemplateMutation["instantiateTextDocTemplate"]> {
  const { instantiateTextDocTemplate: created } = await server.gql({
    query: instantiateTextDocTemplateMutation,
    variables: { input },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return created;
}

/** One heading/outline entry returned by `POST /text-fields/refresh` (`WD-09b-1`). */
export interface TextDocServerTocEntry {
  readonly level: number;
  readonly title: string;
  readonly pageIndex: number;
  readonly pageNumber: number;
  readonly bookmark?: string | null;
}

/** One resolved `PAGEREF` target returned by `POST /text-fields/refresh` (`WD-09b-1`). */
export interface TextDocServerPageRefEntry {
  readonly bookmark: string;
  readonly pageIndex: number;
  readonly pageNumber: number;
  readonly formattedPage?: string | null;
}

/** Body block span for an imported simple TOC (`TOCHeading` + contiguous `TOC*`). */
export interface TextDocServerTocSpan {
  readonly startBlock: number;
  readonly endBlock: number;
  readonly inSdt: boolean;
}

/** Server response from `POST /api/workspaces/{ws}/docs/{docId}/text-fields/refresh`. */
export interface TextDocFieldRefreshResponse {
  readonly tocEntries: readonly TextDocServerTocEntry[];
  readonly pageRefs: readonly TextDocServerPageRefEntry[];
  readonly pageCount: number;
  readonly tocSpan?: TextDocServerTocSpan | null;
}

export class TextDocFieldRefreshHttpError extends Error {
  readonly status: number;
  readonly code?: string;
  constructor(status: number, message: string, code?: string) {
    super(message);
    this.name = "TextDocFieldRefreshHttpError";
    this.status = status;
    this.code = code;
  }
}

/**
 * Compute authoritative TOC entries, `PAGEREF` page numbers, and total page
 * count via server `wordcraft-layout` (`WD-09b-1` / `WD-09b-2`).
 */
export async function refreshTextDocFields(
  workspaceId: string,
  docId: string,
  options: {
    readonly markupMode?: TextDocMarkupViewMode;
    readonly showComments?: boolean;
    readonly signal?: AbortSignal;
  } = {},
): Promise<TextDocFieldRefreshResponse> {
  const params = new URLSearchParams();
  if (options.markupMode) {
    params.set("markup_mode", options.markupMode);
  }
  if (options.showComments) {
    params.set("show_comments", "true");
  }
  const qs = params.toString();
  const url = `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}/text-fields/refresh${qs ? `?${qs}` : ""}`;
  const resp = await fetch(url, {
    method: "POST",
    credentials: "include",
    signal: options.signal,
  });
  if (!resp.ok) {
    let code: string | undefined;
    let message = `Text document field refresh failed (HTTP ${resp.status})`;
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
    throw new TextDocFieldRefreshHttpError(resp.status, message, code);
  }
  return (await resp.json()) as TextDocFieldRefreshResponse;
}

/** Verify an enforcement password (or unlock an unprotected `w:documentProtection` lock) in place. */
export async function unlockTextDocProtection(
  server: Pick<Server, "gql">,
  input: UnlockTextDocProtectionInput,
  signal?: AbortSignal,
): Promise<TextDocUnlockResult> {
  const { unlockTextDocProtection: result } = await server.gql({
    query: unlockTextDocProtectionMutation,
    variables: { input },
    context: signal ? { signal } : undefined,
  });
  signal?.throwIfAborted();
  return result;
}
