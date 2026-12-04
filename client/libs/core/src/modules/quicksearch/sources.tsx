// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { i18nTime } from "@myoxus/i18n";
import {
  DateTimeIcon,
  EdgelessIcon,
  LinkIcon,
  PageIcon,
  ViewLayersIcon,
} from "@myoxus/icons/react";
import { Entity, LiveData } from "@myoxus/infra";
import {
  catchError,
  debounceTime,
  distinctUntilChanged,
  EMPTY,
  of,
  Subject,
  type Subscription,
  switchMap,
} from "rxjs";

import {
  CURATED_WORKSPACE_COMMAND_IDS,
  type MyoxusCommand,
  MyoxusCommandRegistry,
  PreconditionStrategy,
} from "../../commands";
import type { CollectionService } from "../collection";
import type { WorkspaceDialogService } from "../dialogs";
import type { DocsService } from "../doc";
import type { DocDisplayMetaService } from "../doc-display-meta";
import type { DocsSearchService } from "../docs-search";
import type { GlobalContextService } from "../global-context";
import { type JournalService, suggestJournalDate } from "../journal";
import { isLink, resolveLinkToDoc } from "../navigation/utils";
import type { TagService } from "../tag";
import type { WorkspaceService } from "../workspace";
import {
  QueryBackedQuickSearchSession,
  type QuickSearchGroup,
  type QuickSearchItem,
  type QuickSearchSession,
} from "./contracts";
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
  readonly title: string;
  readonly score: number;
  readonly blockId?: string;
  readonly blockContent?: string;
  readonly updatedAt?: string;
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
      const rawQuery = get(this.query$).trim();
      const context: CommandEvaluationContext = {
        docMode: get(this.globalContextService.globalContext.docMode.$),
      };

      if (!rawQuery) {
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

      const matches: QuickSearchItem<"commands", MyoxusCommand>[] = [];
      for (const command of MyoxusCommandRegistry.getAll()) {
        if (!isCommandAvailable(command, context)) continue;
        const titleHit = matchQuickSearchText(command.label.title, rawQuery);
        const subHit = command.label.subTitle
          ? matchQuickSearchText(command.label.subTitle, rawQuery)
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
      const title = get(this.query$).trim();
      if (!title) return [];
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
  private readonly activeQuery$ = new LiveData("");
  private readonly hits$ = new LiveData<RawDocHit[]>([]);
  private subscription: Subscription | null = null;
  private lastQuery = "";
  readonly isLoading$ = new LiveData(false);
  readonly error$ = new LiveData<string | null>(null);

  constructor(
    private readonly workspaceService: WorkspaceService,
    private readonly docsSearchService: DocsSearchService,
    private readonly docsService: DocsService,
    private readonly docDisplayMetaService: DocDisplayMetaService,
  ) {
    super();
    this.subscription = this.rawQuery$
      .pipe(
        distinctUntilChanged(),
        debounceTime(200),
        switchMap((query) => {
          const trimmed = query.trim();
          this.activeQuery$.next(trimmed);
          this.error$.next(null);
          if (!trimmed) {
            this.hits$.next([]);
            this.isLoading$.next(false);
            return of(null);
          }
          const prefer =
            this.workspaceService.workspace.flavour === "local"
              ? "local"
              : "remote";
          this.isLoading$.next(true);
          return this.docsSearchService.search$(trimmed, prefer).pipe(
            catchError((err: unknown) => {
              this.error$.next(
                err instanceof Error ? err.message : String(err),
              );
              this.hits$.next([]);
              this.isLoading$.next(false);
              return EMPTY;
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
      const hits = get(this.hits$);
      const query = get(this.activeQuery$);
      if (!query || hits.length === 0) return [];
      const useLocalLabel = this.workspaceService.workspace.flavour === "local";
      const truncatedQuery =
        query.length > 30 ? `${query.slice(0, 27)}...` : query;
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
      return hits.map((hit) => {
        const localDoc = get(this.docsService.list.doc$(hit.docId));
        const meta = localDoc
          ? this.docDisplayMetaService.getDocDisplayMeta(localDoc)
          : null;
        const parsedTime =
          !meta && hit.updatedAt ? Date.parse(hit.updatedAt) : undefined;
        return {
          id: `doc:${hit.docId}`,
          source: "docs",
          group: searchGroup,
          label: {
            title: meta ? meta.title : hit.title || { i18nKey: "Untitled" },
            subTitle: hit.blockContent,
          },
          icon: meta?.icon ?? PageIcon,
          score: hit.score,
          timestamp: meta
            ? meta.updatedDate
            : Number.isNaN(parsedTime)
              ? undefined
              : parsedTime,
          payload: {
            docId: hit.docId,
            blockId: hit.blockId,
            blockContent: hit.blockContent,
            query,
          },
        };
      });
    });

  query(value: string) {
    this.lastQuery = value;
    this.error$.next(null);
    if (!value.trim()) {
      this.activeQuery$.next("");
      this.hits$.next([]);
      this.isLoading$.next(false);
    }
    this.rawQuery$.next(value);
  }

  retry = () => {
    this.rawQuery$.next("");
    this.rawQuery$.next(this.lastQuery);
  };

  override dispose() {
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
        .filter((doc) => !get(doc.trash$))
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
    const rawQuery = get(this.query$).trim();
    if (!rawQuery) return [];
    return rankMappedItems(
      get(this.collectionService.collectionMetas$),
      rawQuery,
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

  readonly items$ = LiveData.computed((get) => {
    const rawQuery = get(this.query$).trim();
    if (!rawQuery) return [];
    return rankMappedItems(
      get(this.tagService.tagList.tagMetas$).filter((tag) => !tag.archived),
      rawQuery,
      (tag) => tag.name,
      (tag, markedText, score) => ({
        id: `tag:${tag.id}`,
        source: "tags",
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
