// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { UserFriendlyError } from "@myoxus/error";
import { I18n } from "@myoxus/i18n";
import { Entity, LiveData, Service } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";

import type { DocsService } from "../doc";
import { normalizeSearchHandoffQuery } from "../find-replace";
import type { WorkbenchService } from "../workbench";
import type { WorkspaceService } from "../workspace";
import type {
  AnyQuickSearchSession,
  QuickSearchItem,
  QuickSearchOptions,
  QuickSearchResultCallback,
  QuickSearchSessionItem,
  QuickSearchSourceState,
} from "./contracts";
import { DatabaseRowsQuickSearchSession } from "./impls/database-rows";
import { DatabasesQuickSearchSession } from "./impls/databases";
import { FavoritesQuickSearchSession } from "./impls/favorites";
import { RecentTargetsQuickSearchSession } from "./impls/recent-targets";
import {
  CollectionsQuickSearchSession,
  CommandsQuickSearchSession,
  CreationQuickSearchSession,
  DocsQuickSearchSession,
  TagsQuickSearchSession,
} from "./sources";

interface ActivePaletteSession {
  readonly sessions: readonly AnyQuickSearchSession[];
  readonly callback: QuickSearchResultCallback<any>;
}

export class QuickSearch extends Entity {
  private readonly active$ = new LiveData<ActivePaletteSession | null>(null);
  readonly show$ = new LiveData(false);
  readonly query$ = new LiveData("");
  readonly options$ = new LiveData<QuickSearchOptions>({});

  readonly items$: LiveData<QuickSearchItem[]> = LiveData.computed(
    (get) => get(this.active$)?.sessions.flatMap((s) => get(s.items$)) ?? [],
  );

  readonly isLoading$: LiveData<boolean> = LiveData.computed((get) =>
    Boolean(
      get(this.active$)?.sessions.some(
        (s) => s.isLoading$ && get(s.isLoading$),
      ),
    ),
  );

  readonly sourceStates$: LiveData<QuickSearchSourceState[]> =
    LiveData.computed((get) => {
      const active = get(this.active$);
      if (!active) return [];
      const states: QuickSearchSourceState[] = [];
      for (const session of active.sessions) {
        if (!session.group) continue;
        const loading = session.isLoading$ ? get(session.isLoading$) : false;
        const error = session.error$ ? get(session.error$) : null;
        if (loading || error)
          states.push({
            group: session.group,
            loading,
            error,
            retry: session.retry,
          });
      }
      return states;
    });

  readonly error$: LiveData<unknown> = LiveData.computed((get): unknown => {
    for (const session of get(this.active$)?.sessions ?? []) {
      if (session.group || !session.error$) continue;
      const err = get(session.error$);
      if (err) return err;
    }
    return null;
  });

  show<S extends readonly AnyQuickSearchSession[]>(
    sessions: S,
    callback: QuickSearchResultCallback<QuickSearchSessionItem<S[number]>>,
    options: QuickSearchOptions = {},
  ) {
    if (this.active$.value) this.hide();
    const initialQuery = options.defaultQuery ?? "";
    this.options$.next(options);
    this.query$.next(initialQuery);
    this.active$.next({ sessions, callback });
    for (const session of sessions) session.query(initialQuery);
    this.show$.next(true);
  }

  setQuery(nextQuery: string) {
    this.query$.next(nextQuery);
    for (const session of this.active$.value?.sessions ?? [])
      session.query(nextQuery);
  }

  submit(item: QuickSearchItem) {
    const active = this.active$.value;
    if (!active || (item.beforeSubmit && item.beforeSubmit() === false)) return;
    this.teardown(active, item);
  }

  hide() {
    const active = this.active$.value;
    if (!active) {
      this.show$.next(false);
      return;
    }
    this.teardown(active, null);
  }

  private teardown(
    active: ActivePaletteSession,
    result: QuickSearchItem | null,
  ) {
    this.active$.next(null);
    this.show$.next(false);
    this.query$.next("");
    this.options$.next({});
    for (const session of active.sessions) session.dispose?.();
    active.callback(result);
  }
}

export class QuickSearchService extends Service {
  readonly quickSearch = this.framework.createEntity(QuickSearch);
}

const WORKSPACE_SESSION_TYPES = [
  RecentTargetsQuickSearchSession,
  FavoritesQuickSearchSession,
  CollectionsQuickSearchSession,
  CommandsQuickSearchSession,
  CreationQuickSearchSession,
  DocsQuickSearchSession,
  DatabasesQuickSearchSession,
  DatabaseRowsQuickSearchSession,
  TagsQuickSearchSession,
] as const;

export class CMDKQuickSearchService extends Service {
  constructor(
    private readonly quickSearchService: QuickSearchService,
    private readonly workbenchService: WorkbenchService,
    private readonly docsService: DocsService,
    private readonly workspaceService: WorkspaceService,
  ) {
    super();
  }

  toggle(initialQuery?: string) {
    const palette = this.quickSearchService.quickSearch;
    if (palette.show$.value) {
      palette.hide();
      return;
    }

    const sessions = WORKSPACE_SESSION_TYPES.map(
      (SessionType) =>
        this.framework.createEntity(
          SessionType as any,
        ) as unknown as AnyQuickSearchSession,
    );
    const isCloud = this.workspaceService.workspace.flavour !== "local";
    palette.show(sessions, (result) => result && this.handleSelection(result), {
      defaultQuery: initialQuery,
      placeholder: { i18nKey: "com.myoxus.cmdk.placeholder" },
      onOpenPage: isCloud
        ? (query: string) => {
            palette.hide();
            const params = new URLSearchParams({ q: query });
            this.workbenchService.workbench.open(
              `/search/results?${params.toString()}`,
              {
                at: "active",
              },
            );
          }
        : undefined,
    });
  }

  private handleSelection(result: QuickSearchItem) {
    const workbench = this.workbenchService.workbench;
    const payload = result.payload as Record<string, any> | undefined;
    if (!payload) return;

    if (result.source === "docs" && payload.docId) {
      const hasBodyHit = Boolean(payload.blockId || payload.blockContent);
      const find = hasBodyHit
        ? normalizeSearchHandoffQuery(String(payload.query ?? ""))
        : "";
      if (payload.blockId || find) {
        workbench.openDoc({
          docId: payload.docId,
          ...(payload.blockId ? { blockIds: [payload.blockId] } : {}),
          ...(find ? { find } : {}),
        });
      } else {
        workbench.openDoc(payload.docId);
      }
    } else if (result.source === "recent-doc" && payload.docId) {
      workbench.openDoc(payload.docId);
    } else if (
      result.source === "recent-target" ||
      result.source === "favorites"
    ) {
      if (payload.type === "doc" && payload.docId)
        workbench.openDoc(payload.docId);
      else if (payload.type === "collection" && payload.collectionId)
        workbench.openCollection(payload.collectionId);
      else if (payload.type === "tag" && payload.tagId)
        workbench.openTag(payload.tagId);
      else if (payload.route) workbench.open(payload.route);
    } else if (
      (result.source === "databases" || result.source === "database-rows") &&
      payload.route
    ) {
      workbench.open(payload.route);
    } else if (
      (result.source === "collections" || result.source === "collection") &&
      payload.collectionId
    ) {
      workbench.openCollection(payload.collectionId);
    } else if (
      (result.source === "tags" || result.source === "tag") &&
      payload.tagId
    ) {
      workbench.openTag(payload.tagId);
    } else if (result.source === "creation") {
      const mode = payload.mode === "edgeless" ? "edgeless" : "page";
      const created = this.docsService.createDoc({
        primaryMode: mode,
        title: payload.title ?? "",
      });
      workbench.openDoc({ docId: created.id, mode });
    } else if (
      result.source === "commands" &&
      typeof payload.run === "function"
    ) {
      void Promise.resolve()
        .then(() => (payload.run as () => void | Promise<void>)())
        .catch((error: unknown) => {
          notify.error({
            title: I18n.t("com.myoxus.common.operation-failed"),
            message: UserFriendlyError.fromAny(error).message,
          });
        });
    }
  }
}
