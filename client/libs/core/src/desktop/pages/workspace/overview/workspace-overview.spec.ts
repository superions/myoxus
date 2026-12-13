// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import type { WorkspaceServerService } from "@myoxus/core/modules/server";
import type { Workspace } from "@myoxus/core/modules/workspace";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { createElement, useState, type PropsWithChildren } from "react";
import { SWRConfig } from "swr";
import { afterEach, describe, expect, test, vi } from "vitest";
import { Doc } from "yjs";
import { workspaceOverviewSettingsQuery } from "@myoxus/graphql";

import { useWorkspaceOverviewRead } from "./read";
import {
  readRootOverviewDocId,
  resolveLocalFolderOverview,
  resolveOverviewRouteForDocId,
  writeLocalRootOverviewDocId,
} from "./local-resolver";

afterEach(cleanup);

import {
  countWorkspaceDescriptionCodepoints,
  MAX_WORKSPACE_DESCRIPTION_CODEPOINTS,
  normalizeWorkspaceDescription,
} from "./description";

describe("workspace overview description contract", () => {
  test("normalizes CRLF while preserving markup-looking plain text", () => {
    expect(
      normalizeWorkspaceDescription("First\r\n<script>literal</script>\rLast"),
    ).toBe("First\n<script>literal</script>\rLast");
  });

  test("counts Unicode code points rather than UTF-16 code units", () => {
    const maximum = "😀".repeat(MAX_WORKSPACE_DESCRIPTION_CODEPOINTS);
    expect(countWorkspaceDescriptionCodepoints(maximum)).toBe(2_000);
    expect(countWorkspaceDescriptionCodepoints(`${maximum}😀`)).toBe(2_001);
    expect(maximum.length).toBe(4_000);
  });
});

test("Organizer and metadata changes reset pages after native ACK; late reads cannot replace another folder", async () => {
  const folders = new Doc({ guid: "db$folders" });
  const root = new Doc({ guid: "workspace" });
  let acknowledge: (() => void) | undefined;
  let pendingSync = Promise.resolve();
  const waitForSynced = vi.fn(
    async (_id?: string, _signal?: AbortSignal) => pendingSync,
  );
  let remoteName = "Original";
  let readable = true;
  let finishOldRead: ((value: unknown) => void) | undefined;
  let deferOldRead = false;
  const response = (id: string | null, name: string) => ({
    workspace: { overview: { folder: { id, name } } },
  });
  const overviewGql = vi.fn(
    async ({ variables }: { variables: { folderId: string | null } }) => {
      if (deferOldRead && variables.folderId === "first")
        return new Promise((resolve) => {
          finishOldRead = resolve;
        });
      return readable
        ? response(variables.folderId, remoteName)
        : { workspace: null };
    },
  );
  const gql = vi.fn(
    ({
      query,
      variables,
    }: {
      query: { id: string };
      variables: { folderId: string | null };
    }) =>
      query.id === workspaceOverviewSettingsQuery.id
        ? Promise.resolve({
            workspace: {
              overviewSettings: {
                revision: 0,
                registerPresentation: null,
                folders: [],
              },
            },
          })
        : overviewGql({ variables }),
  );
  const resetPage = vi.fn();
  const server = {
    id: "server",
    baseUrl: "https://example.test",
    gql,
  } as unknown as WorkspaceServerService["server"];
  const workspace = {
    id: "workspace",
    engine: { doc: { waitForSynced } },
    rootYDoc: root,
  } as unknown as Workspace;
  const cache = new Map();
  const { result, rerender, unmount } = renderHook(
    ({ folderId, generation }: { folderId: string; generation: number }) => {
      const [offset, setOffset] = useState(50);
      return useWorkspaceOverviewRead({
        server,
        accountId: "owner",
        workspace,
        folders,
        folderId,
        offset,
        metadataGeneration: generation,
        tagRevision: 0,
        visibilityKey: "authenticated",
        onResetPage: () => {
          resetPage();
          setOffset(0);
        },
      });
    },
    {
      initialProps: { folderId: "first", generation: 0 },
      wrapper: ({ children }: PropsWithChildren) =>
        createElement(
          SWRConfig,
          { value: { provider: () => cache } },
          children,
        ),
    },
  );
  try {
    await waitFor(() =>
      expect(result.current.data?.workspace?.overview.folder?.name).toBe(
        "Original",
      ),
    );
    pendingSync = new Promise((resolve) => {
      acknowledge = resolve;
    });
    act(() => {
      folders.getMap("folder").set("name", "Renamed");
    });
    await waitFor(() =>
      expect(result.current.isLoading || result.current.isValidating).toBe(
        true,
      ),
    );
    // Same-folder background revalidation must retain the confirmed payload so
    // an inline overview editor does not unmount and drop focus while typing.
    expect(result.current.data?.workspace?.overview.folder?.name).toBe(
      "Original",
    );
    expect(overviewGql).toHaveBeenCalledTimes(1);
    expect(waitForSynced).toHaveBeenCalledWith(
      "db$folders",
      expect.any(AbortSignal),
    );
    remoteName = "Renamed";
    deferOldRead = true;
    await act(async () => {
      acknowledge!();
    });
    await waitFor(() => expect(overviewGql).toHaveBeenCalledTimes(2));
    rerender({ folderId: "second", generation: 0 });
    await waitFor(() =>
      expect(result.current.data?.workspace?.overview.folder?.id).toBe(
        "second",
      ),
    );
    await act(async () => {
      finishOldRead!(response("first", "Old response"));
    });
    expect(result.current.data?.workspace?.overview.folder?.id).toBe("second");
    expect(result.current.data?.workspace?.overview.folder?.name).toBe(
      "Renamed",
    );
    expect(resetPage).toHaveBeenCalledTimes(1);
    remoteName = "Current metadata";
    rerender({ folderId: "second", generation: 1 });
    await waitFor(() =>
      expect(result.current.data?.workspace?.overview.folder?.name).toBe(
        "Current metadata",
      ),
    );
    readable = false;
    rerender({ folderId: "second", generation: 2 });
    await waitFor(() => expect(result.current.error).toBeInstanceOf(Error));
    expect(result.current.data?.workspace).toBeNull();
  } finally {
    unmount();
    folders.destroy();
    root.destroy();
  }
});

describe("pure local folder-overview resolver", () => {
  test("resolves workspace-root aliases, ancestor cycle guards, overviewDocId, and content-only documents", () => {
    const rows = [
      {
        id: "extracted-root",
        parentId: null,
        type: "workspace-root",
        data: "Extracted Root",
        index: "a0",
        overviewDocId: null,
      },
      {
        id: "folder-a",
        parentId: "extracted-root",
        type: "folder",
        data: "Engineering",
        index: "a0",
        overviewDocId: "ovw-a",
      },
      {
        id: "folder-b",
        parentId: "folder-a",
        type: "folder",
        data: "Architecture",
        index: "a1",
        overviewDocId: null,
      },
      {
        id: "doc-link-content",
        parentId: "folder-a",
        type: "doc",
        data: "doc-content",
        index: "a2",
      },
      {
        id: "doc-link-overview",
        parentId: "folder-a",
        type: "doc",
        data: "ovw-a",
        index: "a3",
      },
      {
        id: "cycle-1",
        parentId: "cycle-2",
        type: "folder",
        data: "Cycle 1",
        index: "a4",
      },
      {
        id: "cycle-2",
        parentId: "cycle-1",
        type: "folder",
        data: "Cycle 2",
        index: "a5",
      },
    ];
    const docs = [
      { id: "doc-content", title: "Spec", docKind: "content", trash: false },
      {
        id: "ovw-root",
        title: "Root Overview",
        docKind: "overview",
        trash: false,
      },
      {
        id: "ovw-a",
        title: "Engineering Overview",
        docKind: "overview",
        trash: false,
      },
      { id: "doc-template", title: "Tpl", docKind: "template", trash: false },
      { id: "doc-trashed", title: "Deleted", docKind: "content", trash: true },
    ];

    const rootPage = resolveLocalFolderOverview({
      workspaceId: "ws-1",
      folderId: "extracted-root",
      rows,
      rootOverviewDocId: "ovw-root",
      docs,
      canEditOverview: true,
    });
    expect(rootPage).not.toBeNull();
    expect(rootPage!.folder).toBeNull();
    expect(rootPage!.introduction?.resource.id).toBe("ovw-root");
    expect(rootPage!.children.map((c) => c.id)).toEqual(["folder-a"]);
    expect(rootPage!.documents.map((d) => d.resource.id)).toEqual([
      "doc-content",
    ]);

    const folderPage = resolveLocalFolderOverview({
      workspaceId: "ws-1",
      folderId: "folder-a",
      rows,
      rootOverviewDocId: "ovw-root",
      docs,
      canEditOverview: false,
    });
    expect(folderPage).not.toBeNull();
    expect(folderPage!.folder).toEqual({ id: "folder-a", name: "Engineering" });
    expect(folderPage!.breadcrumbs).toEqual([
      { id: "folder-a", name: "Engineering" },
    ]);
    expect(folderPage!.introduction?.resource.id).toBe("ovw-a");
    expect(folderPage!.introduction?.canEdit).toBe(false);
    expect(folderPage!.children.map((c) => c.id)).toEqual(["folder-b"]);
    expect(folderPage!.documents.map((d) => d.resource.id)).toEqual([
      "doc-content",
    ]);

    // Cycle guard terminates without infinite recursion.
    const cyclePage = resolveLocalFolderOverview({
      workspaceId: "ws-1",
      folderId: "cycle-1",
      rows,
      rootOverviewDocId: null,
      docs,
      canEditOverview: true,
    });
    expect(cyclePage).not.toBeNull();
    expect(cyclePage!.breadcrumbs.map((b) => b.id)).toEqual([
      "cycle-2",
      "cycle-1",
    ]);

    // Missing folder returns null.
    expect(
      resolveLocalFolderOverview({
        workspaceId: "ws-1",
        folderId: "non-existent",
        rows,
        rootOverviewDocId: null,
        docs,
        canEditOverview: true,
      }),
    ).toBeNull();

    // Overview route lookup redirects folder vs root overview doc IDs.
    expect(resolveOverviewRouteForDocId("ovw-a", rows)).toBe(
      "/overview?folder=folder-a",
    );
    expect(resolveOverviewRouteForDocId("ovw-root", rows)).toBe("/overview");

    // Local rootOverviewDocId read/write roundtrip on rootYDoc.meta.
    const ydoc = new Doc();
    expect(readRootOverviewDocId(ydoc)).toBeNull();
    writeLocalRootOverviewDocId(ydoc, "local-root-ovw");
    expect(readRootOverviewDocId(ydoc)).toBe("local-root-ovw");
    writeLocalRootOverviewDocId(ydoc, null);
    expect(readRootOverviewDocId(ydoc)).toBeNull();
    ydoc.destroy();
  });
});
