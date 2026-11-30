// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalFormatters } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { getSearchResultsPath } from "@myoxus/core/desktop/route-paths";
import { toDocSearchParams } from "@myoxus/core/modules/navigation";
import {
  databaseRoute,
  databaseRowRoute,
} from "@myoxus/core/modules/quicksearch/impls/database-discovery";
import {
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchLink,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { DatabaseTableViewIcon, DocsIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import {
  Alert,
  Badge,
  Box,
  Button,
  Checkbox,
  EmptyState,
  Group,
  ListPaginationBar,
  ListViewToolbar,
  Loading,
  MyoxusText,
  MyoxusTitle,
  PageContentRail,
  SearchInput,
  Select,
  Stack,
  SurfaceList,
  SurfaceListItem,
  SurfaceListItemFrame,
  SurfaceListItemIcon,
  SurfaceListItemMain,
  SurfaceListMeta,
  SurfaceListSpacer,
  SurfaceListText,
  ThemedImg,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitle,
} from "@myoxus/ui-facade";
import { useEffect, useId, useState } from "react";
import { useSearchParams } from "react-router";

import { useSearchResults } from "./use-search-results";

function documentExcerpt(text: string | undefined, query: string) {
  // The existing search response may contain a complete plain-text document.
  // Bound presentation only; do not hydrate summaries or change source matching.
  const normalized = (text ?? "").replace(/\s+/gu, " ").trim();
  const match = normalized
    .toLocaleLowerCase()
    .indexOf(query.trim().toLocaleLowerCase());
  let start = Math.max(0, match - 80);
  const wordBoundary = normalized.indexOf(" ", start);
  if (start > 0 && wordBoundary >= 0 && wordBoundary < match)
    start = wordBoundary + 1;
  const excerpt = normalized.slice(start, start + 260);
  return `${start ? "…" : ""}${excerpt}${start + 260 < normalized.length ? "…" : ""}`;
}

type LoadedOrder = "source" | "asc" | "desc" | "updated-desc" | "updated-asc";

function sortLoaded<T extends { title?: string | null; updatedAt?: string }>(
  items: T[],
  order: LoadedOrder,
  locale: string,
  untitled: string,
) {
  // Sorting is a stable view of loaded hits; it never changes source paging.
  if (order === "source") return items;
  return [...items].sort((a, b) => {
    if (order === "updated-asc" || order === "updated-desc") {
      const aTime = Date.parse(a.updatedAt ?? "");
      const bTime = Date.parse(b.updatedAt ?? "");
      if (!Number.isFinite(aTime)) return Number.isFinite(bTime) ? 1 : 0;
      if (!Number.isFinite(bTime)) return -1;
      return (aTime - bTime) * (order === "updated-asc" ? 1 : -1);
    }
    return (
      (a.title || untitled).localeCompare(b.title || untitled, locale) *
      (order === "asc" ? 1 : -1)
    );
  });
}

export const Component = () => {
  const t = useI18n();
  const { formatDateTime } = useRegionalFormatters();
  const headingId = useId();
  const workbench = useService(WorkbenchService).workbench;
  const [params] = useSearchParams();
  const query = params.get("q") ?? "";
  const [input, setInput] = useState(query);
  const [showExcerpt, setShowExcerpt] = useState(true);
  const [showParent, setShowParent] = useState(true);
  const [order, setOrder] = useState<LoadedOrder>("source");
  useEffect(() => setInput(query), [query]);
  const sources = useSearchResults(query.trim());
  const title = t["com.myoxus.search.results.title"]();
  const documents = sortLoaded(
    sources.documents.items,
    order,
    t.language,
    t["Untitled"](),
  );
  const databases = sortLoaded(
    sources.databases.items,
    order,
    t.language,
    t["Untitled"](),
  );
  const rows = sortLoaded(
    sources.rows.items,
    order,
    t.language,
    t["Untitled"](),
  );
  const modificationDate = (value?: string) =>
    value && Number.isFinite(Date.parse(value)) ? (
      <MyoxusText
        component="time"
        dateTime={value}
        tone="secondary"
        typographySlot="body-small"
      >
        {t["com.myoxus.workspace-pages.meta.updated"]({
          date: formatDateTime(value),
        })}
      </MyoxusText>
    ) : undefined;
  const groups = [
    {
      id: "documents",
      title: t["Documents"](),
      state: sources.documents,
      content: documents.map((hit) => {
        const hitTitle = hit.title || t["Untitled"]();
        const excerpt = showExcerpt
          ? documentExcerpt(hit.blockContent, query) || undefined
          : undefined;
        return (
          <SurfaceListItemFrame
            key={hit.docId}
            aria-label={hitTitle}
            component={WorkbenchLink}
            to={`/${encodeURIComponent(hit.docId)}${hit.blockId ? `?${toDocSearchParams({ blockIds: [hit.blockId] })}` : ""}`}
          >
            <SurfaceListItem
              component="div"
              density="compact"
              interactive
              layout="row"
              role="presentation"
            >
              <SurfaceListItemIcon>
                <DocsIcon />
              </SurfaceListItemIcon>
              <SurfaceListItemMain grow>
                <SurfaceListText kind="title">{hitTitle}</SurfaceListText>
                {excerpt ? (
                  <SurfaceListText kind="description">
                    {excerpt}
                  </SurfaceListText>
                ) : null}
              </SurfaceListItemMain>
              <SurfaceListSpacer />
              {hit.updatedAt ? (
                <SurfaceListMeta layout="inline">
                  {modificationDate(hit.updatedAt)}
                </SurfaceListMeta>
              ) : null}
            </SurfaceListItem>
          </SurfaceListItemFrame>
        );
      }),
    },
    {
      id: "databases",
      title: t["com.myoxus.database.index.title"](),
      state: sources.databases,
      content: databases.map((hit) => {
        const hitTitle = hit.title || t["Untitled"]();
        return (
          <SurfaceListItemFrame
            key={hit.id}
            aria-label={hitTitle}
            component={WorkbenchLink}
            to={databaseRoute(hit.id)}
          >
            <SurfaceListItem
              component="div"
              density="compact"
              interactive
              layout="row"
              role="presentation"
            >
              <SurfaceListItemIcon>
                <DatabaseTableViewIcon />
              </SurfaceListItemIcon>
              <SurfaceListItemMain grow>
                <SurfaceListText kind="title">{hitTitle}</SurfaceListText>
              </SurfaceListItemMain>
              <SurfaceListSpacer />
              {hit.updatedAt ? (
                <SurfaceListMeta layout="inline">
                  {modificationDate(hit.updatedAt)}
                </SurfaceListMeta>
              ) : null}
            </SurfaceListItem>
          </SurfaceListItemFrame>
        );
      }),
    },
    {
      id: "rows",
      title: t["com.myoxus.database.rows.title"](),
      state: sources.rows,
      content: rows.map((hit) => {
        const hitTitle = hit.title || t["Untitled"]();
        return (
          <SurfaceListItemFrame
            key={`${hit.databaseId}:${hit.rowId}`}
            aria-label={hitTitle}
            component={WorkbenchLink}
            to={databaseRowRoute(hit.databaseId, hit.rowId)}
          >
            <SurfaceListItem
              component="div"
              density="compact"
              interactive
              layout="row"
              role="presentation"
            >
              <SurfaceListItemIcon>
                <DatabaseTableViewIcon />
              </SurfaceListItemIcon>
              <SurfaceListItemMain grow>
                <SurfaceListText kind="title">{hitTitle}</SurfaceListText>
                {showParent && hit.parentTitle ? (
                  <SurfaceListText kind="description">
                    {hit.parentTitle}
                  </SurfaceListText>
                ) : null}
              </SurfaceListItemMain>
              <SurfaceListSpacer />
              {hit.updatedAt ? (
                <SurfaceListMeta layout="inline">
                  {modificationDate(hit.updatedAt)}
                </SurfaceListMeta>
              ) : null}
            </SurfaceListItem>
          </SurfaceListItemFrame>
        );
      }),
    },
  ];
  return (
    <>
      <ViewTitle title={title} />
      <ViewIcon icon="allDocs" />
      <ViewHeader>
        <WorkbenchHeaderFrame
          title={<WorkbenchHeaderTitle>{title}</WorkbenchHeaderTitle>}
        />
      </ViewHeader>
      <ViewBody>
        <PageContentRail fill scroll spacious width="wide">
          <Stack gap="lg">
            <Box
              component="form"
              onSubmit={(event) => {
                event.preventDefault();
                workbench.open(getSearchResultsPath(input), { at: "active" });
              }}
            >
              <ListViewToolbar
                search={
                  <Group gap="xs" wrap="nowrap">
                    <SearchInput
                      aria-label={t["com.myoxus.common.search"]()}
                      placeholder={t["com.myoxus.common.search"]()}
                      value={input}
                      onChange={setInput}
                      onClear={() => {
                        setInput("");
                        workbench.open(getSearchResultsPath(""), {
                          at: "active",
                        });
                      }}
                    />
                    <Button type="submit" variant="primary">
                      {t["com.myoxus.common.search"]()}
                    </Button>
                  </Group>
                }
                filters={
                  <>
                    <Checkbox
                      checked={showExcerpt}
                      onChange={(_, checked) => setShowExcerpt(checked)}
                      label={t["com.myoxus.common.summary"]()}
                    />
                    <Checkbox
                      checked={showParent}
                      onChange={(_, checked) => setShowParent(checked)}
                      label={t["com.myoxus.search.results.parent-name"]()}
                    />
                  </>
                }
                sort={
                  <Select
                    contentSized
                    aria-label={t["com.myoxus.search.results.sort-loaded"]()}
                    value={order}
                    onChange={(value) => {
                      if (
                        value === "source" ||
                        value === "asc" ||
                        value === "desc" ||
                        value === "updated-desc" ||
                        value === "updated-asc"
                      )
                        setOrder(value);
                    }}
                    data={[
                      {
                        value: "source",
                        label: t["com.myoxus.search.results.source-order"](),
                      },
                      {
                        value: "updated-desc",
                        label:
                          t["com.myoxus.templates.library.sort.updated-desc"](),
                      },
                      {
                        value: "updated-asc",
                        label:
                          t["com.myoxus.templates.library.sort.updated-asc"](),
                      },
                      {
                        value: "asc",
                        label: t["com.myoxus.database.index.sort.title-asc"](),
                      },
                      {
                        value: "desc",
                        label: t["com.myoxus.database.index.sort.title-desc"](),
                      },
                    ]}
                  />
                }
              />
            </Box>
            <MyoxusText tone="secondary" typographySlot="body-small">
              {t["com.myoxus.search.results.sort-loaded-hint"]()}
            </MyoxusText>
            {!query.trim() ? (
              <EmptyState
                media={
                  <ThemedImg alt="" fluid lightSrc={getArtworkUrl("search")} />
                }
                title={t["com.myoxus.search.results.empty-query"]()}
              />
            ) : (
              groups.map((group) => (
                <Stack
                  component="section"
                  key={group.id}
                  aria-labelledby={`${headingId}-${group.id}`}
                  data-testid={`search-${group.id}`}
                  gap="sm"
                >
                  <Group gap="xs" align="center">
                    <MyoxusTitle
                      order={3}
                      id={`${headingId}-${group.id}`}
                      typographySlot="section-title"
                    >
                      {group.title}
                    </MyoxusTitle>
                    <Badge tone="neutral" aria-live="polite">
                      {t["com.myoxus.search.results.loaded"]({
                        loaded: new Intl.NumberFormat(t.language).format(
                          group.state.items.length,
                        ),
                      })}
                    </Badge>
                  </Group>
                  {group.state.loading && !group.state.items.length ? (
                    <Loading />
                  ) : null}
                  {!group.state.loading &&
                  !group.state.error &&
                  !group.state.items.length ? (
                    <MyoxusText tone="secondary" typographySlot="body-small">
                      {t["com.myoxus.cmdk.no-results"]()}
                    </MyoxusText>
                  ) : null}
                  {group.state.items.length > 0 ? (
                    <Box component="nav" aria-label={group.title}>
                      <SurfaceList label={group.title}>
                        {group.content}
                      </SurfaceList>
                    </Box>
                  ) : null}
                  {group.state.error ? (
                    <Alert title={t["com.myoxus.common.operation-failed"]()}>
                      <Button onClick={group.state.retry}>
                        {t["Retry"]()}
                      </Button>
                    </Alert>
                  ) : null}
                  {group.state.hasMore &&
                  group.state.items.length > 0 &&
                  !group.state.error ? (
                    <ListPaginationBar
                      mode="loadMore"
                      hasMore={group.state.hasMore}
                      loading={group.state.loading}
                      loadMoreLabel={t[
                        "com.myoxus.history.confirm-restore-modal.load-more"
                      ]()}
                      onLoadMore={group.state.loadMore}
                    />
                  ) : null}
                </Stack>
              ))
            )}
          </Stack>
        </PageContentRail>
      </ViewBody>
    </>
  );
};
