// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Store } from "@virgultum/editor/store";
import type { ConversionWarning } from "../doc/services/docs";
import type { FetchService } from "../server";
import type { Workspace } from "../workspace";
import {
  deliverExportBlob,
  ExportDownloadError,
  fetchExportBlob,
  NativeFileExportUnavailable,
  type FileDeliveryOutcome,
} from "./deliver-file";
import { waitForServerDocumentSync } from "./source-sync";

export type PptxExportPhase = "sync" | "prepare" | "save";
export type PptxExportFailure =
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

export class PptxExportError extends Error {
  constructor(readonly reason: PptxExportFailure) {
    super("PowerPoint export failed");
  }
}

export type PptxExportOptions = {
  page: Store;
  workspace: Workspace;
  pageMode: "page" | "edgeless";
  fetchService?: Pick<FetchService, "fetch">;
  templateId?: string;
  templateRevisionId?: string;
};

export type PptxExportResult = {
  filename: string;
  warnings: ConversionWarning[];
  outcome: FileDeliveryOutcome;
};

function warningsFromHeader(value: string | null): ConversionWarning[] {
  if (value === null) throw new PptxExportError("conversion");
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
    throw new PptxExportError("conversion");
  }
}

function filenameFromHeader(header: string | null, title: string) {
  const encoded = header?.match(/filename\*=UTF-8''([^;]+)/i)?.[1];
  let source = title;
  if (encoded) {
    try {
      source = decodeURIComponent(encoded);
    } catch {
      throw new PptxExportError("conversion");
    }
  }
  source = source
    .replace(/\.(pptx|potx)$/i, "")
    .replace(/[\p{Cc}/\\?%*:|"<>]/gu, "-")
    .replace(/[. ]+$/g, "");
  let stem = "";
  for (const character of source) {
    if (new TextEncoder().encode(stem + character).length > 240) break;
    stem += character;
  }
  return `${stem || "presentation"}.pptx`;
}

/** Returns whether an editor store currently contains at least one Edgeless slide frame. */
export function hasEdgelessFrames(page: Store | null | undefined): boolean {
  if (!page || typeof page.getBlocksByFlavour !== "function") return false;
  return page.getBlocksByFlavour("myoxus:frame").length > 0;
}

/** Reads the bound presentation template identifier from the surface `presentationDeckMeta`, if present. */
export function readBoundPresentationTemplateId(
  page: Store | null | undefined,
): string | undefined {
  if (!page || typeof page.getModelsByFlavour !== "function") return undefined;
  const surface = page.getModelsByFlavour("myoxus:surface")[0] as
    { props?: { presentationDeckMeta?: { templateId?: unknown } } } | undefined;
  const templateId = surface?.props?.presentationDeckMeta?.templateId;
  return typeof templateId === "string" && templateId.trim().length > 0
    ? templateId.trim()
    : undefined;
}

/** Read-only delivery of one server Edgeless presentation snapshot as `.pptx`. */
export async function runServerPptxExport(
  {
    page,
    workspace,
    pageMode,
    fetchService,
    templateId,
    templateRevisionId,
  }: PptxExportOptions,
  progress: (phase: PptxExportPhase) => void,
): Promise<PptxExportResult> {
  if (pageMode !== "edgeless") throw new PptxExportError("mode");
  if (!hasEdgelessFrames(page)) throw new PptxExportError("empty");
  if (workspace.flavour === "local" || !fetchService || !navigator.onLine)
    throw new PptxExportError("unavailable");
  progress("sync");
  if (!(await waitForServerDocumentSync(page, workspace)))
    throw new PptxExportError("sync");
  progress("prepare");

  // Only send templateId/templateRevisionId when explicitly overridden by the caller;
  // otherwise the server resolves any bound presentationDeckMeta.templateId from
  // the synced Yjs snapshot with graceful fallback if retired or unassigned.
  const requestBody: Record<string, string> = {};
  if (templateId?.trim()) requestBody.templateId = templateId.trim();
  if (templateRevisionId?.trim()) {
    requestBody.templateRevisionId = templateRevisionId.trim();
  }
  const hasBody = Object.keys(requestBody).length > 0;

  let download;
  try {
    download = await fetchExportBlob(
      fetchService,
      `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/${encodeURIComponent(page.id)}/export/pptx`,
      {
        method: "POST",
        ...(hasBody
          ? {
              headers: { "content-type": "application/json" },
              body: JSON.stringify(requestBody),
            }
          : {}),
        timeout: 130_000,
        throwOnHttpError: false,
      },
    );
  } catch (cause) {
    if (cause instanceof ExportDownloadError) {
      if ([401, 403, 404].includes(cause.status))
        throw new PptxExportError("permission");
      if (cause.status === 413) throw new PptxExportError("size");
      if (cause.code === "empty_pptx") throw new PptxExportError("empty");
      if ([429, 502, 503, 504].includes(cause.status))
        throw new PptxExportError("connection");
      throw new PptxExportError("conversion");
    }
    throw new PptxExportError("connection");
  }
  const warnings = warningsFromHeader(
    download.response.headers.get("x-myoxus-conversion-warnings"),
  );
  const filename = filenameFromHeader(
    download.response.headers.get("content-disposition"),
    page.meta?.title ?? "presentation",
  );
  let saving = false;
  try {
    const outcome = await deliverExportBlob(
      download.blob,
      filename,
      "pptx",
      () => {
        saving = true;
        progress("save");
      },
    );
    return { filename, warnings, outcome };
  } catch (cause) {
    if (cause instanceof NativeFileExportUnavailable)
      throw new PptxExportError("update");
    throw new PptxExportError(saving ? "save" : "conversion");
  }
}
