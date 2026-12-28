// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalFormatters } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { CollectionService } from "@myoxus/core/modules/collection";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import {
  FavoriteService,
  type FavoriteSupportTypeUnion,
} from "@myoxus/core/modules/favorite";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { findDatabases } from "@myoxus/core/modules/quicksearch/impls/database-discovery";
import {
  type WorkspaceDashboardDashletSize,
  type WorkspaceDashboardFavoritesSort,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { TagService } from "@myoxus/core/modules/tag";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { i18nTime, useI18n } from "@myoxus/i18n";
import {
  ChevronDownIcon,
  CollectionsIcon,
  DatabaseIcon,
  FavoriteIcon,
  FolderIcon,
  SortIcon,
  TagIcon,
} from "@myoxus/icons/react";
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import {
  Box,
  Button,
  Center,
  Group,
  Loading,
  Menu,
  MenuItem,
  MyoxusText,
  NavigationLink,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useState } from "react";

import { getDashboardDocumentLimit } from "./dashboard-layout";
import {
  type DashboardFavoriteDatabaseSource,
  type DashboardFavoriteDocSource,
  type DashboardFavoriteItem,
  projectDashboardFavorites,
} from "./favorites-views";
import { DashboardSection } from "./section";

const SORT_OPTIONS: readonly WorkspaceDashboardFavoritesSort[] = [
  "newest",
  "oldest",
  "title-asc",
  "title-desc",
];

function sortOptionLabel(
  sort: WorkspaceDashboardFavoritesSort,
  t: ReturnType<typeof useI18n>,
): string {
  switch (sort) {
    case "newest":
      return t["com.myoxus.common.sort.newest"]();
    case "oldest":
      return t["com.myoxus.common.sort.oldest"]();
    case "title-asc":
      return t["com.myoxus.common.sort.title-asc"]();
    case "title-desc":
      return t["com.myoxus.common.sort.title-desc"]();
  }
}

function favoriteKindLabel(
  type: FavoriteSupportTypeUnion,
  t: ReturnType<typeof useI18n>,
): string {
  switch (type) {
    case "doc":
      return t["com.myoxus.common.kind.document"]();
    case "database":
      return t["com.myoxus.common.kind.database"]();
    case "collection":
      return t["com.myoxus.common.kind.collection"]();
    case "tag":
      return t["com.myoxus.common.kind.tag"]();
    case "folder":
      return t["com.myoxus.common.kind.folder"]();
  }
}

const FavoriteDocIcon = ({ docId }: { docId: string }) => {
  const displayMeta = useService(DocDisplayMetaService);
  const Icon = useLiveData(displayMeta.icon$(docId));
  return <Icon aria-hidden />;
};

const FavoriteItemIcon = ({ item }: { item: DashboardFavoriteItem }) => {
  switch (item.type) {
    case "doc":
      return <FavoriteDocIcon docId={item.id} />;
    case "database":
      return <DatabaseIcon aria-hidden />;
    case "collection":
      return <CollectionsIcon aria-hidden />;
    case "tag":
      return <TagIcon aria-hidden />;
    case "folder":
      return <FolderIcon aria-hidden />;
  }
};

const DashboardFavoriteRow = ({ item }: { item: DashboardFavoriteItem }) => {
  const t = useI18n();
  const workbench = useService(WorkbenchService).workbench;
  const { formatDateTime } = useRegionalFormatters();
  const openItem = useCallback(() => {
    if (item.type === "doc") {
      workbench.openDoc(item.id);
      return;
    }
    workbench.open(item.route, { at: "active" });
  }, [item.id, item.route, item.type, workbench]);

  const description =
    item.timestamp != null ? (
      <MyoxusText
        component="time"
        dateTime={new Date(item.timestamp).toISOString()}
        title={formatDateTime(item.timestamp)}
        tone="secondary"
        typographySlot="body-small"
      >
        {t["com.myoxus.common.edited"]({
          time: i18nTime(item.timestamp, { relative: true }),
        })}
      </MyoxusText>
    ) : (
      <MyoxusText tone="secondary" typographySlot="body-small">
        {favoriteKindLabel(item.type, t)}
      </MyoxusText>
    );

  return (
    <NavigationLink
      component="button"
      type="button"
      label={item.title}
      description={description}
      leftSection={<FavoriteItemIcon item={item} />}
      onClick={openItem}
      data-myoxus-ui-role="workspace-home-favorite-row"
      data-favorite-id={item.id}
      data-favorite-type={item.type}
    />
  );
};

export const DashboardFavoritesSection = ({
  onSortChange,
  size,
  sort,
  workspaceName,
}: {
  onSortChange: (sort: WorkspaceDashboardFavoritesSort) => void;
  size: WorkspaceDashboardDashletSize;
  sort: WorkspaceDashboardFavoritesSort;
  workspaceName: string;
}) => {
  const t = useI18n();
  const { preferences } = useRegionalFormatters();
  const favoriteService = useService(FavoriteService);
  const docsService = useService(DocsService);
  const collectionService = useService(CollectionService);
  const tagService = useService(TagService);
  const organizeService = useService(OrganizeService);
  const workspace = useService(WorkspaceService).workspace;
  const workspaceServer = useLiveData(
    workspace.scope.get(WorkspaceServerService).server$,
  );

  const favorites = useLiveData(favoriteService.favoriteList.sortedList$);
  const favoritesLoading = useLiveData(favoriteService.favoriteList.isLoading$);
  const collectionMetas = useLiveData(collectionService.collectionMetas$);
  const tagMetas = useLiveData(tagService.tagList.tagMetas$);

  const docsMap$ = useMemo(
    () =>
      LiveData.computed((get) => {
        const records = get(docsService.list.docsMap$);
        const map = new Map<string, DashboardFavoriteDocSource>();
        for (const record of records.values()) {
          if (record.docKind$ && get(record.docKind$) !== "content") continue;
          const meta = get(record.meta$);
          map.set(record.id, {
            createDate: meta.createDate,
            id: record.id,
            title: meta.title ?? "",
            trash: meta.trash ?? false,
            updatedDate: meta.updatedDate,
          });
        }
        return map;
      }),
    [docsService],
  );
  const docsMap = useLiveData(docsMap$);

  const folderIdsKey = useMemo(
    () =>
      favorites
        .filter((favorite) => favorite.type === "folder")
        .map((favorite) => favorite.id)
        .join("\0"),
    [favorites],
  );
  const foldersMap$ = useMemo(() => {
    const ids = folderIdsKey ? folderIdsKey.split("\0") : [];
    const nodeStreams = ids.map((id) => ({
      id,
      node$: organizeService.folderTree.folderNode$(id),
    }));
    return LiveData.computed((get) => {
      const map = new Map<string, { id: string; name: string }>();
      for (const { id, node$ } of nodeStreams) {
        const node = get(node$);
        if (!node) continue;
        map.set(id, { id, name: get(node.name$) ?? "" });
      }
      return map;
    });
  }, [folderIdsKey, organizeService]);
  const foldersMap = useLiveData(foldersMap$);

  const databaseIdsKey = useMemo(
    () =>
      favorites
        .filter((favorite) => favorite.type === "database")
        .map((favorite) => favorite.id)
        .join("\0"),
    [favorites],
  );
  const [databasesMap, setDatabasesMap] = useState<
    ReadonlyMap<string, DashboardFavoriteDatabaseSource>
  >(() => new Map());
  const [databasesLoading, setDatabasesLoading] = useState(false);

  useEffect(() => {
    const databaseIds = databaseIdsKey ? databaseIdsKey.split("\0") : [];
    if (
      databaseIds.length === 0 ||
      workspace.flavour === "local" ||
      !workspaceServer
    ) {
      setDatabasesMap(new Map());
      setDatabasesLoading(false);
      return;
    }
    const controller = new AbortController();
    setDatabasesLoading(true);
    void findDatabases(workspaceServer, workspace.id, {
      databaseIds,
      first: databaseIds.length,
      signal: controller.signal,
    })
      .then((databases) => {
        if (controller.signal.aborted) return;
        setDatabasesMap(
          new Map(databases.map((database) => [database.id, database])),
        );
      })
      .catch(() => {
        if (controller.signal.aborted) return;
        setDatabasesMap(new Map());
      })
      .finally(() => {
        if (!controller.signal.aborted) {
          setDatabasesLoading(false);
        }
      });
    return () => controller.abort();
  }, [databaseIdsKey, workspace.flavour, workspace.id, workspaceServer]);

  const collectionsMap = useMemo(
    () =>
      new Map(collectionMetas.map((collection) => [collection.id, collection])),
    [collectionMetas],
  );
  const tagsMap = useMemo(
    () => new Map(tagMetas.map((tag) => [tag.id, tag])),
    [tagMetas],
  );

  const items = useMemo(
    () =>
      projectDashboardFavorites(
        favorites,
        {
          collections: collectionsMap,
          databases: databasesMap,
          docs: docsMap,
          folders: foldersMap,
          tags: tagsMap,
        },
        {
          locale: preferences.locale,
          sort,
          untitled: t["Untitled"](),
        },
      ),
    [
      collectionsMap,
      databasesMap,
      docsMap,
      favorites,
      foldersMap,
      preferences.locale,
      sort,
      t,
      tagsMap,
    ],
  );

  const [showAll, setShowAll] = useState(false);
  const limit = getDashboardDocumentLimit(size);
  const hasOverflow = items.length > limit;
  const visibleItems = showAll ? items : items.slice(0, limit);
  const loading = (favoritesLoading || databasesLoading) && items.length === 0;

  const sortMenu = (
    <Menu
      title={t["com.myoxus.common.sort"]()}
      items={SORT_OPTIONS.map((option) => (
        <MenuItem
          key={option}
          checked={sort === option}
          data-testid={`workspace-home-favorites-sort-${option}`}
          onSelect={() => onSortChange(option)}
        >
          {sortOptionLabel(option, t)}
        </MenuItem>
      ))}
    >
      <Button
        aria-label={`${t["com.myoxus.common.sort"]()}: ${sortOptionLabel(sort, t)}`}
        data-testid="workspace-home-favorites-sort-trigger"
        prefix={<SortIcon aria-hidden />}
        suffix={<ChevronDownIcon aria-hidden />}
        variant="plain"
      >
        {sortOptionLabel(sort, t)}
      </Button>
    </Menu>
  );

  return (
    <DashboardSection
      busy={loading}
      headerRight={sortMenu}
      icon={<FavoriteIcon aria-hidden />}
      scope={workspaceName}
      title={t["Favorites"]()}
      uiRole="workspace-home-favorites"
    >
      {loading ? (
        <Loading />
      ) : visibleItems.length ? (
        <>
          <Box>
            {visibleItems.map((item) => (
              <DashboardFavoriteRow
                item={item}
                key={`${item.type}:${item.id}`}
              />
            ))}
          </Box>
          {hasOverflow ? (
            <Group justify="flex-end" mt="xs">
              <Button
                data-testid="workspace-home-favorites-toggle-all"
                onClick={() => setShowAll((value) => !value)}
                variant="plain"
              >
                {showAll
                  ? t["com.myoxus.common.show-less"]()
                  : t["com.myoxus.common.show-all-count"]({
                      count: String(items.length),
                    })}
              </Button>
            </Group>
          ) : null}
        </>
      ) : (
        <Center flex={1}>
          <Box py="sm" ta="center">
            <MyoxusText typographySlot="nav">
              {t["com.myoxus.workspace-home.favorites.empty"]()}
            </MyoxusText>
            <MyoxusText mt="xs" tone="secondary" typographySlot="body-small">
              {t["com.myoxus.workspace-home.favorites.empty-description"]()}
            </MyoxusText>
          </Box>
        </Center>
      )}
    </DashboardSection>
  );
};
