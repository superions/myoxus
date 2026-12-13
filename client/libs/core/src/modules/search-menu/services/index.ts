import type { TagMeta } from "@myoxus/core/components/page-list";
import { UserFriendlyError } from "@myoxus/error";
import { I18n } from "@myoxus/i18n";
import { Service } from "@myoxus/infra";
import { GeneralTokenizer } from "@myoxus/storage/tokenizer";
import { computed, signal } from "@preact/signals-core";
import { createSignalFromObservable } from "@virgultum/editor/shared/utils";
import type { DocMeta } from "@virgultum/editor/store";
import type {
  LinkedMenuGroup,
  LinkedMenuItem,
} from "@virgultum/editor/widgets/linked-doc";
import Fuse from "fuse.js";
import { decodeMenuHighlight } from "./menu-highlight";
import { catchError, combineLatest, map, of } from "rxjs";

import { fuzzyMatchText, markFuzzyRanges } from "../../../utils/fuzzy-match";
import { normalizeSearchText } from "../../../utils/normalize-search-text";
import type { CollectionMeta, CollectionService } from "../../collection";
import { DocsService, normalizeDocKind, type ResolvedDocKind } from "../../doc";
import type { DocDisplayMetaService } from "../../doc-display-meta";
import { DocumentCustomPropertiesService } from "../../document-custom-properties";
import {
  type DocumentMetadataCacheService,
  observeConfirmedDocumentMetadataIndex,
} from "../../document-metadata/services/document-metadata-cache";
import type { DocsSearchService } from "../../docs-search";
import { type RecentWorkspaceItemsService } from "../../quicksearch";
import type { TagService } from "../../tag";
import type { WorkspaceService } from "../../workspace";

const MAX_DOCS = 3;

type DocMetaWithHighlights = DocMeta & {
  highlights?: string;
};

export type SearchDocMenuAction = (meta: DocMeta) => Promise<void> | void;

export type SearchTagMenuAction = (tagId: TagMeta) => Promise<void> | void;

export type SearchCollectionMenuAction = (
  collection: CollectionMeta,
) => Promise<void> | void;

export class SearchMenuService extends Service {
  constructor(
    private readonly workspaceService: WorkspaceService,
    private readonly docDisplayMetaService: DocDisplayMetaService,
    private readonly recentItemsService: RecentWorkspaceItemsService,
    private readonly docsSearch: DocsSearchService,
    private readonly tagService: TagService,
    private readonly collectionService: CollectionService,
    private readonly metadata: DocumentMetadataCacheService,
  ) {
    super();
  }

  private get customPropertiesService(): DocumentCustomPropertiesService | null {
    try {
      return (
        this.framework.getOptional(DocumentCustomPropertiesService) ?? null
      );
    } catch {
      return null;
    }
  }

  private get docsService(): DocsService | null {
    try {
      return this.framework.getOptional(DocsService) ?? null;
    } catch {
      return null;
    }
  }

  getDocMenuGroup(
    query: string,
    action: SearchDocMenuAction,
    abortSignal: AbortSignal,
  ): LinkedMenuGroup {
    const showRecent = query.trim().length === 0;
    if (showRecent) {
      return this.getRecentDocMenuGroup(action, abortSignal);
    } else {
      return this.getSearchDocMenuGroup(query, action, abortSignal);
    }
  }

  private getRecentDocMenuGroup(
    action: SearchDocMenuAction,
    abort: AbortSignal,
  ): LinkedMenuGroup {
    const currentWorkspace = this.workspaceService.workspace;
    const rawMetas = currentWorkspace.docCollection.meta.docMetas;
    const recentDocs = this.recentItemsService.getRecentDocs();
    const isLocallyAllowedContent = (doc: (typeof recentDocs)[number]) => {
      if (doc.docKind$) {
        return doc.docKind$.value === "content";
      }
      if (
        this.docsService &&
        typeof this.docsService.resolveDocKind === "function"
      ) {
        return this.docsService.resolveDocKind(doc.id) === "content";
      }
      return !doc.isTemplate$?.value;
    };
    const recent = (allowed?: Set<string>) =>
      recentDocs
        .filter((doc) => {
          if (allowed) {
            return (
              allowed.has(doc.id) ||
              (this.docsService &&
                typeof this.docsService.resolveDocKind === "function" &&
                this.docsService.resolveDocKind(doc.id) === "content")
            );
          }
          return isLocallyAllowedContent(doc);
        })
        .map((doc) => {
          const meta = rawMetas.find((meta) => meta.id === doc.id);
          if (!meta) {
            return null;
          }
          return this.toDocMenuItem(meta, action);
        })
        .filter((m) => !!m);
    const name = I18n.t("com.myoxus.editor.at-menu.recent-docs");
    if (!BUILD_CONFIG.isWeb) return { name, items: recent() };
    // Recency is a preference, not a grant: apply the same confirmed readable
    // `docKind === "content"` catalogue before exposing a recently visited document.
    const { signal: items, cleanup } = createSignalFromObservable(
      observeConfirmedDocumentMetadataIndex(this.metadata).pipe(
        map(({ rows }) =>
          recent(
            new Set(
              rows
                .filter((row) => {
                  const kind = normalizeDocKind(row.docKind);
                  return kind
                    ? kind === "content"
                    : !row.isTemplate && row.templateState !== "guide";
                })
                .map((row) => row.externalId ?? row.docId),
            ),
          ),
        ),
        catchError(() => of([])),
      ),
      [],
    );
    if (abort.aborted) cleanup();
    else abort.addEventListener("abort", cleanup, { once: true });
    return { name, items };
  }

  private getSearchDocMenuGroup(
    query: string,
    action: SearchDocMenuAction,
    abortSignal: AbortSignal,
  ): LinkedMenuGroup {
    const currentWorkspace = this.workspaceService.workspace;
    const rawMetas = currentWorkspace.docCollection.meta.docMetas;
    const loading = signal(true);
    const { signal: docsSignal, cleanup: cleanupDocs } =
      createSignalFromObservable(
        this.searchDocs$(query).pipe(
          map((result) => {
            const docs = result
              .map((doc) => {
                const meta = rawMetas.find((meta) => meta.id === doc.id);
                if (!meta) {
                  return null;
                }
                const highlights =
                  "highlights" in doc ? doc.highlights : undefined;
                return this.toDocMenuItem(
                  {
                    ...meta,
                    highlights,
                  },
                  action,
                );
              })
              .filter((m) => !!m);
            loading.value = false;
            return docs;
          }),
          catchError((err) => {
            loading.value = false;
            const userFriendlyError = UserFriendlyError.fromAny(err);
            return of([
              {
                name: I18n.t(
                  `error.${userFriendlyError.name}`,
                  userFriendlyError.data,
                ),
                key: "error",
                icon: "WarningIcon" as const,
                disabled: true,
                action: () => {},
              },
            ]);
          }),
        ),
        [],
      );

    const overflowText = computed(() => {
      const overflowCount = docsSignal.value.length - MAX_DOCS;
      return I18n.t("com.myoxus.editor.at-menu.more-docs-hint", {
        count: overflowCount > 100 ? "100+" : overflowCount,
      });
    });

    abortSignal.addEventListener("abort", () => {
      cleanupDocs();
    });

    return {
      name: I18n.t("com.myoxus.editor.at-menu.link-to-doc", {
        query,
      }),
      loading: loading,
      items: docsSignal,
      maxDisplay: MAX_DOCS,
      overflowText,
    };
  }

  // only search docs by title and custom aliases, excluding blocks
  private searchDocs$(query: string) {
    if (BUILD_CONFIG.isWeb) {
      const tokenizer = new GeneralTokenizer();
      const terms = tokenizer.tokenize(query).map((token) => token.term);
      const customProperties = this.customPropertiesService;
      void customProperties?.ensureWorkspaceAliasesLoaded();
      const aliases$ = customProperties
        ? customProperties.workspaceAliases$.asObservable()
        : of(new Map<string, readonly string[]>());
      return combineLatest([
        observeConfirmedDocumentMetadataIndex(this.metadata),
        aliases$,
      ]).pipe(
        map(([{ rows }, aliasesMap]) => {
          const allowed = new Set(
            rows
              .filter((row) => {
                const kind = normalizeDocKind(row.docKind);
                return kind
                  ? kind === "content"
                  : !row.isTemplate && row.templateState !== "guide";
              })
              .map((row) => row.externalId ?? row.docId),
          );
          return this.workspaceService.workspace.docCollection.meta.docMetas
            .flatMap((doc) => {
              const isAllowed =
                allowed.has(doc.id) ||
                (this.docsService &&
                  typeof this.docsService.resolveDocKind === "function" &&
                  this.docsService.resolveDocKind(doc.id) === "content");
              if (doc.trash || !isAllowed) return [];
              const title = doc.title || "";
              const aliases = aliasesMap.get(doc.id) ?? [];
              const matchAlias = () => {
                let best: {
                  alias: string;
                  highlights: string;
                  score: number;
                } | null = null;
                for (const alias of aliases) {
                  const hit = fuzzyMatchText(alias, query);
                  if (hit.matched) {
                    const score = hit.score / 1000;
                    if (!best || score > best.score) {
                      best = {
                        alias,
                        highlights: markFuzzyRanges(alias, hit.ranges),
                        score,
                      };
                    }
                  }
                }
                return best;
              };
              const tokens = tokenizer
                .tokenize(title)
                .filter((t) => terms.some((term) => t.term.startsWith(term)));
              if (!tokens.length) {
                const fuzzy = fuzzyMatchText(title, query);
                const aliasHit = matchAlias();
                if (!fuzzy.matched && !aliasHit) return [];
                if (
                  aliasHit &&
                  (!fuzzy.matched || aliasHit.score > fuzzy.score / 1000)
                ) {
                  const displayTitle = title || I18n.t("Untitled");
                  return [
                    {
                      id: doc.id,
                      title: displayTitle,
                      highlights: `${displayTitle} (${aliasHit.highlights})`,
                      score: aliasHit.score,
                    },
                  ];
                }
                return [
                  {
                    id: doc.id,
                    title,
                    highlights: markFuzzyRanges(title, fuzzy.ranges),
                    score: fuzzy.score / 1000,
                  },
                ];
              }
              const matched = terms.filter((term) =>
                tokens.some((token) => token.term.startsWith(term)),
              ).length;
              const score =
                matched +
                (title.toLowerCase().startsWith(query.trim().toLowerCase())
                  ? terms.length + 1
                  : 0);
              let highlights = title;
              // CJK token spans may overlap. Merge them before inserting markers.
              const spans: { start: number; end: number }[] = [];
              for (const token of tokens) {
                const last = spans.at(-1);
                if (last && last.end >= token.start)
                  last.end = Math.max(last.end, token.end);
                else spans.push({ start: token.start, end: token.end });
              }
              for (const token of spans.reverse())
                highlights =
                  highlights.slice(0, token.start) +
                  "\uE000" +
                  highlights.slice(token.start, token.end) +
                  "\uE001" +
                  highlights.slice(token.end);
              return [{ id: doc.id, title, highlights, score }];
            })
            .sort((a, b) => b.score - a.score)
            .slice(0, 100);
        }),
      );
    }
    const docKinds$ =
      this.docsService && typeof this.docsService.docKinds$ === "function"
        ? this.docsService.docKinds$()
        : of<ReadonlyMap<string, ResolvedDocKind> | null>(null);
    const templateStates$ =
      this.docsService &&
      typeof this.docsService.docKinds$ !== "function" &&
      typeof this.docsService.propertyValues$ === "function"
        ? this.docsService.propertyValues$("isTemplate")
        : of<ReadonlyMap<string, string | undefined> | null>(null);
    return combineLatest([
      this.docsSearch.indexer.search$(
        "doc",
        {
          type: "match",
          field: "title",
          match: query,
        },
        {
          fields: ["docId", "title"],
          highlights: [
            {
              field: "title",
              before: "\uE000",
              end: "\uE001",
            },
          ],
        },
      ),
      docKinds$,
      templateStates$,
    ]).pipe(
      map(([{ nodes }, docKinds, templateStates]) =>
        nodes.flatMap((node) => {
          const id =
            typeof node.fields.docId === "string"
              ? node.fields.docId
              : node.fields.docId[0];
          if (docKinds) {
            const kind =
              docKinds.get(id) ??
              (this.docsService &&
              typeof this.docsService.resolveDocKind === "function"
                ? this.docsService.resolveDocKind(id)
                : undefined);
            if (kind !== "content") {
              return [];
            }
          } else if (templateStates?.get(id) === "true") {
            return [];
          }
          const title = normalizeSearchText(
            typeof node.fields.title === "string"
              ? node.fields.title
              : node.fields.title[0],
          );
          const highlights = normalizeSearchText(node.highlights?.title?.[0]);
          return [
            {
              id,
              title,
              highlights: highlights || undefined,
            },
          ];
        }),
      ),
    );
  }

  private toDocMenuItem(
    meta: DocMetaWithHighlights,
    action: SearchDocMenuAction,
  ): LinkedMenuItem | null {
    const title = this.docDisplayMetaService.title$(meta.id, {
      reference: true,
    }).value;

    if (meta.trash) {
      return null;
    }

    return {
      ...(meta.highlights
        ? decodeMenuHighlight(meta.highlights)
        : { name: title }),
      key: meta.id,
      icon: "LinkIcon",
      action: async () => {
        await action(meta);
      },
    };
  }

  getTagMenuGroup(
    query: string,
    action: SearchTagMenuAction,
    _abortSignal: AbortSignal,
  ): LinkedMenuGroup {
    const tags: TagMeta[] = this.tagService.tagList.tagMetas$.value;
    if (query.trim().length === 0) {
      return {
        name: I18n.t("com.myoxus.editor.at-menu.tags", {
          query,
        }),
        items: tags.map((tag) => this.toTagMenuItem(tag, action)),
      };
    }

    const fuse = new Fuse(tags, {
      keys: ["name"],
      includeMatches: true,
      includeScore: true,
      ignoreLocation: true,
      threshold: 0.0,
    });
    const result = fuse.search(query);

    return {
      name: I18n.t("com.myoxus.editor.at-menu.link-to-doc", {
        query,
      }),
      items: result.map(({ item, matches }) => ({
        ...this.toTagMenuItem(item, action),
        highlights: matches?.flatMap((match) =>
          match.indices.map(([start, end]) => [start, end + 1] as const),
        ),
      })),
    };
  }

  private toTagMenuItem(
    tag: TagMeta,
    action: SearchTagMenuAction,
  ): LinkedMenuItem {
    return {
      key: tag.id,
      name: tag.name,
      icon: "TagsIcon",
      color: tag.color,
      action: async () => {
        await action(tag);
      },
    };
  }

  getCollectionMenuGroup(
    query: string,
    action: SearchCollectionMenuAction,
    _abortSignal: AbortSignal,
  ): LinkedMenuGroup {
    const collections = this.collectionService.collectionMetas$.value;
    if (query.trim().length === 0) {
      return {
        name: I18n.t("com.myoxus.editor.at-menu.collections", {
          query,
        }),
        items: collections.map((collection) =>
          this.toCollectionMenuItem(
            {
              ...collection,
              title: collection.name,
            },
            action,
          ),
        ),
      };
    }

    const fuse = new Fuse(collections, {
      keys: ["name"],
      includeMatches: true,
      includeScore: true,
      ignoreLocation: true,
      threshold: 0.0,
    });
    const result = fuse.search(query);

    return {
      name: I18n.t("com.myoxus.editor.at-menu.link-to-doc", {
        query,
      }),
      items: result.map(({ item, matches }) => ({
        ...this.toCollectionMenuItem({ ...item, title: item.name }, action),
        highlights: matches?.flatMap((match) =>
          match.indices.map(([start, end]) => [start, end + 1] as const),
        ),
      })),
    };
  }

  private toCollectionMenuItem(
    collection: CollectionMeta,
    action: SearchCollectionMenuAction,
  ): LinkedMenuItem {
    return {
      key: collection.id,
      name: collection.title,
      icon: "CollectionsIcon",
      action: async () => {
        await action(collection);
      },
    };
  }
}
