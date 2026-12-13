// SPDX-License-Identifier: AGPL-3.0-or-later

import * as EXP from "@myoxus/core/components/explorer/pages-view";
import { useRegionalFormatters } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { getSearchResultsPath } from "@myoxus/core/desktop/route-paths";
import { CollectionRulesService } from "@myoxus/core/modules/collection-rules";
import type { FilterParams } from "@myoxus/core/modules/collection-rules/types";
import { DocsService } from "@myoxus/core/modules/doc";
import { HighlightText } from "@myoxus/core/modules/quicksearch";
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
import { DatabaseTableViewIcon } from "@myoxus/icons/react";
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
  HeaderMenuButton,
  ListPaginationBar,
  ListViewToolbar,
  Loading,
  MyoxusSegmentedControl,
  MyoxusText,
  PageContentRail,
  SearchInput,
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
  Tooltip,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitle,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router";

import { useSearchResults } from "./use-search-results";

const SEARCH_EXPLORER_FILTERS: FilterParams[] = [
  { key: "trash", method: "is", type: "system", value: "false" },
  { key: "template", method: "is", type: "system", value: "false" },
];

type ResultKind = "documents" | "databases" | "rows";
type DocGroup = { items: string[]; key: string };

const STRUCTURED_OPERATOR_TOKEN_RE =
  /\b(tag|folder|status|type|alias):(?:"([^"]*)"|(\S+))/giu;

export const SEARCH_OPERATOR_HINTS = [
  {
    id: "tag",
    prefix: "tag:",
    hintKey: "com.myoxus.search.operators.tag-hint",
  },
  {
    id: "folder",
    prefix: "folder:",
    hintKey: "com.myoxus.search.operators.folder-hint",
  },
  {
    id: "status",
    prefix: "status:",
    hintKey: "com.myoxus.search.operators.status-hint",
  },
  {
    id: "type",
    prefix: "type:",
    hintKey: "com.myoxus.search.operators.type-hint",
  },
  {
    id: "alias",
    prefix: "alias:",
    hintKey: "com.myoxus.search.operators.alias-hint",
  },
] as const;

/**
 * Strips structured filter operators (`tag:`, `folder:`, `status:`, `type:`,
 * `alias:`) so UI highlighting targets the meaningful query terms rather than
 * operator syntax. Falls back to `alias:` values when no free-text terms exist.
 */
export function extractSearchHighlightQuery(rawQuery: string): string {
  const aliasValues: string[] = [];
  const remainder = rawQuery
    .replace(
      STRUCTURED_OPERATOR_TOKEN_RE,
      (_match, key: string, quoted?: string, bare?: string) => {
        const value = (quoted ?? bare ?? "").trim();
        if (key.toLocaleLowerCase() === "alias" && value) {
          aliasValues.push(value);
        }
        return " ";
      },
    )
    .replace(/\s+/gu, " ")
    .trim();
  if (remainder) return remainder;
  return aliasValues.join(" ");
}

/** Appends a structured operator prefix cleanly to the search input string. */
export function appendSearchOperator(
  currentInput: string,
  operatorPrefix: string,
): string {
  const trimmedEnd = currentInput.trimEnd();
  if (!trimmedEnd) return operatorPrefix;
  if (trimmedEnd.endsWith(operatorPrefix)) return trimmedEnd;
  return `${trimmedEnd} ${operatorPrefix}`;
}

export function documentExcerpt(text: string | undefined, query: string) {
  // Server search already returns bounded snippets; keep presentation bounded
  // and centered on free-text matches without ever injecting raw HTML.
  const normalized = (text ?? "").replace(/\s+/gu, " ").trim();
  if (!normalized) return "";
  const lower = normalized.toLocaleLowerCase();
  const trimmedQuery = extractSearchHighlightQuery(query)
    .trim()
    .toLocaleLowerCase();
  let match = trimmedQuery ? lower.indexOf(trimmedQuery) : -1;
  if (match === -1 && trimmedQuery) {
    const tokens = trimmedQuery
      .split(/\s+/u)
      .map((token) => token.replace(/^"+|"+$/gu, ""))
      .filter(
        (token) =>
          token.length > 0 &&
          token !== "or" &&
          !(token.startsWith("-") && token.length > 1),
      );
    for (const token of tokens) {
      const idx = lower.indexOf(token);
      if (idx !== -1 && (match === -1 || idx < match)) {
        match = idx;
      }
    }
  }
  // Keep lead-in short so single-line List View previews do not clip the match
  // behind CSS ellipsis before the first highlighted token.
  let start = match === -1 ? 0 : Math.max(0, match - 24);
  const wordBoundary = normalized.indexOf(" ", start);
  if (start > 0 && wordBoundary >= 0 && wordBoundary < match)
    start = wordBoundary + 1;
  const excerpt = normalized.slice(start, start + 260);
  return `${start ? "…" : ""}${excerpt}${start + 260 < normalized.length ? "…" : ""}`;
}

/**
 * Workspace search results page recycling the shared All-Content Explorer
 * (`DocsExplorer`, `ViewToggle`, `ExplorerDisplayMenu`) for document hits
 * analogous to `TagDetailInventory`, with search-term highlighting across
 * document titles/excerpts as well as Databases and Database Rows tabs.
 */
export const Component = () => {
  const t = useI18n();
  const { formatDateTime } = useRegionalFormatters();
  const workbench = useService(WorkbenchService).workbench;
  const collectionRules = useService(CollectionRulesService);
  const docsService = useService(DocsService);
  const [params] = useSearchParams();
  const query = params.get("q") ?? "";
  const trimmedQuery = query.trim();
  const highlightQuery = useMemo(
    () => extractSearchHighlightQuery(trimmedQuery),
    [trimmedQuery],
  );
  const [input, setInput] = useState(query);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const [showRowExcerpt, setShowRowExcerpt] = useState(true);
  const [showParent, setShowParent] = useState(true);
  const [selectedKind, setSelectedKind] = useState<{
    query: string;
    kind: ResultKind;
  } | null>(null);

  useEffect(() => setInput(query), [query]);

  const handleInsertOperator = useCallback((prefix: string) => {
    setInput((prev) => appendSearchOperator(prev, prefix));
    queueMicrotask(() => {
      const el = searchInputRef.current;
      if (!el) return;
      el.focus();
      const len = el.value.length;
      el.setSelectionRange(len, len);
    });
  }, []);

  const sources = useSearchResults(trimmedQuery);
  const opts = EXP.useAllDocsOptions("searchResults");
  const pref = opts.displayPreference;
  const [ctx] = useState(() => EXP.createDocExplorerContext(pref));

  useEffect(() => ctx.displayPreference$.next(pref), [ctx, pref]);
  useEffect(() => {
    const onEsc = (ev: KeyboardEvent) => {
      if (ev.key !== "Escape") return;
      ctx.selectMode$?.next(false);
      ctx.selectedDocIds$.next([]);
      ctx.selectedItemKeys$.next([]);
      ctx.prevCheckAnchorId$?.next(null);
    };
    document.addEventListener("keydown", onEsc);
    return () => document.removeEventListener("keydown", onEsc);
  }, [ctx]);

  // Only watch CollectionRules when the user opts into grouping/ordering via
  // ExplorerDisplayMenu; otherwise preserve authoritative server relevance order.
  const useExplorerRules = Boolean(pref.groupBy || pref.orderBy);
  const [rawGroups, setRawGroups] = useState<DocGroup[]>([]);
  useEffect(() => {
    if (!useExplorerRules) {
      setRawGroups([]);
      return;
    }
    const sub = collectionRules
      .watch({
        filters: SEARCH_EXPLORER_FILTERS,
        groupBy: pref.groupBy,
        orderBy: pref.orderBy,
      })
      .subscribe({ error: console.error, next: (r) => setRawGroups(r.groups) });
    return () => sub.unsubscribe();
  }, [collectionRules, pref.groupBy, pref.orderBy, useExplorerRules]);

  const rawDocumentHits = sources.documents.items;
  const { documentHits, searchContext } = useMemo(() => {
    const visibleHits: typeof rawDocumentHits = [];
    const hitsByDocId = new Map<string, EXP.ExplorerSearchHitContext>();
    for (const hit of rawDocumentHits) {
      const effectiveKind =
        hit.docKind ??
        (typeof docsService.resolveDocKind === "function"
          ? docsService.resolveDocKind(hit.docId)
          : undefined);
      const isDatabaseRow = effectiveKind === "database_row";
      const rowContext = isDatabaseRow
        ? hit.databaseContexts?.find(
            (ctx) => ctx.referenceKind === "RowContentDocument",
          )
        : undefined;
      // Match QuickSearch (`DocsQuickSearchSession`): never expose orphan or
      // detached `database_row` hits lacking an owning row route.
      if (isDatabaseRow && !rowContext) {
        continue;
      }
      visibleHits.push(hit);
      if (trimmedQuery) {
        const contextLabel = rowContext
          ? rowContext.rowTitle &&
            rowContext.rowTitle !== rowContext.databaseTitle
            ? `${rowContext.databaseTitle} · ${rowContext.rowTitle}`
            : rowContext.databaseTitle || rowContext.rowTitle
          : undefined;
        hitsByDocId.set(hit.docId, {
          blockId: hit.blockId,
          contextLabel,
          excerpt:
            documentExcerpt(hit.blockContent, highlightQuery) || undefined,
          isDatabaseRow,
          route: rowContext
            ? databaseRowRoute(rowContext.databaseId, rowContext.rowId)
            : undefined,
          title: hit.title,
          updatedAt: hit.updatedAt,
        });
      }
    }
    return {
      documentHits: visibleHits,
      searchContext: trimmedQuery
        ? { hitsByDocId, query: highlightQuery }
        : null,
    };
  }, [docsService, highlightQuery, rawDocumentHits, trimmedQuery]);

  useEffect(() => {
    ctx.searchContext$?.next(searchContext);
  }, [ctx, searchContext]);

  const visibleDocGroups = useMemo<DocGroup[]>(() => {
    if (documentHits.length === 0) return [];
    const hitIds = documentHits.map((hit) => hit.docId);
    if (!useExplorerRules) {
      return [{ items: hitIds, key: "search-results" }];
    }
    const hitSet = new Set(hitIds);
    const placed = new Set<string>();
    const grouped = rawGroups
      .map((group) => {
        const items = group.items.filter((id) => {
          if (!hitSet.has(id)) return false;
          placed.add(id);
          return true;
        });
        return { ...group, items };
      })
      .filter((group) => group.items.length > 0);
    const unhydrated = hitIds.filter((id) => !placed.has(id));
    if (unhydrated.length > 0) {
      grouped.push({ items: unhydrated, key: "other" });
    }
    return grouped;
  }, [documentHits, rawGroups, useExplorerRules]);

  useEffect(() => {
    ctx.groups$.next(visibleDocGroups);
  }, [ctx, visibleDocGroups]);

  const docCount = documentHits.length;
  const dbCount = sources.databases.items.length;
  const rowCount = sources.rows.items.length;

  const explicitKind =
    selectedKind && selectedKind.query === trimmedQuery
      ? selectedKind.kind
      : null;
  const effectiveKind: ResultKind =
    explicitKind ??
    (docCount > 0 || sources.documents.loading || sources.documents.error
      ? "documents"
      : dbCount > 0
        ? "databases"
        : rowCount > 0
          ? "rows"
          : "documents");

  const title = t["com.myoxus.search.results.title"]();
  const kindLabel = (label: string, count: number) =>
    `${label} · ${new Intl.NumberFormat(t.language).format(count)}`;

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

  const renderDocuments = () => {
    const state = sources.documents;
    if (state.loading && documentHits.length === 0) {
      return <Loading />;
    }
    if (state.error && documentHits.length === 0) {
      return (
        <Alert title={t["com.myoxus.common.operation-failed"]()}>
          <Button onClick={state.retry}>{t["Retry"]()}</Button>
        </Alert>
      );
    }
    if (!state.loading && !state.error && documentHits.length === 0) {
      return (
        <EmptyState
          media={<ThemedImg alt="" fluid lightSrc={getArtworkUrl("search")} />}
          title={t["com.myoxus.cmdk.no-results"]()}
        />
      );
    }
    return (
      <Stack data-testid="search-documents" miw={0} w="100%">
        <EXP.DocsExplorer listScrollOwner="parent" measuredCards />
        {state.error ? (
          <Alert title={t["com.myoxus.common.operation-failed"]()}>
            <Button onClick={state.retry}>{t["Retry"]()}</Button>
          </Alert>
        ) : null}
        {state.hasMore && documentHits.length > 0 && !state.error ? (
          <ListPaginationBar
            mode="loadMore"
            hasMore={state.hasMore}
            loading={state.loading}
            loadMoreLabel={t[
              "com.myoxus.history.confirm-restore-modal.load-more"
            ]()}
            onLoadMore={state.loadMore}
          />
        ) : null}
      </Stack>
    );
  };

  const renderDatabases = () => {
    const state = sources.databases;
    if (state.loading && state.items.length === 0) {
      return <Loading />;
    }
    if (state.error && state.items.length === 0) {
      return (
        <Alert title={t["com.myoxus.common.operation-failed"]()}>
          <Button onClick={state.retry}>{t["Retry"]()}</Button>
        </Alert>
      );
    }
    if (!state.loading && !state.error && state.items.length === 0) {
      return (
        <EmptyState
          media={<ThemedImg alt="" fluid lightSrc={getArtworkUrl("search")} />}
          title={t["com.myoxus.cmdk.no-results"]()}
        />
      );
    }
    return (
      <Stack data-testid="search-databases" miw={0} w="100%">
        <Box
          component="nav"
          aria-label={t["com.myoxus.database.index.title"]()}
        >
          <SurfaceList label={t["com.myoxus.database.index.title"]()}>
            {state.items.map((hit) => {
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
                      <SurfaceListText kind="title">
                        <HighlightText
                          text={hitTitle}
                          highlight={highlightQuery}
                          truncate={false}
                        />
                      </SurfaceListText>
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
            })}
          </SurfaceList>
        </Box>
        {state.error ? (
          <Alert title={t["com.myoxus.common.operation-failed"]()}>
            <Button onClick={state.retry}>{t["Retry"]()}</Button>
          </Alert>
        ) : null}
        {state.hasMore && state.items.length > 0 && !state.error ? (
          <ListPaginationBar
            mode="loadMore"
            hasMore={state.hasMore}
            loading={state.loading}
            loadMoreLabel={t[
              "com.myoxus.history.confirm-restore-modal.load-more"
            ]()}
            onLoadMore={state.loadMore}
          />
        ) : null}
      </Stack>
    );
  };

  const renderRows = () => {
    const state = sources.rows;
    if (state.loading && state.items.length === 0) {
      return <Loading />;
    }
    if (state.error && state.items.length === 0) {
      return (
        <Alert title={t["com.myoxus.common.operation-failed"]()}>
          <Button onClick={state.retry}>{t["Retry"]()}</Button>
        </Alert>
      );
    }
    if (!state.loading && !state.error && state.items.length === 0) {
      return (
        <EmptyState
          media={<ThemedImg alt="" fluid lightSrc={getArtworkUrl("search")} />}
          title={t["com.myoxus.cmdk.no-results"]()}
        />
      );
    }
    return (
      <Stack data-testid="search-rows" miw={0} w="100%">
        <Box component="nav" aria-label={t["com.myoxus.database.rows.title"]()}>
          <SurfaceList label={t["com.myoxus.database.rows.title"]()}>
            {state.items.map((hit) => {
              const hitTitle = hit.title || t["Untitled"]();
              const normalizedSnippet = showRowExcerpt
                ? (hit.snippet ?? "").replace(/\s+/gu, " ").trim()
                : "";
              const plainSnippet = normalizedSnippet
                .replace(/<\/?b>/gu, "")
                .trim();
              const rowSnippet =
                normalizedSnippet && plainSnippet !== hitTitle
                  ? normalizedSnippet
                  : undefined;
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
                      <SurfaceListText kind="title">
                        <HighlightText
                          text={hitTitle}
                          highlight={highlightQuery}
                          truncate={false}
                        />
                      </SurfaceListText>
                      {rowSnippet ? (
                        <SurfaceListText kind="description">
                          <HighlightText
                            text={rowSnippet}
                            highlight={highlightQuery}
                            truncate={false}
                          />
                        </SurfaceListText>
                      ) : null}
                      {showParent && hit.parentTitle ? (
                        <SurfaceListText kind="description">
                          <HighlightText
                            text={hit.parentTitle}
                            highlight={highlightQuery}
                            truncate={false}
                          />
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
            })}
          </SurfaceList>
        </Box>
        {state.error ? (
          <Alert title={t["com.myoxus.common.operation-failed"]()}>
            <Button onClick={state.retry}>{t["Retry"]()}</Button>
          </Alert>
        ) : null}
        {state.hasMore && state.items.length > 0 && !state.error ? (
          <ListPaginationBar
            mode="loadMore"
            hasMore={state.hasMore}
            loading={state.loading}
            loadMoreLabel={t[
              "com.myoxus.history.confirm-restore-modal.load-more"
            ]()}
            onLoadMore={state.loadMore}
          />
        ) : null}
      </Stack>
    );
  };

  return (
    <EXP.DocExplorerContext.Provider value={ctx}>
      <ViewTitle title={title} />
      <ViewIcon icon="allDocs" />
      <ViewHeader>
        <WorkbenchHeaderFrame
          left={
            effectiveKind === "documents" ? (
              <EXP.ViewToggle
                onViewChange={(view) => {
                  if (view !== "graph") opts.setViewMode(view);
                }}
                view={opts.viewMode}
              />
            ) : undefined
          }
          right={
            effectiveKind === "documents" ? (
              <HeaderMenuButton
                ariaLabel={t["com.myoxus.common.open-menu"]()}
                data-testid="search-results-display-menu-trigger"
                items={
                  <EXP.ExplorerDisplayMenu
                    displayPreference={pref}
                    onDisplayPreferenceChange={opts.setDisplayPreference}
                  />
                }
              />
            ) : undefined
          }
          title={<WorkbenchHeaderTitle>{title}</WorkbenchHeaderTitle>}
        />
      </ViewHeader>
      <ViewBody>
        <PageContentRail
          data-myoxus-ui-role="search-results-content-rail"
          fill
          width="wide"
        >
          <Stack
            component="section"
            data-myoxus-ui-role="search-results-body-stack"
            flex="1 1 auto"
            mih={0}
            miw={0}
            w="100%"
          >
            <Box
              component="form"
              onSubmit={(event) => {
                event.preventDefault();
                workbench.open(getSearchResultsPath(input), { at: "active" });
              }}
            >
              <ListViewToolbar
                scope={
                  trimmedQuery ? (
                    <MyoxusSegmentedControl
                      aria-label={title}
                      data={[
                        {
                          label: kindLabel(
                            t["com.myoxus.workspace-pages.kind.documents"](),
                            docCount,
                          ),
                          value: "documents",
                        },
                        {
                          label: kindLabel(
                            t["com.myoxus.database.index.title"](),
                            dbCount,
                          ),
                          value: "databases",
                        },
                        {
                          label: kindLabel(
                            t["com.myoxus.database.rows.title"](),
                            rowCount,
                          ),
                          value: "rows",
                        },
                      ]}
                      data-myoxus-ui-role="search-results-kind"
                      layout="inline"
                      onChange={(next) => {
                        if (
                          next === "documents" ||
                          next === "databases" ||
                          next === "rows"
                        ) {
                          setSelectedKind({ kind: next, query: trimmedQuery });
                        }
                      }}
                      value={effectiveKind}
                    />
                  ) : undefined
                }
                search={
                  <Group gap="xs" wrap="nowrap">
                    <SearchInput
                      ref={searchInputRef}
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
                  trimmedQuery && effectiveKind === "rows" ? (
                    <>
                      <Checkbox
                        checked={showRowExcerpt}
                        onChange={(_, checked) => setShowRowExcerpt(checked)}
                        label={t["com.myoxus.common.summary"]()}
                      />
                      <Checkbox
                        checked={showParent}
                        onChange={(_, checked) => setShowParent(checked)}
                        label={t["com.myoxus.search.results.parent-name"]()}
                      />
                    </>
                  ) : undefined
                }
              />
              <Group wrap="wrap" mt="xs" data-testid="search-operator-hints">
                <MyoxusText tone="secondary" typographySlot="body-small">
                  {t["com.myoxus.search.operators.label"]()}
                </MyoxusText>
                {SEARCH_OPERATOR_HINTS.map((operator) => (
                  <Tooltip key={operator.id} content={t[operator.hintKey]()}>
                    <Badge
                      component="button"
                      type="button"
                      tone="neutral"
                      aria-label={t[operator.hintKey]()}
                      onClick={() => handleInsertOperator(operator.prefix)}
                      data-testid={`search-operator-${operator.id}`}
                    >
                      {operator.prefix}
                    </Badge>
                  </Tooltip>
                ))}
              </Group>
            </Box>
            <Box
              data-myoxus-ui-role="search-results-viewport"
              display="flex"
              flex="1 1 auto"
              mih={0}
              miw={0}
              w="100%"
            >
              {!trimmedQuery ? (
                <EmptyState
                  media={
                    <ThemedImg
                      alt=""
                      fluid
                      lightSrc={getArtworkUrl("search")}
                    />
                  }
                  title={t["com.myoxus.search.results.empty-query"]()}
                />
              ) : effectiveKind === "documents" ? (
                renderDocuments()
              ) : effectiveKind === "databases" ? (
                renderDatabases()
              ) : (
                renderRows()
              )}
            </Box>
          </Stack>
        </PageContentRail>
      </ViewBody>
    </EXP.DocExplorerContext.Provider>
  );
};
