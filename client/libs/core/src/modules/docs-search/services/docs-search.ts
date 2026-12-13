import { toDocSearchParams } from "@myoxus/core/modules/navigation";
import { indexerSearchDocsQuery } from "@myoxus/graphql";
import { fromPromise, LiveData, Service } from "@myoxus/infra";
import type { IndexerPreferOptions, IndexerSyncState } from "@myoxus/storage";
import type { ReferenceParams } from "@virgultum/editor/model";
import { isEmpty, omit } from "lodash-es";
import { combineLatest, map, type Observable, of, switchMap } from "rxjs";
import { z } from "zod";

import { normalizeSearchText } from "../../../utils/normalize-search-text";
import type { DocsService } from "../../doc/services/docs";
import type { ResolvedDocKind } from "../../doc/stores/docs";
import type { WorkspaceServerService } from "../../server";
import type { WorkspaceService } from "../../workspace";

export interface SearchDocDatabaseContext {
  readonly databaseId: string;
  readonly databaseTitle: string;
  readonly rowId: string;
  readonly rowTitle: string;
  readonly referenceKind: string;
}

function normalizeSearchDocKind(
  value?: string | null,
): ResolvedDocKind | undefined {
  if (!value) return undefined;
  const lowered = value.toLowerCase();
  if (
    lowered === "content" ||
    lowered === "overview" ||
    lowered === "template" ||
    lowered === "guide" ||
    lowered === "database_row" ||
    lowered === "system"
  ) {
    return lowered;
  }
  return undefined;
}

export class DocsSearchService extends Service {
  constructor(
    private readonly workspaceService: WorkspaceService,
    private readonly workspaceServerService: WorkspaceServerService,
    private readonly docsService: DocsService,
  ) {
    super();
  }

  get indexer() {
    return this.workspaceService.workspace.engine.indexer;
  }

  get indexerState$() {
    return LiveData.from(this.indexer.state$, {
      availability: "ready",
      indexing: 0,
      errorMessage: null,
    } as IndexerSyncState);
  }

  private docKinds$(): Observable<ReadonlyMap<string, ResolvedDocKind> | null> {
    return typeof this.docsService.docKinds$ === "function"
      ? this.docsService.docKinds$()
      : of(null);
  }

  private templateStates$(): Observable<ReadonlyMap<
    string,
    string | undefined
  > | null> {
    return typeof this.docsService.docKinds$ !== "function" &&
      typeof this.docsService.propertyValues$ === "function"
      ? this.docsService.propertyValues$("isTemplate")
      : of(null);
  }

  private isAllowedContentDoc(
    docId: string,
    docKinds: ReadonlyMap<string, ResolvedDocKind> | null,
    templateStates: ReadonlyMap<string, string | undefined> | null,
  ): boolean {
    if (docKinds) {
      const kind =
        docKinds.get(docId) ??
        (typeof this.docsService.resolveDocKind === "function"
          ? this.docsService.resolveDocKind(docId)
          : undefined);
      return kind === "content";
    }
    const record = this.docsService.list?.doc$(docId)?.value;
    if (record?.docKind$) {
      return record.docKind$.value === "content";
    }
    if (templateStates) {
      return templateStates.get(docId) !== "true";
    }
    return record?.isTemplate$?.value !== true;
  }

  searchTitle$(query: string) {
    return combineLatest([
      this.indexer.search$(
        "doc",
        {
          type: "match",
          field: "title",
          match: query,
        },
        {
          pagination: {
            skip: 0,
            limit: Infinity,
          },
        },
      ),
      this.docKinds$(),
      this.templateStates$(),
    ]).pipe(
      map(([{ nodes }, docKinds, templateStates]) => {
        return nodes
          .map((node) => node.id)
          .filter((docId) =>
            this.isAllowedContentDoc(docId, docKinds, templateStates),
          );
      }),
    );
  }

  /** Remote pages follow the server's source order; native indexer paging is unchanged. */
  search$(
    query: string,
    prefer: IndexerPreferOptions = "remote",
    remotePage?: { offset?: number; limit?: number },
  ): Observable<
    {
      docId: string;
      docKind?: ResolvedDocKind;
      title: string;
      score: number;
      blockId?: string;
      blockContent?: string;
      updatedAt?: string;
      databaseContexts?: SearchDocDatabaseContext[];
    }[]
  > {
    if (prefer === "remote") {
      const keyword = query.trim();
      if (!keyword) {
        return of([]);
      }

      return fromPromise(async (signal) => {
        const server = this.workspaceServerService.server;
        if (!server) {
          throw new Error("Workspace server is not available");
        }

        const response = await server.gql({
          query: indexerSearchDocsQuery,
          variables: {
            id: this.workspaceService.workspace.id,
            input: {
              keyword,
              limit: remotePage?.limit ?? 50,
              ...(remotePage?.offset === undefined
                ? {}
                : { offset: Math.max(0, remotePage.offset) }),
            },
          },
          // Search subscriptions are short-lived. Keep this request outside
          // shared transport deduplication so replacement can abort only it.
          context: { signal },
        });
        const documents = response.workspace?.searchDocs ?? [];

        return documents.map((document, index) => {
          const docKind = normalizeSearchDocKind(
            (document as { docKind?: string | null }).docKind,
          );
          const databaseContexts = document.databaseContexts?.length
            ? document.databaseContexts.map((ctx) => ({
                databaseId: ctx.databaseId,
                databaseTitle: ctx.databaseTitle,
                rowId: ctx.rowId,
                rowTitle: ctx.rowTitle,
                referenceKind: ctx.referenceKind,
              }))
            : undefined;
          return {
            docId: document.externalId,
            ...(docKind ? { docKind } : {}),
            title: document.title,
            updatedAt: document.updatedAt,
            score: documents.length - index,
            blockId:
              document.blockId && document.blockId !== document.docId
                ? document.blockId
                : undefined,
            blockContent: normalizeSearchText(document.highlight),
            ...(databaseContexts ? { databaseContexts } : {}),
          };
        });
      });
    }

    return combineLatest([
      this.indexer.aggregate$(
        "block",
        {
          type: "boolean",
          occur: "must",
          queries: [
            {
              type: "match",
              field: "content",
              match: query,
            },
            {
              type: "boolean",
              occur: "should",
              queries: [
                {
                  type: "match",
                  field: "content",
                  match: query,
                },
                {
                  type: "boost",
                  boost: 1.5,
                  query: {
                    type: "match",
                    field: "flavour",
                    match: "myoxus:page",
                  },
                },
              ],
            },
          ],
        },
        "docId",
        {
          pagination: {
            limit: 50,
            skip: 0,
          },
          hits: {
            pagination: {
              limit: 2,
              skip: 0,
            },
            fields: ["blockId", "flavour"],
            highlights: [
              {
                field: "content",
                before: "<b>",
                end: "</b>",
              },
            ],
          },
          prefer,
        },
      ),
      this.docKinds$(),
      this.templateStates$(),
    ]).pipe(
      map(([{ buckets }, docKinds, templateStates]) => {
        const result = [];

        for (const bucket of buckets) {
          if (!this.isAllowedContentDoc(bucket.key, docKinds, templateStates))
            continue;
          const firstMatchFlavour = bucket.hits.nodes[0]?.fields.flavour;
          if (firstMatchFlavour === "myoxus:page") {
            // is title match
            const blockContent = normalizeSearchText(
              bucket.hits.nodes[1]?.highlights.content[0],
            ); // try to get block content
            result.push({
              docId: bucket.key,
              title: normalizeSearchText(
                bucket.hits.nodes[0].highlights.content[0],
              ),
              score: bucket.score,
              blockContent,
            });
          } else {
            const title =
              this.docsService.list.doc$(bucket.key).value?.title$.value ?? "";
            const matchedBlockId = bucket.hits.nodes[0]?.fields.blockId;
            // is block match
            result.push({
              docId: bucket.key,
              title: title,
              blockId:
                typeof matchedBlockId === "string"
                  ? matchedBlockId
                  : matchedBlockId[0],
              score: bucket.score,
              blockContent: normalizeSearchText(
                bucket.hits.nodes[0]?.highlights.content[0],
              ),
            });
          }
        }

        return result;
      }),
    );
  }

  watchRefsFrom(ids: string | string[]) {
    const docIds = Array.isArray(ids) ? ids : [ids];
    if (docIds.length === 0) {
      return of([]);
    }

    return this.indexer
      .search$(
        "block",
        {
          type: "boolean",
          occur: "must",
          queries: [
            {
              type: "boolean",
              occur: "should",
              queries: docIds.map((id) => ({
                type: "match",
                field: "docId",
                match: id,
              })),
            },
            {
              type: "exists",
              field: "refDocId",
            },
          ],
        },
        {
          fields: ["refDocId", "ref"],
          pagination: {
            limit: 100,
          },
        },
      )
      .pipe(
        switchMap(({ nodes }) => {
          return fromPromise(async () => {
            const refs: ({ docId: string } & ReferenceParams)[] = Array.from(
              new Map(
                nodes
                  .flatMap((node) => {
                    const { ref } = node.fields;
                    return typeof ref === "string"
                      ? [JSON.parse(ref)]
                      : ref.map((item) => JSON.parse(item));
                  })
                  .filter((ref) => !docIds.includes(ref.docId))
                  .map((ref) => [ref.docId, ref]),
              ).values(),
            );

            return refs
              .flatMap((ref) => {
                const doc = this.docsService.list.doc$(ref.docId).value;
                if (!doc) return null;

                const title = doc.title$.value;
                const params = omit(ref, ["docId"]);

                return {
                  title,
                  docId: doc.id,
                  params: isEmpty(params)
                    ? undefined
                    : toDocSearchParams(params),
                };
              })
              .filter((ref) => !!ref);
          });
        }),
      );
  }

  watchDatabasesTo(docId: string) {
    const DatabaseAdditionalSchema = z.object({
      databaseName: z.string().optional(),
    });
    return this.indexer
      .search$(
        "block",
        {
          type: "boolean",
          occur: "must",
          queries: [
            {
              type: "match",
              field: "refDocId",
              match: docId,
            },
            {
              type: "match",
              field: "parentFlavour",
              match: "myoxus:database",
            },
          ],
        },
        {
          fields: ["docId", "blockId", "parentBlockId", "additional"],
          pagination: {
            limit: 100,
          },
        },
      )
      .pipe(
        map(({ nodes }) => {
          return nodes
            .map((node) => {
              if (node.fields.docId === docId) {
                // Ignore if it is a link to the current document.
                return null;
              }

              const additional =
                typeof node.fields.additional === "string"
                  ? node.fields.additional
                  : node.fields.additional[0];

              return {
                docId:
                  typeof node.fields.docId === "string"
                    ? node.fields.docId
                    : node.fields.docId[0],
                rowId:
                  typeof node.fields.blockId === "string"
                    ? node.fields.blockId
                    : node.fields.blockId[0],
                databaseBlockId:
                  typeof node.fields.parentBlockId === "string"
                    ? node.fields.parentBlockId
                    : node.fields.parentBlockId[0],
                databaseName: DatabaseAdditionalSchema.safeParse(additional)
                  .data?.databaseName as string | undefined,
              };
            })
            .filter((item): item is NonNullable<typeof item> => item !== null);
        }),
      );
  }

  watchDocSummary(docId: string) {
    return this.indexer
      .search$(
        "doc",
        {
          type: "match",
          field: "docId",
          match: docId,
        },
        {
          fields: ["summary"],
          pagination: {
            limit: 1,
          },
        },
      )
      .pipe(
        map(({ nodes }) => {
          const node = nodes.at(0);
          return (
            (typeof node?.fields.summary === "string"
              ? node?.fields.summary
              : node?.fields.summary[0]) ?? null
          );
        }),
      );
  }
}
