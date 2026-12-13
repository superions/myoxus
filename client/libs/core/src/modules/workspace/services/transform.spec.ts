// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import {
  createOverviewDocumentMutation,
  setDocumentMetadataMutation,
} from "@myoxus/graphql";
import { Framework, LiveData } from "@myoxus/infra";
import {
  applyUpdate,
  Doc as YDoc,
  encodeStateAsUpdate,
  Map as YMap,
} from "yjs";
import { afterEach, expect, test, vi } from "vitest";

import { transformWorkspaceDBLocalToCloud } from "../../db/utils";
import { ServersService } from "../../server";
import type { Workspace as WorkspaceEntity } from "../entities/workspace";
import type { DocImpl } from "../impls/doc";
import { WorkspaceImpl } from "../impls/workspace";
import { WorkspaceDestroyService } from "./destroy";
import { WorkspaceFactoryService } from "./factory";
import { WorkspaceRepositoryService } from "./repo";
import { WorkspaceTransformService } from "./transform";

vi.mock("../../db/utils", () => ({
  transformWorkspaceDBLocalToCloud: vi.fn(async () => {}),
}));

const collections: WorkspaceImpl[] = [];

afterEach(() => {
  for (const collection of collections.splice(0)) collection.dispose();
});

test("native transformation includes every unopened document descriptor", async () => {
  const sourceCollection = new WorkspaceImpl({
    id: "source-workspace",
    rootDoc: new YDoc({ guid: "source-workspace" }),
  });
  collections.push(sourceCollection);
  sourceCollection.meta.initialize();
  const leafUpdates = new Map<string, Uint8Array>();
  for (const id of ["first", "second", "third"]) {
    sourceCollection.meta.addDocMeta({
      id,
      title: id,
      createDate: 1,
      tags: [],
    });
    const leaf = new YDoc({ guid: id });
    leaf.getText("content").insert(0, `${id} content`);
    leafUpdates.set(id, encodeStateAsUpdate(leaf));
    leaf.destroy();
  }
  const sourceDescriptors = [...sourceCollection.docs.values()] as DocImpl[];
  expect(sourceDescriptors.every((doc) => !doc.runtimeInitialized)).toBe(true);

  const getDoc = vi.fn(async (id: string) => {
    const bin =
      id === sourceCollection.doc.guid
        ? encodeStateAsUpdate(sourceCollection.doc)
        : leafUpdates.get(id);
    return bin ? { bin } : null;
  });
  const source = {
    id: "source-workspace",
    flavour: "local",
    meta: { id: "source-workspace", flavour: "local" },
    docCollection: sourceCollection,
    engine: {
      doc: { storage: { getDoc } },
      blob: { storage: { list: async () => [], get: async () => null } },
    },
  } as unknown as WorkspaceEntity;

  let targetCollection: WorkspaceImpl | undefined;
  const factory = {
    create: vi.fn(async (_flavour, initial) => {
      targetCollection = new WorkspaceImpl({
        id: "target-workspace",
        rootDoc: new YDoc({ guid: "target-workspace" }),
      });
      collections.push(targetCollection);
      await initial(targetCollection, { set: vi.fn() }, {});
      return { id: "target-workspace", flavour: "selfhosted" };
    }),
  } as unknown as WorkspaceFactoryService;
  const destroy = {
    deleteWorkspace: vi.fn(async () => true),
  } as unknown as WorkspaceDestroyService;
  const framework = new Framework();
  framework
    .service(WorkspaceFactoryService, factory)
    .service(WorkspaceDestroyService, destroy)
    .service(WorkspaceTransformService, [
      WorkspaceFactoryService,
      WorkspaceDestroyService,
    ]);

  const result = await framework
    .provider()
    .get(WorkspaceTransformService)
    .transformLocalToCloud(source, "account-1", "selfhosted");

  expect(result.id).toBe("target-workspace");
  expect(getDoc.mock.calls.map(([id]) => id)).toEqual([
    "source-workspace",
    "first",
    "second",
    "third",
  ]);
  expect(sourceDescriptors.every((doc) => !doc.runtimeInitialized)).toBe(true);
  expect([...targetCollection!.docs.keys()]).toEqual([
    "first",
    "second",
    "third",
  ]);
  for (const id of ["first", "second", "third"]) {
    expect(
      targetCollection!.getDoc(id)?.spaceDoc.getText("content").toString(),
    ).toBe(`${id} content`);
  }
  expect(transformWorkspaceDBLocalToCloud).toHaveBeenCalledOnce();
  expect(destroy.deleteWorkspace).toHaveBeenCalledWith(source.meta);
});

test("cloud transformation waits for sync before promoting templates and recreates local overviews without leaking them as content docs", async () => {
  vi.mocked(transformWorkspaceDBLocalToCloud).mockResolvedValueOnce({
    templateDocIds: ["tpl-1", "deleted-stale-tpl"],
    folderOverviewDocIds: [
      { folderId: "folder-1", overviewDocId: "ov-folder" },
    ],
  });

  const sourceCollection = new WorkspaceImpl({
    id: "source-workspace",
    rootDoc: new YDoc({ guid: "source-workspace" }),
  });
  collections.push(sourceCollection);
  sourceCollection.meta.initialize();
  sourceCollection.doc.getMap("meta").set("rootOverviewDocId", "ov-root");

  const makePageBinary = (blockId: string, bodyText: string) => {
    const doc = new YDoc();
    const blocks = doc.getMap("blocks");
    const block = new YMap();
    block.set("sys:id", blockId);
    block.set("sys:flavour", "affine:page");
    block.set("prop:text", bodyText);
    blocks.set(blockId, block);
    const bin = encodeStateAsUpdate(doc);
    doc.destroy();
    return bin;
  };

  const leafUpdates = new Map<string, Uint8Array>();
  for (const id of ["content-1", "tpl-1", "ov-root", "ov-folder"]) {
    sourceCollection.meta.addDocMeta({
      id,
      title: id,
      createDate: 1,
      tags: [],
    });
    leafUpdates.set(id, makePageBinary(`block-${id}`, `body-${id}`));
  }

  const getDoc = vi.fn(async (id: string) => {
    const bin =
      id === sourceCollection.doc.guid
        ? encodeStateAsUpdate(sourceCollection.doc)
        : leafUpdates.get(id);
    return bin ? { bin } : null;
  });
  const source = {
    id: "source-workspace",
    flavour: "local",
    meta: { id: "source-workspace", flavour: "local" },
    docCollection: sourceCollection,
    engine: {
      doc: { storage: { getDoc } },
      blob: { storage: { list: async () => [], get: async () => null } },
    },
  } as unknown as WorkspaceEntity;

  let targetCollection: WorkspaceImpl | undefined;
  const factory = {
    create: vi.fn(async (_flavour, initial) => {
      targetCollection = new WorkspaceImpl({
        id: "cloud-ws",
        rootDoc: new YDoc({ guid: "cloud-ws" }),
      });
      collections.push(targetCollection);
      await initial(targetCollection, { set: vi.fn() }, {});
      return { id: "cloud-ws", flavour: "selfhosted" };
    }),
  } as unknown as WorkspaceFactoryService;
  const destroy = {
    deleteWorkspace: vi.fn(async () => true),
  } as unknown as WorkspaceDestroyService;

  const events: string[] = [];
  const serverOverviewBins = new Map<string, Uint8Array>([
    ["srv-ov-root", makePageBinary("seed-root", "empty-root")],
    ["srv-ov-folder", makePageBinary("seed-folder", "empty-folder")],
  ]);
  const waitForSynced = vi.fn(async (docId: string) => {
    events.push(`sync:${docId}`);
  });
  const releasePriority = vi.fn();
  const addPriority = vi.fn((docId: string) => {
    events.push(`priority:${docId}`);
    return releasePriority;
  });
  const pushDocUpdate = vi.fn(
    async ({ docId, bin }: { docId: string; bin: Uint8Array }) => {
      events.push(`push:${docId}`);
      const merged = new YDoc();
      const prev = serverOverviewBins.get(docId);
      if (prev) applyUpdate(merged, prev);
      applyUpdate(merged, bin);
      serverOverviewBins.set(docId, encodeStateAsUpdate(merged));
      merged.destroy();
    },
  );
  const dispose = vi.fn();
  const repo = {
    open: vi.fn(() => ({
      workspace: {
        engine: {
          doc: {
            addPriority,
            waitForSynced,
            storage: {
              getDoc: async (docId: string) => {
                const bin = serverOverviewBins.get(docId);
                return bin ? { bin } : null;
              },
              pushDocUpdate,
            },
          },
        },
      },
      dispose,
    })),
  } as unknown as WorkspaceRepositoryService;

  const gql = vi.fn(
    async ({
      query,
      variables,
    }: {
      query: unknown;
      variables: Record<string, unknown>;
    }) => {
      if (query === setDocumentMetadataMutation) {
        events.push(`gql:template:${String(variables.docId)}`);
        return {};
      }
      if (query === createOverviewDocumentMutation) {
        const folderId = variables.folderId as string | null;
        const id = folderId ? "srv-ov-folder" : "srv-ov-root";
        events.push(`gql:overview:${folderId ?? "root"}`);
        return {
          createOverviewDocument: {
            overview: { resource: { id } },
          },
        };
      }
      return {};
    },
  );
  const servers = {
    server$: vi.fn(() => new LiveData({ gql })),
  } as unknown as ServersService;

  const framework = new Framework();
  framework
    .service(WorkspaceFactoryService, factory)
    .service(WorkspaceDestroyService, destroy)
    .service(WorkspaceRepositoryService, repo)
    .service(ServersService, servers)
    .service(WorkspaceTransformService, [
      WorkspaceFactoryService,
      WorkspaceDestroyService,
    ]);

  await framework
    .provider()
    .get(WorkspaceTransformService)
    .transformLocalToCloud(source, "account-1", "selfhosted");

  // Local overviews must NOT leak into the cloud workspace as ordinary content docs.
  expect([...targetCollection!.docs.keys()]).toEqual(["content-1", "tpl-1"]);
  expect(
    targetCollection!.doc.getMap("meta").get("rootOverviewDocId"),
  ).toBeUndefined();

  // Sync must precede template promotion and overview creation.
  expect(events.indexOf("sync:cloud-ws")).toBeLessThan(
    events.indexOf("gql:template:tpl-1"),
  );
  expect(events.indexOf("sync:tpl-1")).toBeLessThan(
    events.indexOf("gql:template:tpl-1"),
  );
  expect(events.indexOf("sync:db$folders")).toBeLessThan(
    events.indexOf("gql:overview:folder-1"),
  );

  // Server-created overviews receive local blocks and drop empty server seed blocks.
  for (const [srvId, expectedBlock, seedBlock] of [
    ["srv-ov-root", "block-ov-root", "seed-root"],
    ["srv-ov-folder", "block-ov-folder", "seed-folder"],
  ] as const) {
    const check = new YDoc();
    applyUpdate(check, serverOverviewBins.get(srvId)!);
    const keys = [...check.getMap("blocks").keys()];
    check.destroy();
    expect(keys).toEqual([expectedBlock]);
    expect(keys).not.toContain(seedBlock);
  }
  // Deleted/uncopied template rows must not trigger waitForSynced or GraphQL promotion.
  expect(events).not.toContain("sync:deleted-stale-tpl");
  expect(events).not.toContain("gql:template:deleted-stale-tpl");
  expect(addPriority).toHaveBeenCalledWith("srv-ov-root", 10);
  expect(addPriority).toHaveBeenCalledWith("srv-ov-folder", 10);
  expect(releasePriority).toHaveBeenCalledTimes(2);
  expect(dispose).toHaveBeenCalledOnce();
});
