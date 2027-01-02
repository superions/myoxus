// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type ExportFileFormat,
  safeExportFilename,
} from "@myoxus/desktop-api-contract";

import {
  DOCM_MIME,
  DOCX_MIME,
  DOTM_MIME,
  DOTX_MIME,
  deliverExportBlob,
  ExportDownloadError,
  type FileDeliveryOutcome,
  NativeFileExportUnavailable,
} from "../file-export/deliver-file";
import type { FetchService } from "../server";
import {
  packageFlavorToExtension,
  type TextDocFlavorExtension,
  type TextDocMarkupViewMode,
} from "./api";
import type { TextDocPreviewTransport } from "./preview-transport";

export class TextDocSaveError extends Error {
  constructor(message = "Could not save exported Text document") {
    super(message);
    this.name = "TextDocSaveError";
  }
}

export class TextDocExportError extends ExportDownloadError {
  constructor(
    status: number,
    code?: string,
    readonly missingRequiredMetadataFields?: readonly string[],
  ) {
    super(status, code);
    this.name = "TextDocExportError";
  }
}

export type TextDocExportSource =
  | {
      readonly kind: "package";
      readonly selection: "current" | "original";
      readonly discardMailMerge?: boolean;
      readonly fallbackTitle?: string;
    }
  | {
      readonly kind: "package";
      readonly selection: "history";
      readonly historyId: number;
      readonly discardMailMerge?: boolean;
      readonly fallbackTitle?: string;
    }
  | {
      readonly kind: "pdf";
      readonly markupMode: TextDocMarkupViewMode;
      readonly showComments: boolean;
      readonly fallbackTitle?: string;
    };

export interface TextDocExportResult {
  readonly outcome: FileDeliveryOutcome;
  readonly filename: string;
  readonly format: TextDocFlavorExtension | "pdf";
}

const FLAVOR_TO_MIME: Readonly<Record<TextDocFlavorExtension, string>> = {
  docx: DOCX_MIME,
  docm: DOCM_MIME,
  dotx: DOTX_MIME,
  dotm: DOTM_MIME,
};

const MIME_TO_FLAVOR: Readonly<Record<string, TextDocFlavorExtension>> = {
  [DOCX_MIME.toLowerCase()]: "docx",
  [DOCM_MIME.toLowerCase()]: "docm",
  [DOTX_MIME.toLowerCase()]: "dotx",
  [DOTM_MIME.toLowerCase()]: "dotm",
};

function decodeContentDispositionFilename(
  header: string | null,
): string | null {
  if (!header) return null;
  const rfc5987 = header.match(/filename\*\s*=\s*UTF-8''([^;]+)/i)?.[1];
  if (rfc5987) {
    try {
      return decodeURIComponent(rfc5987.trim());
    } catch {
      // Fall through to quoted fallback.
    }
  }
  const quoted = header.match(/filename\s*=\s*"([^"]+)"/i)?.[1];
  return quoted ? quoted.trim() : null;
}

async function parseExportError(
  response: Response,
): Promise<TextDocExportError> {
  let code: string | undefined;
  let missingFields: string[] | undefined;
  if (response.headers?.get("content-type")?.includes("application/json")) {
    try {
      const payload: unknown = await response.json();
      if (payload && typeof payload === "object") {
        const record = payload as Record<string, unknown>;
        if (typeof record.code === "string" && record.code) {
          code = record.code;
        }
        if (Array.isArray(record.missingRequiredMetadataFields)) {
          missingFields = record.missingRequiredMetadataFields.filter(
            (field): field is string => typeof field === "string",
          );
        }
      }
    } catch {
      // HTTP status remains authoritative if error payload is not valid JSON.
    }
  }
  return new TextDocExportError(response.status, code, missingFields);
}

function resolvePackageFormat(
  response: Response,
  blob: Blob,
): TextDocFlavorExtension {
  const headerFlavor = response.headers.get("x-myoxus-text-doc-flavor");
  if (headerFlavor !== null) {
    const parsed = packageFlavorToExtension(headerFlavor);
    if (!parsed) {
      throw new TextDocExportError(502, "invalid_text_doc_flavor");
    }
    return parsed;
  }
  const mime = (blob.type || response.headers.get("content-type") || "")
    .split(";", 1)[0]
    .trim()
    .toLowerCase();
  const byMime = MIME_TO_FLAVOR[mime];
  if (byMime) return byMime;
  throw new TextDocExportError(502, "invalid_text_doc_flavor");
}

async function assertValidPdfBlob(
  response: Response,
  blob: Blob,
): Promise<void> {
  const mime = (blob.type || response.headers.get("content-type") || "")
    .split(";", 1)[0]
    .trim()
    .toLowerCase();
  if (mime !== "application/pdf") {
    throw new TextDocExportError(502, "invalid_pdf_mime");
  }
  const head = new Uint8Array(await blob.slice(0, 5).arrayBuffer());
  if (
    head.length !== 5 ||
    head[0] !== 0x25 || // %
    head[1] !== 0x50 || // P
    head[2] !== 0x44 || // D
    head[3] !== 0x46 || // F
    head[4] !== 0x2d // -
  ) {
    throw new TextDocExportError(502, "invalid_pdf_signature");
  }
}

async function deliverTextDocExport(
  blob: Blob,
  filename: string,
  format: ExportFileFormat,
  signal?: AbortSignal,
): Promise<FileDeliveryOutcome> {
  let saving = false;
  try {
    return await deliverExportBlob(
      blob,
      filename,
      format,
      () => {
        saving = true;
      },
      signal,
    );
  } catch (error) {
    if (
      error instanceof NativeFileExportUnavailable ||
      (error instanceof Error &&
        error.message.includes("Unsupported file export format"))
    ) {
      throw new NativeFileExportUnavailable();
    }
    if (saving) {
      throw new TextDocSaveError();
    }
    throw error;
  }
}

/**
 * Download an authenticated `TextDocument` package (`.docx`/`.docm`/`.dotx`/`.dotm`)
 * or audited native Myoxus PDF via `WD-04b`'s server export routes.
 */
export async function runServerTextDocExport(
  fetchService: Pick<FetchService, "fetch">,
  workspaceId: string,
  docId: string,
  source: TextDocExportSource,
  signal?: AbortSignal,
): Promise<TextDocExportResult> {
  const basePath = `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}`;

  if (source.kind === "pdf") {
    const params = new URLSearchParams({
      markupMode: source.markupMode,
      showComments: source.showComments ? "true" : "false",
    });
    const response = await fetchService.fetch(
      `${basePath}/export/text-pdf?${params.toString()}`,
      {
        method: "GET",
        credentials: "include",
        throwOnHttpError: false,
        timeout: 125_000,
        ...(signal ? { signal } : {}),
      },
    );
    if (!response.ok) {
      throw await parseExportError(response);
    }
    const blob = await response.blob();
    await assertValidPdfBlob(response, blob);
    const serverName = decodeContentDispositionFilename(
      response.headers.get("content-disposition"),
    );
    const filename = safeExportFilename(
      serverName ?? source.fallbackTitle ?? "Document.pdf",
      "pdf",
    );
    const outcome = await deliverTextDocExport(blob, filename, "pdf", signal);
    return { outcome, filename, format: "pdf" };
  }

  const params = new URLSearchParams({ selection: source.selection });
  if (source.selection === "history") {
    params.set("historyId", String(source.historyId));
  }
  if (source.discardMailMerge) {
    params.set("discardMailMerge", "true");
  }
  const response = await fetchService.fetch(
    `${basePath}/export/text-doc?${params.toString()}`,
    {
      method: "GET",
      credentials: "include",
      throwOnHttpError: false,
      timeout: 125_000,
      ...(signal ? { signal } : {}),
    },
  );
  if (!response.ok) {
    throw await parseExportError(response);
  }
  const blob = await response.blob();
  const format = resolvePackageFormat(response, blob);
  const typedBlob = blob.type
    ? blob
    : new Blob([blob], { type: FLAVOR_TO_MIME[format] });
  const serverName = decodeContentDispositionFilename(
    response.headers.get("content-disposition"),
  );
  const prefix =
    source.selection === "history"
      ? `v${source.historyId} - `
      : source.selection === "original"
        ? "Original - "
        : "";
  const filename = safeExportFilename(
    prefix + (serverName ?? source.fallbackTitle ?? `Document.${format}`),
    format,
  );
  const outcome = await deliverTextDocExport(
    typedBlob,
    filename,
    format,
    signal,
  );
  return { outcome, filename, format };
}

/**
 * Download the anonymous Public Share PDF via a `TextDocPreviewTransport`.
 * Never exposes `.docx` packages or private comment/revision overlays.
 */
export async function runPublicTextDocPdfExport(
  transport: TextDocPreviewTransport,
  fallbackTitle?: string,
  signal?: AbortSignal,
): Promise<TextDocExportResult> {
  const { response, blob } = await transport.downloadPdf({
    markupMode: "no_markup",
    showComments: false,
    signal,
  });
  await assertValidPdfBlob(response, blob);
  const serverName = decodeContentDispositionFilename(
    response.headers.get("content-disposition"),
  );
  const filename = safeExportFilename(
    serverName ?? fallbackTitle ?? "Document.pdf",
    "pdf",
  );
  const outcome = await deliverTextDocExport(blob, filename, "pdf", signal);
  return { outcome, filename, format: "pdf" };
}
