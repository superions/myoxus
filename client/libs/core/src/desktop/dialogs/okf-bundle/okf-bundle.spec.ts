// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test, vi } from "vitest";

import {
  buildFolderSelectOptions,
  fetchOkfBundleExportPreview,
  OKF_BUNDLE_ROOT_VALUE,
  parseOkfImportTargetPlan,
} from "./okf-bundle-client";

describe("okf-bundle-client", () => {
  test("builds sorted breadcrumb folder options with cycle safety and root prefix", () => {
    const options = buildFolderSelectOptions(
      [
        { id: "ws-root", parentId: null, type: "workspace", data: "Root" },
        {
          id: "f-ops",
          parentId: "ws-root",
          type: "folder",
          data: "Operations",
        },
        { id: "f-run", parentId: "f-ops", type: "folder", data: "Runbooks" },
        {
          id: "f-arch",
          parentId: "ws-root",
          type: "folder",
          data: "Architecture",
        },
        { id: "link-1", parentId: "f-ops", type: "doc", data: "doc-1" },
        { id: "f-cyc-a", parentId: "f-cyc-b", type: "folder", data: "Cycle A" },
        { id: "f-cyc-b", parentId: "f-cyc-a", type: "folder", data: "Cycle B" },
      ],
      "Entire workspace",
    );

    expect(options[0]).toEqual({
      value: OKF_BUNDLE_ROOT_VALUE,
      label: "Entire workspace",
    });
    expect(options.slice(1).map((item) => [item.value, item.label])).toEqual([
      ["f-arch", "Architecture"],
      ["f-cyc-b", "Cycle A / Cycle B"],
      ["f-cyc-a", "Cycle B / Cycle A"],
      ["f-ops", "Operations"],
      ["f-run", "Operations / Runbooks"],
    ]);
  });

  test("posts JSON export preview options including lifecycle fallback and optional license", async () => {
    const fetchMock = vi.fn(
      async () =>
        new Response(
          JSON.stringify({
            workspaceId: "ws-1",
            scopeTitle: "Operations",
            filename: "operations.okf.zip",
            documentCount: 3,
            overviewCount: 1,
            folderCount: 1,
            assetCount: 2,
            externalLinkCount: 1,
            includeLog: true,
            includeLifecycleFallback: false,
            estimatedUncompressedBytes: 2048,
            validation: {
              errorCount: 0,
              warningCount: 0,
              infoCount: 0,
              findings: [],
            },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    );

    const preview = await fetchOkfBundleExportPreview(
      { fetch: fetchMock as unknown as typeof fetch },
      "ws-1",
      {
        folderId: "f-ops",
        includeLog: true,
        includeLifecycleFallback: false,
        license: "  CC-BY-4.0  ",
      },
    );

    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [
      string,
      RequestInit,
    ];
    expect(url).toBe("/api/workspaces/ws-1/export/okf-bundle/preview");
    expect(init.method).toBe("POST");
    expect(JSON.parse(String(init.body))).toEqual({
      folderId: "f-ops",
      includeLog: true,
      includeLifecycleFallback: false,
      license: "CC-BY-4.0",
    });
    expect(preview.externalLinkCount).toBe(1);
    expect(preview.documentCount).toBe(3);
  });

  test("parses typed OKF target plan objects safely and rejects non-objects", () => {
    expect(parseOkfImportTargetPlan(null)).toBeNull();
    expect(parseOkfImportTargetPlan([])).toBeNull();
    expect(parseOkfImportTargetPlan("invalid")).toBeNull();
    expect(
      parseOkfImportTargetPlan({
        conceptCount: 4,
        overviewCount: 2,
        skippedLogCount: 1,
        targetOverviewPreservedExisting: true,
      }),
    ).toMatchObject({
      conceptCount: 4,
      overviewCount: 2,
      skippedLogCount: 1,
      targetOverviewPreservedExisting: true,
    });
  });
});
