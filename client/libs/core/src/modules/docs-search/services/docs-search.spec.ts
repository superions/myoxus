/**
 * @vitest-environment happy-dom
 */

import { indexerSearchDocsQuery } from "@myoxus/graphql";
import { Framework } from "@myoxus/infra";
import { firstValueFrom, of } from "rxjs";
import { describe, expect, test, vi } from "vitest";

import { DocsService } from "../../doc";
import { WorkspaceServerService } from "../../server";
import { WorkspaceService } from "../../workspace";
import { DocsSearchService } from "./docs-search";

describe("DocsSearchService remote workspace search", () => {
  test("uses workspace.searchDocs and never the generic remote block indexer", async () => {
    const aggregate$ = vi.fn(() => of({ buckets: [] }));
    const gql = vi.fn(async () => ({
      workspace: {
        searchDocs: [
          {
            docId: "doc-1",
            externalId: "external-doc-1",
            title: "Roadmap",
            blockId: "doc-1",
            highlight: "The release needle is in the document body.",
          },
        ],
      },
    }));
    const framework = new Framework();
    framework
      .service(WorkspaceService, {
        workspace: {
          id: "workspace-1",
          engine: {
            indexer: {
              state$: of({ completed: true }),
              aggregate$,
            },
          },
        },
      } as any)
      .service(WorkspaceServerService, {
        server: { gql },
      } as any)
      .service(DocsService, {} as any)
      .service(DocsSearchService, [
        WorkspaceService,
        WorkspaceServerService,
        DocsService,
      ]);
    const service = framework.provider().get(DocsSearchService);

    const result = await firstValueFrom(
      service.search$("  release needle  ", "remote"),
    );

    expect(gql).toHaveBeenCalledExactlyOnceWith({
      query: indexerSearchDocsQuery,
      variables: {
        id: "workspace-1",
        input: {
          keyword: "release needle",
          limit: 50,
        },
      },
      context: { signal: expect.any(AbortSignal) },
    });
    expect(aggregate$).not.toHaveBeenCalled();
    expect(result).toEqual([
      {
        docId: "external-doc-1",
        title: "Roadmap",
        score: 1,
        blockId: undefined,
        blockContent: "The release needle is in the document body.",
      },
    ]);
    await firstValueFrom(
      service.search$("release needle", "remote", { offset: 50, limit: 50 }),
    );
    expect(gql.mock.calls[1]).toEqual([
      {
        query: indexerSearchDocsQuery,
        variables: {
          id: "workspace-1",
          input: {
            keyword: "release needle",
            limit: 50,
            offset: 50,
          },
        },
        context: { signal: expect.any(AbortSignal) },
      },
    ]);
  });

  test("aborts only the unsubscribed remote request", async () => {
    const requests: Array<{
      signal: AbortSignal;
      resolve: (value: any) => void;
    }> = [];
    const gql = vi.fn(
      ({ context }: { context: { signal: AbortSignal } }) =>
        new Promise<any>((resolve) => {
          requests.push({ signal: context.signal, resolve });
        }),
    );
    const framework = new Framework();
    framework
      .service(WorkspaceService, {
        workspace: {
          id: "workspace-1",
          engine: { indexer: { state$: of({ completed: true }) } },
        },
      } as any)
      .service(WorkspaceServerService, { server: { gql } } as any)
      .service(DocsService, {} as any)
      .service(DocsSearchService, [
        WorkspaceService,
        WorkspaceServerService,
        DocsService,
      ]);
    const service = framework.provider().get(DocsSearchService);

    const first = service.search$("first", "remote").subscribe();
    expect(requests[0].signal.aborted).toBe(false);
    first.unsubscribe();
    expect(requests[0].signal.aborted).toBe(true);

    const replacementResult = firstValueFrom(
      service.search$("replacement", "remote"),
    );
    expect(requests[1].signal.aborted).toBe(false);
    requests[1].resolve({ workspace: { searchDocs: [] } });

    await expect(replacementResult).resolves.toEqual([]);
    expect(requests[1].signal.aborted).toBe(true);
  });

  test("local indexer search and title search admit content and guide documents while excluding non-searchable kinds", async () => {
    const aggregate$ = vi.fn(() =>
      of({
        buckets: [
          {
            key: "doc-ordinary",
            score: 1,
            hits: {
              nodes: [
                {
                  fields: { flavour: "myoxus:page", blockId: "b1" },
                  highlights: { content: ["<b>Meeting</b> Notes"] },
                },
              ],
            },
          },
          {
            key: "doc-guide",
            score: 2,
            hits: {
              nodes: [
                {
                  fields: { flavour: "myoxus:page", blockId: "b2" },
                  highlights: { content: ["<b>Meeting</b> Guide"] },
                },
              ],
            },
          },
          {
            key: "doc-template",
            score: 3,
            hits: {
              nodes: [
                {
                  fields: { flavour: "myoxus:page", blockId: "b3" },
                  highlights: { content: ["<b>Meeting</b> Vorlage"] },
                },
              ],
            },
          },
          {
            key: "doc-overview",
            score: 4,
            hits: {
              nodes: [
                {
                  fields: { flavour: "myoxus:page", blockId: "b4" },
                  highlights: { content: ["<b>Meeting</b> Overview"] },
                },
              ],
            },
          },
          {
            key: "doc-system",
            score: 5,
            hits: {
              nodes: [
                {
                  fields: { flavour: "myoxus:page", blockId: "b5" },
                  highlights: { content: ["<b>Meeting</b> System"] },
                },
              ],
            },
          },
          {
            key: "doc-internal",
            score: 6,
            hits: {
              nodes: [
                {
                  fields: { flavour: "myoxus:page", blockId: "b6" },
                  highlights: { content: ["<b>Meeting</b> Internal"] },
                },
              ],
            },
          },
        ],
      }),
    );
    const search$ = vi.fn(() =>
      of({
        nodes: [
          { id: "doc-ordinary" },
          { id: "doc-guide" },
          { id: "doc-template" },
          { id: "doc-overview" },
          { id: "doc-system" },
          { id: "doc-internal" },
        ],
      }),
    );
    const framework = new Framework();
    framework
      .service(WorkspaceService, {
        workspace: {
          id: "workspace-1",
          engine: {
            indexer: {
              state$: of({ completed: true }),
              aggregate$,
              search$,
            },
          },
        },
      } as any)
      .service(WorkspaceServerService, { server: null } as any)
      .service(DocsService, {
        docKinds$: () =>
          of(
            new Map<string, any>([
              ["doc-ordinary", "content"],
              ["doc-guide", "guide"],
              ["doc-template", "template"],
              ["doc-overview", "overview"],
              ["doc-system", "system"],
              ["doc-internal", "internal"],
            ]),
          ),
        resolveDocKind: (id: string) =>
          id === "doc-ordinary"
            ? "content"
            : id === "doc-guide"
              ? "guide"
              : "unknown",
      } as any)
      .service(DocsSearchService, [
        WorkspaceService,
        WorkspaceServerService,
        DocsService,
      ]);
    const service = framework.provider().get(DocsSearchService);

    const localHits = await firstValueFrom(service.search$("Meeting", "local"));
    expect(localHits.map((hit) => hit.docId)).toEqual([
      "doc-ordinary",
      "doc-guide",
    ]);

    const titleHits = await firstValueFrom(service.searchTitle$("Meeting"));
    expect(titleHits).toEqual(["doc-ordinary", "doc-guide"]);
  });

  test("preserves server docKind and databaseContexts on remote search hits", async () => {
    const gql = vi.fn(async () => ({
      workspace: {
        searchDocs: [
          {
            docId: "doc-row-1",
            externalId: "ext-row-1",
            docKind: "DATABASE_ROW",
            title: "Launch checklist",
            blockId: "doc-row-1",
            highlight: "Check telemetry before rollout",
            databaseContexts: [
              {
                databaseId: "db-1",
                databaseTitle: "Release Tracker",
                rowId: "row-1",
                rowTitle: "Launch checklist",
                referenceKind: "RowContentDocument",
              },
            ],
          },
        ],
      },
    }));
    const framework = new Framework();
    framework
      .service(WorkspaceService, {
        workspace: {
          id: "workspace-1",
          engine: { indexer: { state$: of({ completed: true }) } },
        },
      } as any)
      .service(WorkspaceServerService, { server: { gql } } as any)
      .service(DocsService, {} as any)
      .service(DocsSearchService, [
        WorkspaceService,
        WorkspaceServerService,
        DocsService,
      ]);
    const service = framework.provider().get(DocsSearchService);

    const hits = await firstValueFrom(service.search$("telemetry", "remote"));
    expect(hits).toEqual([
      {
        docId: "ext-row-1",
        docKind: "database_row",
        title: "Launch checklist",
        score: 1,
        blockId: undefined,
        blockContent: "Check telemetry before rollout",
        databaseContexts: [
          {
            databaseId: "db-1",
            databaseTitle: "Release Tracker",
            rowId: "row-1",
            rowTitle: "Launch checklist",
            referenceKind: "RowContentDocument",
          },
        ],
      },
    ]);
  });
});
