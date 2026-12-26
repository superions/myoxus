// SPDX-License-Identifier: AGPL-3.0-or-later
import { getArtworkUrl } from "@myoxus/theme/artwork";

import type { DatabaseSummaryFragment } from "@myoxus/graphql";
import { DatabaseProfileKind } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { DatabaseIcon, FavoritedIcon, FavoriteIcon } from "@myoxus/icons/react";
import {
  Badge,
  EmptyState,
  ThemedImg,
  EmptyStateTitle,
  IconButton,
  ListPaginationBar,
  ListViewToolbar,
  MyoxusText,
  PageContentRail,
  SearchInput,
  Select,
  SimpleGrid,
  Stack,
  SurfaceListAction,
  SurfaceListCardHeader,
  SurfaceListItem,
  SurfaceListItemIcon,
  SurfaceListMeta,
  SurfaceListText,
} from "@myoxus/ui-facade";
import type { ReactNode } from "react";

import {
  type DatabaseInventoryScope,
  DatabaseInventoryScopeSwitcher,
} from "./inventory-scope-switcher";

export type DatabaseInventorySortValue =
  "updated-desc" | "title-asc" | "title-desc";

export function DatabaseInventory({
  canGoNext,
  emptyCta,
  favoriteIds,
  isPristine,
  onOpen,
  onPageChange,
  onPrefetch,
  onScopeChange,
  onSearchChange,
  onSortChange,
  onToggleFavorite,
  page,
  records,
  scope,
  search,
  sort,
}: {
  canGoNext: boolean;
  emptyCta: ReactNode;
  favoriteIds: ReadonlySet<string>;
  isPristine: boolean;
  onOpen: (databaseId: string) => void;
  onPageChange: (page: number) => void;
  onPrefetch?: (databaseId: string) => void;
  onScopeChange?: (scope: DatabaseInventoryScope) => void;
  onSearchChange: (search: string) => void;
  onSortChange: (sort: DatabaseInventorySortValue) => void;
  onToggleFavorite: (databaseId: string) => void;
  page: number;
  records: readonly DatabaseSummaryFragment[];
  scope?: DatabaseInventoryScope;
  search: string;
  sort: DatabaseInventorySortValue;
}) {
  const t = useI18n();
  const dateFormatter = new Intl.DateTimeFormat(t.language, {
    dateStyle: "medium",
  });

  return (
    <PageContentRail
      fill
      scroll
      spacious
      width="wide"
      data-testid="database-index"
    >
      <Stack>
        <ListViewToolbar
          search={
            <SearchInput
              aria-label={t[
                "com.myoxus.database.selector.search-placeholder"
              ]()}
              miw="15rem"
              placeholder={t[
                "com.myoxus.database.selector.search-placeholder"
              ]()}
              value={search}
              onChange={onSearchChange}
              data-testid="database-inventory-search"
            />
          }
          scope={
            scope && onScopeChange ? (
              <DatabaseInventoryScopeSwitcher
                onChange={onScopeChange}
                value={scope}
              />
            ) : undefined
          }
          sort={
            <Select
              aria-label={t["com.myoxus.database.index.sort.label"]()}
              value={sort}
              onChange={(value) =>
                value && onSortChange(value as DatabaseInventorySortValue)
              }
              data={[
                {
                  label: t["com.myoxus.database.index.sort.updated-desc"](),
                  value: "updated-desc",
                },
                {
                  label: t["com.myoxus.database.index.sort.title-asc"](),
                  value: "title-asc",
                },
                {
                  label: t["com.myoxus.database.index.sort.title-desc"](),
                  value: "title-desc",
                },
              ]}
              data-testid="database-inventory-sort"
            />
          }
        />

        {records.length ? (
          <SimpleGrid
            cols={{ base: 1, md: 2, xl: 3 }}
            aria-label={t["com.myoxus.database.index.list-label"]()}
            data-testid="database-inventory-grid"
          >
            {records.map((database) => {
              const favorite = favoriteIds.has(database.id);
              const prefetchCard = onPrefetch
                ? () => onPrefetch(database.id)
                : undefined;
              return (
                <SurfaceListItem
                  key={database.id}
                  appearance="card"
                  density="card"
                  fullHeight
                  layout="column"
                  onMouseEnter={prefetchCard}
                  onFocus={prefetchCard}
                  data-testid="database-list-row"
                >
                  <SurfaceListCardHeader>
                    <SurfaceListAction
                      onClick={() => onOpen(database.id)}
                      aria-label={database.title}
                      data-testid={`database-open-${database.id}`}
                    >
                      <SurfaceListItemIcon>
                        <DatabaseIcon />
                      </SurfaceListItemIcon>
                      <SurfaceListText
                        kind="card-title"
                        lineClamp={2}
                        truncate={false}
                      >
                        {database.title}
                      </SurfaceListText>
                    </SurfaceListAction>
                    <IconButton
                      icon={favorite ? <FavoritedIcon /> : <FavoriteIcon />}
                      tooltip={
                        favorite
                          ? t["com.myoxus.favoritePageOperation.remove"]()
                          : t["com.myoxus.favoritePageOperation.add"]()
                      }
                      aria-pressed={favorite}
                      onClick={() => onToggleFavorite(database.id)}
                      data-testid={`database-favorite-${database.id}`}
                    />
                  </SurfaceListCardHeader>
                  {database.description ? (
                    <SurfaceListText
                      kind="description"
                      lineClamp={2}
                      truncate={false}
                    >
                      {database.description}
                    </SurfaceListText>
                  ) : null}
                  <SurfaceListMeta layout="card">
                    <Badge tone="neutral">
                      {database.profileKind === DatabaseProfileKind.Project
                        ? t["com.myoxus.database.template.profile.project"]()
                        : t["com.myoxus.database.template.profile.database"]()}
                    </Badge>
                    <MyoxusText tone="secondary" typographySlot="body-small">
                      {t["com.myoxus.database.index.meta"]({
                        fields: String(database.fieldCount),
                        rows: String(database.rowCount),
                        views: String(database.viewCount),
                      })}
                    </MyoxusText>
                    <MyoxusText tone="secondary" typographySlot="body-small">
                      {t["com.myoxus.workspace-pages.meta.updated"]({
                        date: dateFormatter.format(
                          new Date(database.updatedAt),
                        ),
                      })}
                    </MyoxusText>
                  </SurfaceListMeta>
                </SurfaceListItem>
              );
            })}
          </SimpleGrid>
        ) : (
          <EmptyState
            media={
              <ThemedImg fluid alt="" lightSrc={getArtworkUrl("database")} />
            }
            title={
              <EmptyStateTitle icon={<DatabaseIcon />}>
                {isPristine
                  ? t["com.myoxus.database.index.empty-title"]()
                  : t["com.myoxus.database.selector.empty-title"]()}
              </EmptyStateTitle>
            }
            description={
              isPristine
                ? t["com.myoxus.database.index.empty-description"]()
                : t["com.myoxus.database.index.no-results-description"]()
            }
            cta={isPristine ? emptyCta : undefined}
            data-testid={
              isPristine
                ? "database-inventory-empty"
                : "database-inventory-no-results"
            }
          />
        )}

        {page > 0 || canGoNext ? (
          <ListPaginationBar
            mode="step"
            canGoPrevious={page > 0}
            previousLabel={t["common.previous"]()}
            onPrevious={() => onPageChange(Math.max(0, page - 1))}
            pageLabel={t["com.myoxus.database.index.page"]({
              page: String(page + 1),
            })}
            canGoNext={canGoNext}
            nextLabel={t["common.next"]()}
            onNext={() => onPageChange(page + 1)}
          />
        ) : null}
      </Stack>
    </PageContentRail>
  );
}
