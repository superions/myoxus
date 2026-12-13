// SPDX-License-Identifier: AGPL-3.0-or-later
import type { Cell, Sheet, WorkbookHost } from "@virgultum/content/workbook";
import type { FetchService } from "../server/services/fetch";
import type { WorkbookAttachment } from "./import";

export function isWorkbookFile({
  name,
  type,
}: {
  name?: string | null;
  type?: string | null;
}) {
  const filename = name?.trim() ?? "";
  const mime = type?.split(";")[0]?.trim().toLowerCase();
  return (
    /.+\.xlsx$/i.test(filename) ||
    (!filename.includes(".") &&
      mime ===
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
  );
}

interface Snapshot {
  sheets: {
    name: string;
    cells: {
      row: number;
      column: number;
      text: string;
      thumbnailWebp: string | null;
    }[];
  }[];
  truncated: boolean;
  limitations: string[];
}

/** One authorized display snapshot per mount. Preview coordinates are local
 * to this immutable blob, never usable as document or sheet identities. */
export async function readWorkbookPreview(
  transport: FetchService,
  workspaceId: string,
  source: WorkbookAttachment,
  signal: AbortSignal,
) {
  const response = await transport.fetch(
    `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/xlsx-preview`,
    {
      method: "POST",
      credentials: "include",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ blobKey: source.blobKey, filename: source.name }),
      signal,
      timeout: 45000,
    },
  );
  const data: Snapshot = await response.json();
  signal.throwIfAborted();
  const revisionId = source.blobKey;
  // The server exposes up to four visible A1:J20 windows. Only formatted
  // text and regenerated thumbnails are available, never formulas or raw types.
  const sheets: Sheet[] = data.sheets.map(({ name }, index) => ({
    id: String(index),
    name,
    active: index === 0,
    visibility: "VISIBLE",
    rowCount: 20,
    columnCount: 10,
    defaultRowHeight: 26,
    defaultColumnWidth: 126,
    frozenRows: 0,
    frozenColumns: 0,
    gridlines: true,
    protected: true,
    objectCount: 0,
  }));
  const host: WorkbookHost = {
    async info() {
      return {
        revisionId,
        headId: revisionId,
        sheets,
        preview: true,
        actions: ["INSPECT"],
        calculation: "IMPORTED",
        signed: data.limitations.includes("signed_read_only"),
        unsupportedFeatures: data.limitations.length > 0 || data.truncated,
      };
    },
    async range({ sheetId, row, column }, rows, columns, signal) {
      signal.throwIfAborted();
      const cells = data.sheets[Number(sheetId)].cells
        .filter(
          (c) =>
            c.row >= row &&
            c.row < row + rows &&
            c.column >= column &&
            c.column < column + columns,
        )
        .map<Cell>((c) => ({
          row: c.row,
          column: c.column,
          display: c.text,
          styleId: 0,
          hasFormula: false,
          spill: false,
          preservedOnly: false,
          result: "IMPORTED",
          kind: "TEXT",
          text: c.text,
          number: null,
          boolean: null,
          error: null,
          thumbnailWebp: c.thumbnailWebp ?? undefined,
        }));
      return {
        sheetId,
        revisionId,
        cells,
        rows: [],
        columns: [],
        styles: [],
        merges: [],
        objects: [],
      };
    },
  };
  return { host, empty: !sheets.length, truncated: data.truncated };
}
