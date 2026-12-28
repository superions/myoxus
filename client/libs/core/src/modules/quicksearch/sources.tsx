// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { i18nTime } from "@myoxus/i18n";
import {
  DatabaseTableViewIcon,
  DateTimeIcon,
  EdgelessIcon,
  LinkIcon,
  PageIcon,
  ViewLayersIcon,
} from "@myoxus/icons/react";
import { Entity, LiveData } from "@myoxus/infra";
import {
  catchError,
  EMPTY,
  finalize,
  of,
  Subject,
  type Subscription,
  switchMap,
  tap,
  timer,
} from "rxjs";

import {
  CURATED_WORKSPACE_COMMAND_IDS,
  type MyoxusCommand,
  MyoxusCommandRegistry,
  PreconditionStrategy,
} from "../../commands";
import type { CollectionService } from "../collection";
import type { WorkspaceDialogService } from "../dialogs";
import type { DocsService, ResolvedDocKind } from "../doc";
import type { DocDisplayMetaService } from "../doc-display-meta";
import { DocumentCustomPropertiesService } from "../document-custom-properties";
import {
  type DocsSearchService,
  isSearchableDocKind,
  type SearchDocDatabaseContext,
} from "../docs-search";
import type { GlobalContextService } from "../global-context";
import { type JournalService, suggestJournalDate } from "../journal";
import { isLink, resolveLinkToDoc } from "../navigation/utils";
import { OrganizeService } from "../organize";
import type { TagService } from "../tag";
import type { WorkspaceService } from "../workspace";
import {
  QueryBackedQuickSearchSession,
  type QuickSearchGroup,
  type QuickSearchItem,
  type QuickSearchSession,
} from "./contracts";
import { databaseRowRoute } from "./impls/database-discovery";
import { matchQuickSearchText, QuickSearchTagIcon } from "./highlight";
import type { RecentWorkspaceItemsService } from "./services/recent-workspace-items";

const GROUPS = {
  quickActions: {
    id: "quick-actions",
    label: { i18nKey: "com.myoxus.command-center.quick-actions" },
    score: 30,
  },
  commands: {
    id: "commands",
    label: { i18nKey: "com.myoxus.command-center.commands" },
    score: 30,
  },
  creation: {
    id: "creation",
    label: { i18nKey: "Create" },
    score: -1,
  },
  collections: {
    id: "collections",
    label: { i18nKey: "Collections" },
    score: 10,
  },
  tags: {
    id: "tags",
    label: { i18nKey: "Tags" },
    score: 9,
  },
  recentDocs: {
    id: "recent-docs",
    label: { i18nKey: "com.myoxus.cmdk.category.recent" },
    score: 15,
  },
  links: {
    id: "links",
    label: { i18nKey: "com.myoxus.cmdk.insert-link" },
    score: 25,
  },
  journals: {
    id: "journals",
    label: { i18nKey: "com.myoxus.cmdk.category.journal" },
    score: 0,
  },
  docs: {
    id: "docs",
    label: { i18nKey: "com.myoxus.cmdk.category.pages" },
    score: 20,
  },
} as const satisfies Record<string, QuickSearchGroup>;

export interface CommandEvaluationContext {
  readonly docMode?: "page" | "edgeless" | null;
}
export interface CreationQuickSearchPayload {
  readonly mode: "page" | "edgeless";
  readonly title: string;
}
export interface DocSearchHitPayload {
  readonly docId: string;
  readonly blockId?: string;
  readonly blockContent?: string;
  readonly query?: string;
  readonly route?: string;
}
export interface WorkspaceLinkQuickSearchPayload {
  readonly docId: string;
  readonly mode?: "page" | "edgeless";
  readonly blockIds?: string[];
  readonly elementIds?: string[];
}
export interface JournalDateQuickSearchPayload {
  readonly date?: string;
  readonly getDocId: () => Promise<string | undefined>;
}
interface RawDocHit {
  readonly docId: string;
  readonly docKind?: ResolvedDocKind;
  readonly title: string;
  readonly score: number;
  readonly blockId?: string;
  readonly blockContent?: string;
  readonly updatedAt?: string;
  readonly databaseContexts?: SearchDocDatabaseContext[];
}

function formatDatabaseRowContext(ctx: SearchDocDatabaseContext): string {
  const dbTitle = ctx.databaseTitle.trim();
  const rowTitle = ctx.rowTitle.trim();
  if (dbTitle && rowTitle && rowTitle !== dbTitle) {
    return `${dbTitle} · ${rowTitle}`;
  }
  return dbTitle || rowTitle;
}

export function isCommandAvailable(
  command: MyoxusCommand,
  context: CommandEvaluationContext = {},
): boolean {
  const strategy = command.preconditionStrategy;
  if (typeof strategy === "function") return Boolean(strategy());
  switch (strategy) {
    case PreconditionStrategy.Always:
      return true;
    case PreconditionStrategy.InPaperOrEdgeless:
      return context.docMode === "page" || context.docMode === "edgeless";
    case PreconditionStrategy.InPaper:
      return context.docMode === "page";
    case PreconditionStrategy.InEdgeless:
    case PreconditionStrategy.InEdgelessPresentationMode:
      return context.docMode === "edgeless";
    case PreconditionStrategy.NoSearchResult:
    case PreconditionStrategy.Never:
      return false;
    default:
      return true;
  }
}

export function getCuratedCommands(
  context: CommandEvaluationContext = {},
): MyoxusCommand[] {
  const byId = new Map(
    MyoxusCommandRegistry.getAll().map((cmd) => [cmd.id, cmd]),
  );
  return CURATED_WORKSPACE_COMMAND_IDS.flatMap((id) => {
    const command = byId.get(id);
    return command && isCommandAvailable(command, context) ? [command] : [];
  });
}

function rankMappedItems<T, S extends string, P>(
  entries: readonly T[],
  rawQuery: string,
  getLabel: (entry: T) => string,
  toItem: (
    entry: T,
    markedText: string,
    score: number,
  ) => QuickSearchItem<S, P>,
): QuickSearchItem<S, P>[] {
  const results: QuickSearchItem<S, P>[] = [];
  for (const entry of entries) {
    const hit = matchQuickSearchText(getLabel(entry), rawQuery);
    if (hit.matched) results.push(toItem(entry, hit.markedText, hit.score));
  }
  return results.sort((a, b) => (b.score ?? 0) - (a.score ?? 0));
}

export type QuickSearchPrefixMode = "all" | "commands" | "tags";

/** Parses Obsidian/VS Code style prefix triggers (`>` commands, `#` tags). */
export function parseQuickSearchPrefix(rawQuery: string): {
  readonly mode: QuickSearchPrefixMode;
  readonly term: string;
} {
  const trimmed = rawQuery.trimStart();
  if (trimmed.startsWith(">")) {
    return { mode: "commands", term: trimmed.slice(1).trim() };
  }
  if (trimmed.startsWith("#")) {
    return { mode: "tags", term: trimmed.slice(1).trim() };
  }
  return { mode: "all", term: trimmed.trim() };
}

export interface QuickSearchFolderRow {
  readonly id: string;
  readonly parentId: string | null;
  readonly type: string;
  readonly data: string;
  readonly targetWorkspaceId?: string | null;
}

/**
 * Derive a docId -> folder-name path map from one shared `allFolderRows$`
 * snapshot, matching `FolderStore.watchFolderPathNamesForLinkedDoc` ordering
 * (first local-workspace link wins) without per-hit `LiveData.from` churn.
 */
export function buildLinkedDocFolderPaths(
  rows: readonly QuickSearchFolderRow[],
  currentWorkspaceId?: string,
): ReadonlyMap<string, readonly string[]> {
  const foldersById = new Map<string, QuickSearchFolderRow>();
  for (const row of rows) {
    if (row.type === "folder") {
      foldersById.set(row.id, row);
    }
  }

  const pathCache = new Map<string, readonly string[]>();
  const resolveFolderPath = (folderId: string): readonly string[] => {
    const cached = pathCache.get(folderId);
    if (cached) return cached;
    const segments: string[] = [];
    const visited = new Set<string>();
    let currentId: string | null = folderId;
    while (currentId) {
      if (visited.has(currentId)) break;
      visited.add(currentId);
      const folder = foldersById.get(currentId);
      if (!folder) break;
      segments.push(folder.data);
      currentId = folder.parentId;
    }
    segments.reverse();
    pathCache.set(folderId, segments);
    return segments;
  };

  const docPaths = new Map<string, readonly string[]>();
  for (const row of rows) {
    if (row.type !== "doc" || !row.parentId || !row.data) continue;
    const trimmedTarget = row.targetWorkspaceId?.trim();
    if (
      trimmedTarget &&
      (!currentWorkspaceId || trimmedTarget !== currentWorkspaceId)
    ) {
      continue;
    }
    if (docPaths.has(row.data)) continue;
    docPaths.set(row.data, resolveFolderPath(row.parentId));
  }
  return docPaths;
}

export function formatFolderPathSubtitle(
  segments: readonly string[] | undefined,
) {
  if (!segments || segments.length === 0) return undefined;
  return segments.join(" / ");
}

export class CommandsQuickSearchSession extends QueryBackedQuickSearchSession<
  "commands",
  MyoxusCommand
> {
  constructor(private readonly globalContextService: GlobalContextService) {
    super();
  }

  readonly items$: LiveData<QuickSearchItem<"commands", MyoxusCommand>[]> =
    LiveData.computed((get) => {
      get(MyoxusCommandRegistry.revision$);
      const { mode, term } = parseQuickSearchPrefix(get(this.query$));
      if (mode === "tags") return [];

      const context: CommandEvaluationContext = {
        docMode: get(this.globalContextService.globalContext.docMode.$),
      };

      if (mode === "all" && !term) {
        return getCuratedCommands(context).map((command, index) => ({
          id: `command:${command.id}`,
          source: "commands",
          group: GROUPS.quickActions,
          label: command.label,
          icon: command.icon,
          keyBinding: command.keyBinding?.binding,
          score: CURATED_WORKSPACE_COMMAND_IDS.length - index,
          payload: command,
        }));
      }

      if (mode === "commands" && !term) {
        return MyoxusCommandRegistry.getAll()
          .filter(
            (command) =>
              isCommandAvailable(command, context) &&
              Boolean(command.label.title?.trim()),
          )
          .sort((a, b) => a.label.title.localeCompare(b.label.title))
          .map((command, index, list) => ({
            id: `command:${command.id}`,
            source: "commands",
            group: GROUPS.commands,
            label: command.label,
            icon: command.icon,
            keyBinding: command.keyBinding?.binding,
            score: list.length - index,
            payload: command,
          }));
      }

      const matches: QuickSearchItem<"commands", MyoxusCommand>[] = [];
      for (const command of MyoxusCommandRegistry.getAll()) {
        if (!isCommandAvailable(command, context)) continue;
        const titleHit = matchQuickSearchText(command.label.title, term);
        const subHit = command.label.subTitle
          ? matchQuickSearchText(command.label.subTitle, term)
          : null;
        if (!titleHit.matched && !subHit?.matched) continue;
        matches.push({
          id: `command:${command.id}`,
          source: "commands",
          group: GROUPS.commands,
          label: {
            title: titleHit.matched ? titleHit.markedText : command.label.title,
            subTitle: subHit?.matched
              ? subHit.markedText
              : command.label.subTitle,
          },
          icon: command.icon,
          keyBinding: command.keyBinding?.binding,
          score: Math.max(titleHit.score, subHit?.score ?? 0),
          payload: command,
        });
      }
      return matches.sort((a, b) => (b.score ?? 0) - (a.score ?? 0));
    });
}

const CREATION_OPTIONS = [
  {
    commandId: "myoxus:new-page",
    id: "creation:create-page",
    mode: "page" as const,
    i18nKey: "com.myoxus.cmdk.create-new-page-as",
    icon: PageIcon,
    score: 2,
  },
  {
    commandId: "myoxus:new-edgeless-page",
    id: "creation:create-edgeless",
    mode: "edgeless" as const,
    i18nKey: "com.myoxus.cmdk.create-new-edgeless-as",
    icon: EdgelessIcon,
    score: 1,
  },
] as const;

export class CreationQuickSearchSession extends QueryBackedQuickSearchSession<
  "creation",
  CreationQuickSearchPayload
> {
  readonly items$: LiveData<
    QuickSearchItem<"creation", CreationQuickSearchPayload>[]
  > = LiveData.computed(
    (get): QuickSearchItem<"creation", CreationQuickSearchPayload>[] => {
      get(MyoxusCommandRegistry.revision$);
      const { mode, term } = parseQuickSearchPrefix(get(this.query$));
      if (mode !== "all" || !term) return [];
      const title = term;
      return CREATION_OPTIONS.filter((entry) => {
        const registered = MyoxusCommandRegistry.commands.get(entry.commandId);
        return Boolean(
          registered && isCommandAvailable(registered, { docMode: undefined }),
        );
      }).map((entry) => ({
        id: entry.id,
        source: "creation",
        group: GROUPS.creation,
        label: { i18nKey: entry.i18nKey, options: { keyWord: title } },
        icon: entry.icon,
        score: entry.score,
        payload: { mode: entry.mode, title },
      }));
    },
  );
}

export class DocsQuickSearchSession
  extends Entity
  implements QuickSearchSession<"docs", DocSearchHitPayload>
{
  readonly group: QuickSearchGroup = GROUPS.docs;
  private readonly rawQuery$ = new Subject<string>();
  private readonly instantQuery$ = new LiveData("");
  private readonly activeQuery$ = new LiveData("");
  private readonly hits$ = new LiveData<RawDocHit[]>([]);
  private readonly docKinds$: LiveData<
    ReadonlyMap<string, ResolvedDocKind> | undefined
  > | null;
  private readonly templateStates$: LiveData<
    ReadonlyMap<string, string | undefined> | undefined
  > | null;
  private subscription: Subscription | null = null;
  private lastQuery = "";
  private lastDispatchedQuery: string | null = null;
  private searchGeneration = 0;
  readonly isLoading$ = new LiveData(false);
  readonly error$ = new LiveData<string | null>(null);

  private get organizeService(): OrganizeService | null {
    try {
      return this.framework.getOptional(OrganizeService) ?? null;
    } catch {
      return null;
    }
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

  constructor(
    private readonly workspaceService: WorkspaceService,
    private readonly docsSearchService: DocsSearchService,
    private readonly docsService: DocsService,
    private readonly docDisplayMetaService: DocDisplayMetaService,
  ) {
    super();
    this.docKinds$ =
      typeof this.docsService.docKinds$ === "function"
        ? LiveData.from<ReadonlyMap<string, ResolvedDocKind> | undefined>(
            this.docsService.docKinds$(),
            undefined,
          )
        : null;
    this.templateStates$ =
      !this.docKinds$ && typeof this.docsService.propertyValues$ === "function"
        ? LiveData.from<ReadonlyMap<string, string | undefined> | undefined>(
            this.docsService.propertyValues$("isTemplate"),
            undefined,
          )
        : null;
    this.subscription = this.rawQuery$
      .pipe(
        switchMap((query) => {
          const { mode, term: trimmed } = parseQuickSearchPrefix(query);
          this.activeQuery$.next(mode === "all" ? trimmed : "");
          this.error$.next(null);
          const generation = ++this.searchGeneration;
          if (mode !== "all" || !trimmed) {
            this.hits$.next([]);
            this.isLoading$.next(false);
            return of(null);
          }
          const prefer =
            this.workspaceService.workspace.flavour === "local"
              ? "local"
              : "remote";
          return timer(200).pipe(
            switchMap(() => {
              if (this.searchGeneration !== generation) {
                return EMPTY;
              }
              this.isLoading$.next(true);
              return this.docsSearchService.search$(trimmed, prefer).pipe(
                tap(() => {
                  if (this.searchGeneration === generation) {
                    this.isLoading$.next(false);
                  }
                }),
                catchError((err: unknown) => {
                  if (this.searchGeneration === generation) {
                    this.error$.next(
                      err instanceof Error ? err.message : String(err),
                    );
                    this.hits$.next([]);
                    this.isLoading$.next(false);
                  }
                  return EMPTY;
                }),
                finalize(() => {
                  if (this.searchGeneration === generation) {
                    this.isLoading$.next(false);
                  }
                }),
              );
            }),
          );
        }),
      )
      .subscribe((hits) => {
        if (hits === null) return;
        this.hits$.next(hits);
        this.isLoading$.next(false);
      });
  }

  readonly items$: LiveData<QuickSearchItem<"docs", DocSearchHitPayload>[]> =
    LiveData.computed((get): QuickSearchItem<"docs", DocSearchHitPayload>[] => {
      const { mode, term: instantTerm } = parseQuickSearchPrefix(
        get(this.instantQuery$),
      );
      if (mode !== "all") return [];
      const hits = get(this.hits$);
      const activeQuery = get(this.activeQuery$);
      const effectiveQuery = instantTerm || activeQuery;
      if (!effectiveQuery) return [];

      const organize = this.organizeService;
      const folderPathsByDocId = organize
        ? buildLinkedDocFolderPaths(
            get(organize.folderTree.allFolderRows$),
            this.workspaceService.workspace.id,
          )
        : null;
      const folderSubtitleFor = (docId: string) =>
        formatFolderPathSubtitle(folderPathsByDocId?.get(docId));

      const useLocalLabel = this.workspaceService.workspace.flavour === "local";
      const truncatedQuery =
        effectiveQuery.length > 30
          ? `${effectiveQuery.slice(0, 27)}...`
          : effectiveQuery;
      const searchGroup: QuickSearchGroup = {
        id: "docs",
        label: {
          i18nKey: useLocalLabel
            ? "com.myoxus.quicksearch.group.searchfor-locally"
            : "com.myoxus.quicksearch.group.searchfor",
          options: { query: truncatedQuery },
        },
        score: 20,
      };

      const byDocId = new Map<
        string,
        QuickSearchItem<"docs", DocSearchHitPayload>
      >();

      const docKinds = this.docKinds$ ? get(this.docKinds$) : null;
      const templateStates = this.templateStates$
        ? get(this.templateStates$)
        : null;
      const isAllowedContentDoc = (
        docId: string,
        doc?: {
          docKind$?: LiveData<ResolvedDocKind>;
          isTemplate$?: LiveData<boolean>;
        } | null,
        allowRemoteUnindexedHit = false,
      ) => {
        if (this.docKinds$) {
          if (docKinds === undefined) return false;
          const kind =
            docKinds?.get(docId) ??
            (typeof this.docsService.resolveDocKind === "function"
              ? this.docsService.resolveDocKind(docId)
              : undefined);
          if (isSearchableDocKind(kind)) return true;
          if (
            allowRemoteUnindexedHit &&
            !doc &&
            kind === "unknown" &&
            !useLocalLabel
          ) {
            return true;
          }
          return false;
        }
        if (doc?.docKind$) {
          return isSearchableDocKind(get(doc.docKind$));
        }
        if (templateStates) {
          return !(
            templateStates.get(docId) === "true" ||
            doc?.isTemplate$?.value === true
          );
        }
        return !(doc?.isTemplate$ && get(doc.isTemplate$));
      };

      // Instant local fuzzy title & alias matching over workspace docs (0ms latency).
      // Enforce the fail-closed searchable docKind allowlist ("content" | "guide")
      // so templates, overviews, database rows, system, and internal docs never flash into search.
      const customProperties = this.customPropertiesService;
      const aliasesMap = customProperties
        ? get(customProperties.workspaceAliases$)
        : null;
      const awaitingClassification =
        (this.docKinds$ && docKinds === undefined) ||
        (this.templateStates$ && templateStates === undefined);
      const allDocs = awaitingClassification
        ? []
        : this.docsService.list.docs$
          ? get(this.docsService.list.docs$)
          : [];
      for (const doc of allDocs) {
        if (
          (doc.trash$ && get(doc.trash$)) ||
          !isAllowedContentDoc(doc.id, doc)
        )
          continue;
        const meta = this.docDisplayMetaService.getDocDisplayMeta(doc);
        const rawTitle = typeof meta.title === "string" ? meta.title : "";
        const titleMatch = rawTitle
          ? matchQuickSearchText(rawTitle, effectiveQuery)
          : null;
        const docAliases = aliasesMap?.get(doc.id) ?? [];
        let bestAliasMatch: { markedText: string; score: number } | null = null;
        for (const alias of docAliases) {
          const hit = matchQuickSearchText(alias, effectiveQuery);
          if (
            hit.matched &&
            (!bestAliasMatch || hit.score > bestAliasMatch.score)
          ) {
            bestAliasMatch = { markedText: hit.markedText, score: hit.score };
          }
        }
        if (!titleMatch?.matched && !bestAliasMatch) continue;
        const folderPath = folderSubtitleFor(doc.id);
        const subTitle = bestAliasMatch
          ? folderPath
            ? `${bestAliasMatch.markedText} · ${folderPath}`
            : bestAliasMatch.markedText
          : folderPath;
        byDocId.set(doc.id, {
          id: `doc:${doc.id}`,
          source: "docs",
          group: searchGroup,
          label: {
            title: titleMatch?.matched
              ? titleMatch.markedText
              : rawTitle || { i18nKey: "Untitled" },
            subTitle,
          },
          icon: meta.icon ?? PageIcon,
          score: Math.max(
            titleMatch?.matched ? titleMatch.score : 0,
            bestAliasMatch?.score ?? 0,
          ),
          timestamp: meta.updatedDate,
          payload: {
            docId: doc.id,
            query: effectiveQuery,
          },
        });
      }

      // Merge remote/local full-text search hits (body excerpts & server ranking).
      for (const hit of hits) {
        const localDoc = get(this.docsService.list.doc$(hit.docId));
        if (localDoc?.trash$ && get(localDoc.trash$)) continue;
        const localResolvedKind = this.docKinds$
          ? (docKinds?.get(hit.docId) ??
            (typeof this.docsService.resolveDocKind === "function"
              ? this.docsService.resolveDocKind(hit.docId)
              : undefined))
          : localDoc?.docKind$
            ? get(localDoc.docKind$)
            : undefined;
        const effectiveDocKind = hit.docKind ?? localResolvedKind;
        const rowContentContext = hit.databaseContexts?.find(
          (ctx) => ctx.referenceKind === "RowContentDocument",
        );
        const isDatabaseRowHit =
          effectiveDocKind === "database_row" && Boolean(rowContentContext);
        if (
          !isDatabaseRowHit &&
          ((effectiveDocKind !== undefined &&
            effectiveDocKind !== "unknown" &&
            !isSearchableDocKind(effectiveDocKind)) ||
            !isAllowedContentDoc(hit.docId, localDoc, true))
        ) {
          continue;
        }
        const meta = localDoc
          ? this.docDisplayMetaService.getDocDisplayMeta(localDoc)
          : null;
        const parsedTime =
          !meta && hit.updatedAt ? Date.parse(hit.updatedAt) : undefined;
        const existing = byDocId.get(hit.docId);
        const folderPath = isDatabaseRowHit
          ? undefined
          : folderSubtitleFor(hit.docId);
        const dbContextLabel =
          isDatabaseRowHit && rowContentContext
            ? formatDatabaseRowContext(rowContentContext)
            : undefined;
        const subTitle = dbContextLabel
          ? hit.blockContent
            ? `${dbContextLabel} · ${hit.blockContent}`
            : dbContextLabel
          : hit.blockContent || folderPath;
        const title =
          existing &&
          typeof existing.label !== "string" &&
          !("i18nKey" in existing.label)
            ? existing.label.title
            : meta
              ? meta.title
              : hit.title || { i18nKey: "Untitled" };
        byDocId.set(hit.docId, {
          id: `doc:${hit.docId}`,
          source: "docs",
          group: searchGroup,
          label: {
            title,
            subTitle,
          },
          icon: isDatabaseRowHit
            ? DatabaseTableViewIcon
            : (meta?.icon ?? PageIcon),
          score: existing
            ? Math.max(existing.score ?? 0, hit.score)
            : hit.score,
          timestamp: meta
            ? meta.updatedDate
            : Number.isNaN(parsedTime)
              ? undefined
              : parsedTime,
          payload: {
            docId: hit.docId,
            blockId: hit.blockId,
            blockContent: hit.blockContent,
            query: activeQuery || effectiveQuery,
            ...(isDatabaseRowHit && rowContentContext
              ? {
                  route: databaseRowRoute(
                    rowContentContext.databaseId,
                    rowContentContext.rowId,
                  ),
                }
              : {}),
          },
        });
      }

      return [...byDocId.values()].sort(
        (a, b) => (b.score ?? 0) - (a.score ?? 0),
      );
    });

  query(value: string) {
    if (this.lastDispatchedQuery === value && !this.error$.value) {
      return;
    }
    this.lastQuery = value;
    this.instantQuery$.next(value);
    this.error$.next(null);
    const { mode, term } = parseQuickSearchPrefix(value);
    if (mode !== "all" || !term) {
      this.activeQuery$.next("");
      this.hits$.next([]);
      this.isLoading$.next(false);
    } else {
      void this.customPropertiesService?.ensureWorkspaceAliasesLoaded();
    }
    this.lastDispatchedQuery = value;
    this.rawQuery$.next(value);
  }

  retry = () => {
    this.lastDispatchedQuery = this.lastQuery;
    this.rawQuery$.next(this.lastQuery);
  };

  override dispose() {
    this.searchGeneration += 1;
    this.isLoading$.next(false);
    this.subscription?.unsubscribe();
    this.subscription = null;
    this.rawQuery$.complete();
    super.dispose();
  }
}

export class RecentDocsQuickSearchSession extends QueryBackedQuickSearchSession<
  "recent-doc",
  { readonly docId: string }
> {
  constructor(
    private readonly recentWorkspaceItemsService: RecentWorkspaceItemsService,
    private readonly docDisplayMetaService: DocDisplayMetaService,
  ) {
    super();
  }

  readonly items$: LiveData<
    QuickSearchItem<"recent-doc", { readonly docId: string }>[]
  > = LiveData.computed(
    (get): QuickSearchItem<"recent-doc", { readonly docId: string }>[] => {
      if (get(this.query$).trim()) return [];
      return this.recentWorkspaceItemsService
        .getRecentDocs()
        .filter((doc) => {
          if (get(doc.trash$)) return false;
          if (doc.docKind$) return isSearchableDocKind(get(doc.docKind$));
          return !(doc.isTemplate$ && get(doc.isTemplate$));
        })
        .map((doc) => {
          const meta = this.docDisplayMetaService.getDocDisplayMeta(doc);
          return {
            id: `recent-doc:${doc.id}`,
            source: "recent-doc",
            group: GROUPS.recentDocs,
            label: { title: meta.title },
            icon: meta.icon ?? PageIcon,
            timestamp: get(doc.meta$).updatedDate ?? meta.updatedDate,
            payload: { docId: doc.id },
          };
        });
    },
  );
}

export class CollectionsQuickSearchSession extends QueryBackedQuickSearchSession<
  "collections",
  { readonly collectionId: string }
> {
  constructor(private readonly collectionService: CollectionService) {
    super();
  }

  readonly items$ = LiveData.computed((get) => {
    const { mode, term } = parseQuickSearchPrefix(get(this.query$));
    if (mode !== "all" || !term) return [];
    return rankMappedItems(
      get(this.collectionService.collectionMetas$),
      term,
      (collection) => collection.name,
      (collection, markedText, score) => ({
        id: `collection:${collection.id}`,
        source: "collections",
        group: GROUPS.collections,
        label: { title: markedText || { i18nKey: "Untitled" } },
        icon: ViewLayersIcon,
        score,
        payload: { collectionId: collection.id },
      }),
    );
  });
}

export class TagsQuickSearchSession extends QueryBackedQuickSearchSession<
  "tags",
  { readonly tagId: string }
> {
  constructor(private readonly tagService: TagService) {
    super();
  }

  readonly items$: LiveData<
    QuickSearchItem<"tags", { readonly tagId: string }>[]
  > = LiveData.computed((get) => {
    const { mode, term } = parseQuickSearchPrefix(get(this.query$));
    if (mode === "commands") return [];
    const activeTags = get(this.tagService.tagList.tagMetas$).filter(
      (tag) => !tag.archived,
    );
    if (mode === "tags" && !term) {
      return [...activeTags]
        .sort((a, b) => a.name.localeCompare(b.name))
        .map((tag, index, list) => ({
          id: `tag:${tag.id}`,
          source: "tags" as const,
          group: GROUPS.tags,
          label: { title: tag.name || { i18nKey: "Untitled" } },
          icon: <QuickSearchTagIcon color={tag.color} />,
          score: list.length - index,
          payload: { tagId: tag.id },
        }));
    }
    if (!term) return [];
    return rankMappedItems(
      activeTags,
      term,
      (tag) => tag.name,
      (tag, markedText, score) => ({
        id: `tag:${tag.id}`,
        source: "tags" as const,
        group: GROUPS.tags,
        label: { title: markedText || { i18nKey: "Untitled" } },
        icon: <QuickSearchTagIcon color={tag.color} />,
        score,
        payload: { tagId: tag.id },
      }),
    );
  });
}

export class LinksQuickSearchSession extends QueryBackedQuickSearchSession<
  "link",
  WorkspaceLinkQuickSearchPayload
> {
  constructor(
    private readonly workspaceService: WorkspaceService,
    private readonly docsService: DocsService,
    private readonly docDisplayMetaService: DocDisplayMetaService,
  ) {
    super();
  }

  readonly items$ = LiveData.computed(
    (get): QuickSearchItem<"link", WorkspaceLinkQuickSearchPayload>[] => {
      const resolved = resolveLinkToDoc(get(this.query$).trim());
      if (
        !resolved ||
        resolved.workspaceId !== this.workspaceService.workspace.id
      )
        return [];
      const doc = get(this.docsService.list.doc$(resolved.docId));
      if (!doc || get(doc.trash$)) return [];
      const docKind = doc.docKind$
        ? get(doc.docKind$)
        : typeof this.docsService.resolveDocKind === "function"
          ? this.docsService.resolveDocKind(resolved.docId)
          : doc.isTemplate$ && get(doc.isTemplate$)
            ? "template"
            : "content";
      if (!isSearchableDocKind(docKind)) return [];
      const meta = this.docDisplayMetaService.getDocDisplayMeta(doc);
      return [
        {
          id: `link:${resolved.docId}`,
          source: "link",
          group: GROUPS.links,
          label: { title: meta.title },
          icon: meta.icon ?? LinkIcon,
          score: 100,
          payload: {
            docId: resolved.docId,
            mode: resolved.mode,
            blockIds: resolved.blockIds,
            elementIds: resolved.elementIds,
          },
        },
      ];
    },
  );
}

export class ExternalLinksQuickSearchSession extends QueryBackedQuickSearchSession<
  "external-link",
  { readonly url: string }
> {
  constructor(private readonly workspaceService: WorkspaceService) {
    super();
  }

  readonly items$ = LiveData.computed(
    (get): QuickSearchItem<"external-link", { readonly url: string }>[] => {
      const trimmed = get(this.query$).trim();
      if (!trimmed || !isLink(trimmed)) return [];
      const internal = resolveLinkToDoc(trimmed);
      if (
        internal &&
        internal.workspaceId === this.workspaceService.workspace.id
      )
        return [];
      return [
        {
          id: `external-link:${trimmed}`,
          source: "external-link",
          group: GROUPS.links,
          label: {
            title: { i18nKey: "com.myoxus.cmdk.insert-link" },
            subTitle: trimmed,
          },
          icon: LinkIcon,
          score: 90,
          payload: { url: trimmed },
        },
      ];
    },
  );
}

export class JournalsQuickSearchSession extends QueryBackedQuickSearchSession<
  "date-picker",
  JournalDateQuickSearchPayload
> {
  constructor(
    private readonly journalService: JournalService,
    private readonly dialogService: WorkspaceDialogService,
    private readonly docDisplayMetaService: DocDisplayMetaService,
  ) {
    super();
  }

  readonly items$ = LiveData.computed(
    (get): QuickSearchItem<"date-picker", JournalDateQuickSearchPayload>[] => {
      const getDateDocId = (date?: string) =>
        date ? this.journalService.ensureJournalByDate(date).id : undefined;

      const items: QuickSearchItem<
        "date-picker",
        JournalDateQuickSearchPayload
      >[] = [
        {
          id: "journal:pick-a-date",
          source: "date-picker",
          group: GROUPS.journals,
          label: {
            title: { i18nKey: "com.myoxus.cmdk.category.date-picker" },
          },
          icon: DateTimeIcon,
          score: 0,
          payload: {
            getDocId: () =>
              new Promise((resolve) => {
                let dialogId: string | undefined;
                let settled = false;
                const finish = (value: string | undefined) => {
                  if (settled) return;
                  settled = true;
                  resolve(value);
                };
                dialogId = this.dialogService.open(
                  "date-selector",
                  {
                    onSelect: (date) => {
                      finish(getDateDocId(date));
                      if (dialogId) {
                        this.dialogService.close(dialogId);
                      } else {
                        queueMicrotask(() => {
                          if (dialogId) this.dialogService.close(dialogId);
                        });
                      }
                    },
                  },
                  () => finish(undefined),
                );
              }),
          },
        },
      ];

      const suggestedDate = suggestJournalDate(get(this.query$));
      if (suggestedDate) {
        const { dateString, alias } = suggestedDate;
        const dateDisplay = i18nTime(dateString, {
          absolute: { accuracy: "day" },
        });
        items.unshift({
          id: `journal:date-${dateString}`,
          source: "date-picker",
          group: GROUPS.journals,
          label: {
            title: alias ? `${alias}, ${dateDisplay}` : dateDisplay,
          },
          icon: this.docDisplayMetaService.getJournalIcon(dateString),
          score: 0,
          payload: {
            date: dateString,
            getDocId: () => Promise.resolve(getDateDocId(dateString)),
          },
        });
      }

      return items;
    },
  );
}
