// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  deliverExportBlob,
  fetchExportBlob,
  type FileDeliveryOutcome,
} from "@myoxus/core/modules/file-export/deliver-file";
import type { FetchService } from "@myoxus/core/modules/server";

/**
 * Sentinel `<Select>` value representing the entire workspace root scope when
 * no specific Organizer folder is selected.
 */
export const OKF_BUNDLE_ROOT_VALUE = "__workspace_root__";

/** Single OKF v0.3 conformance finding projected by `myoxus_okf::validate_bundle`. */
export type OkfBundleValidationFinding = {
  code: string;
  severity: "error" | "warning" | "info" | string;
  path: string;
  line?: number | null;
  message: string;
};

/** Aggregated OKF v0.3 validation counts and finding entries. */
export type OkfBundleValidationSummary = {
  errorCount: number;
  warningCount: number;
  infoCount: number;
  findings: OkfBundleValidationFinding[];
};

/** Response contract of `POST /api/workspaces/{workspaceId}/export/okf-bundle/preview`. */
export type OkfBundleExportPreview = {
  workspaceId: string;
  scopeTitle: string;
  filename: string;
  documentCount: number;
  overviewCount: number;
  folderCount: number;
  assetCount: number;
  externalLinkCount: number;
  includeLog: boolean;
  includeLifecycleFallback: boolean;
  estimatedUncompressedBytes: number;
  validation: OkfBundleValidationSummary;
};

/** Request options shared by OKF bundle export preview and archive download. */
export type OkfBundleExportOptions = {
  folderId?: string | null;
  includeLog: boolean;
  includeLifecycleFallback: boolean;
  license?: string | null;
};

/** Typed projection of `WorkspaceImportPreview.targetPlan.okf`. */
export type OkfImportTargetPlan = {
  bundleTitle?: string;
  targetMode?: string;
  targetFolderId?: string | null;
  placementMode?: string;
  targetOverviewPreservedExisting?: boolean;
  conceptCount?: number;
  overviewCount?: number;
  skippedLogCount?: number;
  folderCount?: number;
  validation?: {
    errorCount?: number;
    warningCount?: number;
    infoCount?: number;
    findings?: OkfBundleValidationFinding[];
  };
};

/** Minimal Organizer folder row projection needed to build breadcrumb options. */
export type OrganizerFolderRowLike = {
  id: string;
  parentId: string | null;
  type: string;
  data: string;
};

/**
 * Structured HTTP error thrown by `fetchOkfBundleExportPreview`.
 *
 * The server handler (`workspace_export.rs`) returns bare HTTP status codes
 * without response bodies for authorization (`401`/`403`), missing scopes
 * (`404`), missing exportable content (`409`), size limits (`413`), and
 * concurrency saturation (`429`). Carrying `status` separately lets the modal
 * map empty-body responses to localized user copy instead of exposing raw
 * English fallback strings.
 */
export class OkfBundleExportPreviewError extends Error {
  constructor(
    readonly status: number,
    readonly detail?: string,
  ) {
    super(detail || `HTTP ${status}`);
    this.name = "OkfBundleExportPreviewError";
  }
}

/**
 * Builds deterministic, breadcrumb-labeled `<Select>` options for every real
 * Organizer folder in the workspace, prefixed with a workspace-root option.
 * Guards against parent cycles so malformed folder graphs terminate cleanly.
 */
export function buildFolderSelectOptions(
  rows: readonly OrganizerFolderRowLike[],
  rootLabel: string,
): Array<{ value: string; label: string }> {
  const folderMap = new Map<string, OrganizerFolderRowLike>();
  for (const row of rows) {
    if (row.type === "folder") {
      folderMap.set(row.id, row);
    }
  }
  const folderOptions: Array<{ value: string; label: string }> = [];
  for (const row of folderMap.values()) {
    const segments: string[] = [];
    const visited = new Set<string>();
    let current: OrganizerFolderRowLike | undefined = row;
    while (current && !visited.has(current.id)) {
      visited.add(current.id);
      const label = current.data.trim() || current.id;
      segments.unshift(label);
      current = current.parentId ? folderMap.get(current.parentId) : undefined;
    }
    folderOptions.push({
      value: row.id,
      label: segments.join(" / "),
    });
  }
  folderOptions.sort((left, right) =>
    left.label.localeCompare(right.label, undefined, { sensitivity: "base" }),
  );
  return [{ value: OKF_BUNDLE_ROOT_VALUE, label: rootLabel }, ...folderOptions];
}

function buildExportRequestBody(options: OkfBundleExportOptions): string {
  const trimmedLicense = options.license?.trim();
  return JSON.stringify({
    folderId: options.folderId || undefined,
    includeLog: options.includeLog,
    includeLifecycleFallback: options.includeLifecycleFallback,
    license: trimmedLicense ? trimmedLicense : undefined,
  });
}

function filenameFromContentDisposition(
  header: string | null,
  fallback: string,
): string {
  if (!header) return fallback;
  const match = /filename="([^"]+)"/i.exec(header);
  return match?.[1]?.trim() || fallback;
}

/**
 * Requests an authorized OKF v0.3 bundle export preview (zero blob downloads)
 * from `POST /api/workspaces/{workspaceId}/export/okf-bundle/preview`.
 *
 * Passes `throwOnHttpError: false` so bare-status server errors are converted
 * into `OkfBundleExportPreviewError` rather than `FetchService`'s default
 * `UserFriendlyError` wrapper, which can produce an empty message on empty-body
 * responses.
 */
export async function fetchOkfBundleExportPreview(
  fetchService: Pick<FetchService, "fetch">,
  workspaceId: string,
  options: OkfBundleExportOptions,
  signal?: AbortSignal,
): Promise<OkfBundleExportPreview> {
  const url = `/api/workspaces/${encodeURIComponent(workspaceId)}/export/okf-bundle/preview`;
  const response = await fetchService.fetch(url, {
    method: "POST",
    credentials: "include",
    headers: { "content-type": "application/json" },
    body: buildExportRequestBody(options),
    signal,
    throwOnHttpError: false,
  });
  if (!response.ok) {
    let detail = "";
    try {
      const contentType = response.headers.get("content-type") ?? "";
      if (contentType.includes("application/json")) {
        const body = (await response.json()) as {
          message?: unknown;
          error?: unknown;
        };
        if (typeof body.message === "string" && body.message.trim()) {
          detail = body.message.trim();
        } else if (typeof body.error === "string" && body.error.trim()) {
          detail = body.error.trim();
        }
      } else {
        const text = (await response.text()).trim();
        if (text && !text.startsWith("<")) {
          detail = text;
        }
      }
    } catch {
      // Fall back to status-based localized messaging in the modal.
    }
    throw new OkfBundleExportPreviewError(response.status, detail || undefined);
  }
  return (await response.json()) as OkfBundleExportPreview;
}

/**
 * Downloads an OKF v0.3 `.okf.zip` archive from
 * `POST /api/workspaces/{workspaceId}/export/okf-bundle` and saves it via the
 * shared browser/Electron delivery boundary (`deliverExportBlob`).
 */
export async function downloadOkfBundleExport(
  fetchService: Pick<FetchService, "fetch">,
  workspaceId: string,
  options: OkfBundleExportOptions,
  fallbackFilename: string,
  signal?: AbortSignal,
): Promise<FileDeliveryOutcome> {
  const url = `/api/workspaces/${encodeURIComponent(workspaceId)}/export/okf-bundle`;
  const { response, blob } = await fetchExportBlob(fetchService, url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: buildExportRequestBody(options),
    signal,
    throwOnHttpError: false,
  });
  const filename = filenameFromContentDisposition(
    response.headers.get("content-disposition"),
    fallbackFilename,
  );
  return deliverExportBlob(blob, filename, "zip");
}

/** Extracts the typed `preview.targetPlan.okf` summary if present. */
export function parseOkfImportTargetPlan(
  raw: unknown,
): OkfImportTargetPlan | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return null;
  }
  return raw as OkfImportTargetPlan;
}
