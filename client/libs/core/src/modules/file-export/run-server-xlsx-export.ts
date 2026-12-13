// SPDX-License-Identifier: AGPL-3.0-or-later
import { safeExportFilename } from "@myoxus/desktop-api-contract";
import type { FetchService } from "../server";
import {
  deliverExportBlob,
  ExportDownloadError,
  fetchExportBlob,
  NativeFileExportUnavailable,
} from "./deliver-file";

export type WorkbookDownload =
  | {
      selection: "current";
      revisionId: string;
      acknowledgement?: Promise<string | undefined>;
    }
  | { selection: "original" }
  | { selection: "history"; historyId: string; revisionId: string };

export class WorkbookSaveError extends Error {}

/** A snapshot and the original are immutable. Only the live head needs a
 * compare-and-read guard. The Yjs signal cannot acknowledge workbook edits. */
export async function runServerXlsxExport(
  server: Pick<FetchService, "fetch">,
  workspaceId: string,
  docId: string,
  source: WorkbookDownload,
) {
  const { selection } = source;
  // The intent is captured synchronously in the editor. A rejected or
  // unresolved draft never authorizes a fallback to any other revision.
  const expected =
    source.selection === "current" && source.acknowledgement
      ? await source.acknowledgement
      : source.selection === "original"
        ? undefined
        : source.revisionId;
  if (selection === "current" && !expected)
    return { outcome: "cancelled" as const, filename: "" };
  const { response, blob } = await fetchExportBlob(
    server,
    `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}/export/xlsx`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        selection,
        expectedHead: selection === "current" ? expected : undefined,
        historyId: selection === "history" ? source.historyId : undefined,
      }),
      throwOnHttpError: false,
      timeout: 60_000,
    },
  );
  const revision = response.headers.get("x-myoxus-workbook-revision");
  // Cross-origin servers may expose only the standard attachment headers.
  // The server still enforces the selection and expected head in the request.
  if (!revision && response.type !== "cors") throw new ExportDownloadError(502);
  if (revision && selection !== "original" && revision !== expected)
    throw new ExportDownloadError(409, "head_changed");
  const encoded = response.headers
    .get("content-disposition")
    ?.match(/filename\*=UTF-8''([^;]+)/i)?.[1];
  const prefix =
    selection === "history"
      ? `v${source.historyId} - `
      : selection === "original"
        ? "Original - "
        : "";
  const filename = safeExportFilename(
    prefix + (encoded ? decodeURIComponent(encoded) : "Workbook.xlsx"),
    "xlsx",
  );
  let saving = false;
  try {
    const outcome = await deliverExportBlob(blob, filename, "xlsx", () => {
      saving = true;
    });
    return { outcome, filename };
  } catch (error) {
    if (
      error instanceof NativeFileExportUnavailable ||
      (error instanceof Error &&
        error.message.includes("Unsupported file export format"))
    )
      throw new NativeFileExportUnavailable();
    if (saving) throw new WorkbookSaveError();
    throw error;
  }
}
