// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test, vi } from "vitest";

import {
  buildFolderSelectOptions,
  fetchOkfBundleExportPreview,
  OKF_BUNDLE_ROOT_VALUE,
  OkfBundleExportPreviewError,
  parseOkfImportTargetPlan,
} from "./okf-bundle-client";
import {
  formatOkfValidationFindingMessage,
  formatReadableByteSize,
} from "./okf-bundle-summary";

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
    expect(
      (init as RequestInit & { throwOnHttpError?: boolean }).throwOnHttpError,
    ).toBe(false);
    expect(preview.externalLinkCount).toBe(1);
    expect(preview.documentCount).toBe(3);
  });

  test("throws typed OkfBundleExportPreviewError preserving status for empty-body and JSON errors", async () => {
    const emptyConflictFetch = vi.fn(
      async () => new Response("", { status: 409 }),
    );
    await expect(
      fetchOkfBundleExportPreview(
        { fetch: emptyConflictFetch as unknown as typeof fetch },
        "ws-1",
        { includeLog: true, includeLifecycleFallback: true },
      ),
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof OkfBundleExportPreviewError &&
        err.status === 409 &&
        err.detail === undefined,
    );

    const jsonErrorFetch = vi.fn(
      async () =>
        new Response(JSON.stringify({ message: "Missing overview" }), {
          status: 400,
          headers: { "content-type": "application/json" },
        }),
    );
    await expect(
      fetchOkfBundleExportPreview(
        { fetch: jsonErrorFetch as unknown as typeof fetch },
        "ws-1",
        { includeLog: false, includeLifecycleFallback: true },
      ),
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof OkfBundleExportPreviewError &&
        err.status === 400 &&
        err.detail === "Missing overview",
    );
  });

  test("formats byte sizes with readable unit spacing", () => {
    expect(formatReadableByteSize(0)).toBe("0 B");
    expect(formatReadableByteSize(442)).toBe("442 B");
    expect(formatReadableByteSize(1536)).toMatch(/^1\.5 KB$/i);
  });

  test("localizes OKF v0.3 validator findings while preserving dynamic details and falling back on unknown codes", () => {
    const t = new Proxy(
      { language: "de" },
      {
        get: (target, prop) =>
          prop in target
            ? (target as Record<PropertyKey, unknown>)[prop]
            : (params?: Record<string, string>) =>
                params
                  ? `${String(prop)}:${JSON.stringify(params)}`
                  : String(prop),
      },
    ) as unknown as Parameters<typeof formatOkfValidationFindingMessage>[0];

    expect(
      formatOkfValidationFindingMessage(t, {
        code: "I205",
        path: "index.md",
        message: "root index.md omits optional `license` field",
      }),
    ).toBe("com.myoxus.okf-bundle.finding.i205-license");
    expect(
      formatOkfValidationFindingMessage(t, {
        code: "I205",
        path: "log.md",
        message: "bundle does not include an optional log.md change log",
      }),
    ).toBe("com.myoxus.okf-bundle.finding.i205-log");
    expect(
      formatOkfValidationFindingMessage(t, {
        code: "W109",
        path: "guide.md",
        message: "broken relative link target `missing.md`",
      }),
    ).toBe('com.myoxus.okf-bundle.finding.w109:{"target":"missing.md"}');
    expect(
      formatOkfValidationFindingMessage(t, {
        code: "W110",
        path: "guide.md",
        message:
          "OKF path field `superseded_by` references missing bundle path `old.md`",
      }),
    ).toBe(
      'com.myoxus.okf-bundle.finding.w110:{"field":"superseded_by","target":"old.md"}',
    );
    expect(
      formatOkfValidationFindingMessage(t, {
        code: "W113",
        path: "guide.md",
        message:
          "unknown frontmatter key `foo`; vendor extensions must use an `x-` prefix",
      }),
    ).toBe('com.myoxus.okf-bundle.finding.w113:{"key":"foo"}');
    expect(
      formatOkfValidationFindingMessage(t, {
        code: "E999",
        path: "future.md",
        message: "Future spec rule",
      }),
    ).toBe("Future spec rule");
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
