// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  deliverExportBlob,
  fetchExportBlob,
  type FileDeliveryOutcome,
} from "@myoxus/core/modules/file-export/deliver-file";
import type { FetchService } from "@myoxus/core/modules/server";

export const OKF_BUNDLE_ROOT_VALUE = "__workspace_root__";

export type OkfBundleValidationFinding = {
  code: string;
  severity: "error" | "warning" | "info" | string;
  path: string;
  line?: number | null;
  message: string;
};

export type OkfBundleValidationSummary = {
  errorCount: number;
  warningCount: number;
  infoCount: number;
  findings: OkfBundleValidationFinding[];
};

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

export type OkfBundleExportOptions = {
  folderId?: string | null;
  includeLog: boolean;
  includeLifecycleFallback: boolean;
  license?: string | null;
};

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

export type OrganizerFolderRowLike = {
  id: string;
  parentId: string | null;
  type: string;
  data: string;
};

/**
 * Builds deterministic, breadcrumb-labeled `<Select>` options for every real
 * Organizer folder in the workspace, prefixed with a workspace-root option.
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
  });
  if (!response.ok) {
    throw new Error(`OKF bundle preview failed (${response.status})`);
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
