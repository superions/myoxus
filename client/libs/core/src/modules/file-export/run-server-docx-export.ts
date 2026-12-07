// SPDX-License-Identifier: AGPL-3.0-or-later
import type { Store } from "@virgultum/editor/store";
import type { Workspace } from "../workspace";
import type { FetchService } from "../server";
import type { ConversionWarning } from "../doc/services/docs";
import {
  deliverExportBlob,
  ExportDownloadError,
  fetchExportBlob,
  NativeFileExportUnavailable,
  type FileDeliveryOutcome,
} from "./deliver-file";
import { waitForServerDocumentSync } from "./source-sync";

export type OfficeExportFormat = "docx" | "odt";
export type DocxExportPhase = "sync" | "prepare" | "save";
export type DocxExportFailure =
  | "unavailable"
  | "mode"
  | "permission"
  | "sync"
  | "connection"
  | "conversion"
  | "empty"
  | "size"
  | "save"
  | "update";
export class DocxExportError extends Error {
  constructor(
    readonly reason: DocxExportFailure,
    format: OfficeExportFormat = "docx",
  ) {
    super(
      format === "odt" ? "OpenDocument export failed" : "Word export failed",
    );
  }
}
export type DocxExportOptions = {
  page: Store;
  workspace: Workspace;
  pageMode: "page" | "edgeless";
  fetchService?: Pick<FetchService, "fetch">;
};
export type OfficeExportOptions = DocxExportOptions & {
  format: OfficeExportFormat;
};
export type DocxExportResult = {
  filename: string;
  warnings: ConversionWarning[];
  outcome: FileDeliveryOutcome;
};

function warningsFromHeader(
  value: string | null,
  format: OfficeExportFormat,
): ConversionWarning[] {
  if (value === null) throw new DocxExportError("conversion", format);
  try {
    const data: unknown = JSON.parse(value);
    if (
      !Array.isArray(data) ||
      !data.every(
        (warning) =>
          warning &&
          typeof warning === "object" &&
          typeof warning.code === "string" &&
          Number.isSafeInteger(warning.count) &&
          warning.count > 0,
      )
    ) {
      throw new Error("Invalid conversion diagnostics");
    }
    return data;
  } catch {
    throw new DocxExportError("conversion", format);
  }
}

function filenameFromHeader(
  header: string | null,
  title: string,
  format: OfficeExportFormat,
) {
  const encoded = header?.match(/filename\*=UTF-8''([^;]+)/i)?.[1];
  let source = title;
  if (encoded) {
    try {
      source = decodeURIComponent(encoded);
    } catch {
      throw new DocxExportError("conversion", format);
    }
  }
  const suffix = format === "odt" ? /\.odt$/i : /\.docx$/i;
  source = source
    .replace(suffix, "")
    .replace(/[\p{Cc}/\\?%*:|"<>]/gu, "-")
    .replace(/[. ]+$/g, "");
  let stem = "";
  for (const character of source) {
    if (new TextEncoder().encode(stem + character).length > 240) break;
    stem += character;
  }
  return `${stem || "export"}.${format}`;
}

/** Read-only delivery of one server Office snapshot (`.docx` or `.odt`). No
 * PDF assignment, version capture, export job, local document or automatic
 * retry is created here. */
export async function runServerOfficeExport(
  { format, page, workspace, pageMode, fetchService }: OfficeExportOptions,
  progress: (phase: DocxExportPhase) => void,
): Promise<DocxExportResult> {
  if (pageMode !== "page") throw new DocxExportError("mode", format);
  if (workspace.flavour === "local" || !fetchService || !navigator.onLine)
    throw new DocxExportError("unavailable", format);
  progress("sync");
  if (!(await waitForServerDocumentSync(page, workspace)))
    throw new DocxExportError("sync", format);
  progress("prepare");
  let download;
  try {
    download = await fetchExportBlob(
      fetchService,
      `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/${encodeURIComponent(page.id)}/export/${format}`,
      { method: "POST", timeout: 130_000, throwOnHttpError: false },
    );
  } catch (cause) {
    if (cause instanceof ExportDownloadError) {
      if ([401, 403, 404].includes(cause.status))
        throw new DocxExportError("permission", format);
      if (cause.status === 413) throw new DocxExportError("size", format);
      if (cause.code === "empty_docx")
        throw new DocxExportError("empty", format);
      if (cause.code === "unsupported_mode")
        throw new DocxExportError("mode", format);
      if ([429, 502, 503, 504].includes(cause.status))
        throw new DocxExportError("connection", format);
      throw new DocxExportError("conversion", format);
    }
    throw new DocxExportError("connection", format);
  }
  const warnings = warningsFromHeader(
    download.response.headers.get("x-myoxus-conversion-warnings"),
    format,
  );
  const filename = filenameFromHeader(
    download.response.headers.get("content-disposition"),
    page.meta?.title ?? "export",
    format,
  );
  let saving = false;
  try {
    const outcome = await deliverExportBlob(
      download.blob,
      filename,
      format,
      () => {
        saving = true;
        progress("save");
      },
    );
    return { filename, warnings, outcome };
  } catch (cause) {
    if (cause instanceof NativeFileExportUnavailable)
      throw new DocxExportError("update", format);
    throw new DocxExportError(saving ? "save" : "conversion", format);
  }
}

/** Convenience wrapper preserving existing DOCX export callers. */
export function runServerDocxExport(
  options: DocxExportOptions,
  progress: (phase: DocxExportPhase) => void,
): Promise<DocxExportResult> {
  return runServerOfficeExport({ ...options, format: "docx" }, progress);
}
