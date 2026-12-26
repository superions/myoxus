import { DatabaseIcon } from "@myoxus/icons/react";
import { Entity, LiveData } from "@myoxus/infra";

import type { DocsService, ResolvedDocKind } from "../../doc";
import type { DocDisplayMetaService } from "../../doc-display-meta";
import { isSearchableDocKind } from "../../docs-search";
import { OrganizeService } from "../../organize";
import type { WorkspaceServerService } from "../../server";
import type { WorkspaceService } from "../../workspace";
import type {
  QuickSearchGroup,
  QuickSearchItem,
  QuickSearchSession,
} from "../contracts";
import type { RecentWorkspaceItemsService } from "../services/recent-workspace-items";
import {
  buildLinkedDocFolderPaths,
  formatFolderPathSubtitle,
} from "../sources";
import { databaseRoute, findDatabases } from "./database-discovery";

const RECENT_RESULT_LIMIT = 6;

const group = {
  id: "recent-targets",
  label: {
    i18nKey: "com.myoxus.cmdk.category.recent",
  },
  score: 20,
} satisfies QuickSearchGroup;

export type RecentTargetQuickSearchPayload =
  | { docId: string; route: string; type: "doc" }
  | { databaseId: string; route: string; type: "database" };

export class RecentTargetsQuickSearchSession
  extends Entity
  implements QuickSearchSession<"recent-target", RecentTargetQuickSearchPayload>
{
  readonly group = group;
  private readonly docKinds$: LiveData<
    ReadonlyMap<string, ResolvedDocKind> | undefined
  > | null;
  private readonly templateStates$: LiveData<
    ReadonlyMap<string, string | undefined> | undefined
  > | null;
  constructor(
    private readonly recentItemsService: RecentWorkspaceItemsService,
    private readonly docsService: DocsService,
    private readonly docDisplayMetaService: DocDisplayMetaService,
    private readonly workspaceService: WorkspaceService,
    private readonly workspaceServerService: WorkspaceServerService,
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
  }

  private readonly query$ = new LiveData("");
  private readonly databases$ = new LiveData(
    new Map<string, { id: string; title: string; updatedAt: string }>(),
  );
  readonly error$ = new LiveData<unknown>(null);
  readonly isLoading$ = new LiveData(false);

  private get organizeService(): OrganizeService | null {
    try {
      return this.framework.getOptional(OrganizeService) ?? null;
    } catch {
      return null;
    }
  }

  readonly items$: LiveData<
    QuickSearchItem<"recent-target", RecentTargetQuickSearchPayload>[]
  > = LiveData.computed((get) => {
    if (get(this.query$)) return [];

    const docs = get(this.docsService.list.docs$);
    const docsById = new Map(docs.map((doc) => [doc.id, doc]));
    const docKinds = this.docKinds$ ? get(this.docKinds$) : null;
    const templateStates = this.templateStates$
      ? get(this.templateStates$)
      : null;
    const databases = get(this.databases$);
    const organize = this.organizeService;
    const folderPathsByDocId = organize
      ? buildLinkedDocFolderPaths(
          get(organize.folderTree.allFolderRows$),
          this.workspaceService.workspace.id,
        )
      : null;
    const items: QuickSearchItem<
      "recent-target",
      RecentTargetQuickSearchPayload
    >[] = [];

    for (const recent of this.recentItemsService.getRecentItems()) {
      if (recent.type === "doc") {
        if (this.docKinds$ && docKinds === undefined) continue;
        if (this.templateStates$ && templateStates === undefined) continue;
        const doc = docsById.get(recent.id);
        if (!doc || get(doc.trash$)) continue;
        const resolvedKind = this.docKinds$
          ? (docKinds?.get(recent.id) ??
            (typeof this.docsService.resolveDocKind === "function"
              ? this.docsService.resolveDocKind(recent.id)
              : undefined))
          : doc.docKind$
            ? get(doc.docKind$)
            : undefined;
        const isAllowedContent =
          this.docKinds$ || doc.docKind$
            ? isSearchableDocKind(resolvedKind)
            : templateStates
              ? !(
                  templateStates.get(recent.id) === "true" ||
                  doc.isTemplate$?.value === true
                )
              : !(doc.isTemplate$ && get(doc.isTemplate$));
        if (!isAllowedContent) continue;
        const { title, icon, updatedDate } =
          this.docDisplayMetaService.getDocDisplayMeta(doc);
        const subTitle = formatFolderPathSubtitle(
          folderPathsByDocId?.get(doc.id),
        );
        items.push({
          id: `recent-target:doc:${doc.id}`,
          source: "recent-target",
          group,
          label: {
            title,
            ...(subTitle ? { subTitle } : {}),
          },
          icon,
          timestamp: updatedDate,
          payload: {
            docId: doc.id,
            route: `/${encodeURIComponent(doc.id)}`,
            type: "doc",
          },
        });
      } else {
        const database = databases.get(recent.id);
        if (!database) continue;
        items.push({
          id: `recent-target:database:${database.id}`,
          source: "recent-target",
          group,
          label: {
            title: database.title || { i18nKey: "Untitled" },
          },
          icon: DatabaseIcon,
          timestamp: Date.parse(database.updatedAt),
          payload: {
            databaseId: database.id,
            route: databaseRoute(database.id),
            type: "database",
          },
        });
      }
      if (items.length === RECENT_RESULT_LIMIT) break;
    }
    return items;
  });

  private generation = 0;
  private controller: AbortController | null = null;
  private lastQuery = "";

  query(rawQuery: string) {
    this.lastQuery = rawQuery;
    const query = rawQuery.trim();
    this.query$.next(query);
    const generation = ++this.generation;
    this.controller?.abort();
    this.controller = null;
    this.error$.next(null);

    if (query) {
      this.databases$.next(new Map());
      this.isLoading$.next(false);
      return;
    }

    const databaseIds = this.recentItemsService.getRecentDatabaseIds();
    if (databaseIds.length === 0) {
      this.databases$.next(new Map());
      this.isLoading$.next(false);
      return;
    }
    if (this.workspaceService.workspace.flavour === "local") {
      this.databases$.next(new Map());
      this.isLoading$.next(false);
      return;
    }
    const server = this.workspaceServerService.server;
    if (!server) {
      this.databases$.next(new Map());
      this.error$.next(new Error("Workspace server is not available"));
      this.isLoading$.next(false);
      return;
    }

    const controller = new AbortController();
    this.controller = controller;
    this.isLoading$.next(true);
    void findDatabases(server, this.workspaceService.workspace.id, {
      databaseIds,
      first: databaseIds.length,
      signal: controller.signal,
    })
      .then((databases) => {
        if (generation !== this.generation) return;
        this.databases$.next(
          new Map(databases.map((database) => [database.id, database])),
        );
      })
      .catch((error) => {
        if (generation !== this.generation || controller.signal.aborted) return;
        this.error$.next(error);
        this.databases$.next(new Map());
      })
      .finally(() => {
        if (generation === this.generation) {
          this.isLoading$.next(false);
        }
      });
  }

  retry = () => {
    this.query(this.lastQuery);
  };

  override dispose() {
    this.generation += 1;
    this.controller?.abort();
    this.controller = null;
    super.dispose();
  }
}
