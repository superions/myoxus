// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as EXP from "@myoxus/core/components/explorer/pages-view";
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { PageListNewPageMenuItems } from "@myoxus/core/components/page-list";
import { useWorkspaceTagCommands } from "@myoxus/core/components/tags";
import { usePageHelper } from "@myoxus/core/editor/virgultum/page-list/utils";
import { CollectionRulesService } from "@myoxus/core/modules/collection-rules";
import type { FilterParams } from "@myoxus/core/modules/collection-rules/types";
import { DocsService } from "@myoxus/core/modules/doc";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import { type Tag, TagService } from "@myoxus/core/modules/tag";
import { TagDatabaseRowList } from "@myoxus/core/modules/tag/view/tag-database-row-list";
import { TagDetailHeader } from "@myoxus/core/modules/tag/view/tag-detail-header";
import {
  type TemplateCategoryFilter,
  TemplateSuggestionSurface,
} from "@myoxus/core/modules/template-doc";
import { useTemplateApplicationAction } from "@myoxus/core/modules/template-doc/view/use-template-application";
import {
  useIsActiveView,
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { inferOpenMode } from "@myoxus/core/utils";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { LiveData, useLiveData, useServices } from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import * as UI from "@myoxus/ui-facade";
import {
  type MouseEvent as ReactMouseEvent,
  useEffect,
  useMemo,
  useState,
} from "react";
import { useParams } from "react-router";

import { WorkbenchRouteNotFound } from "../../404";

const SKIP_ONBOARDING: TemplateCategoryFilter = { exclude: ["onboarding"] };
const TAG_SCOPE_FILTERS: FilterParams[] = [
  ...(["empty-journal", "trash"] as const).map((key) => ({
    key,
    method: "is",
    type: "system",
    value: "false",
  })),
  { key: "docKind", method: "is", type: "system", value: "content" },
];

type UsageKind = "documents" | "rows";
type DocGroup = { items: string[]; key: string };

function useTagDetailScope(tagId: string | undefined) {
  const active = useIsActiveView();
  const { globalContextService, tagService } = useServices({
    GlobalContextService,
    TagService,
  });

  const tagEntity = useLiveData(tagService.tagList.tagByTagId$(tagId));
  const rawName = useLiveData(tagEntity?.value$);
  const rawDescription = useLiveData(tagEntity?.description$);
  const archived = useLiveData(tagEntity?.archived$) ?? false;
  const catalog = useLiveData(tagService.tagList.catalogState$);

  useEffect(() => {
    if (!active || !tagEntity) return;
    const ctx = globalContextService.globalContext;
    ctx.tagId.set(tagEntity.id);
    ctx.isTag.set(true);
    return () => {
      ctx.tagId.set(null);
      ctx.isTag.set(false);
    };
  }, [active, globalContextService, tagEntity]);

  return {
    archived,
    description: rawDescription?.trim() || null,
    missing: !tagId || (!tagEntity && catalog.status === "ready"),
    rawName,
    tagEntity,
  };
}

/**
 * Tag detail inventory on the shared Explorer: the server-reported document
 * assignment scopes the regular All-content grouping, ordering, row anatomy,
 * selection and display preferences. Database rows use the same row anatomy.
 */
function TagDetailInventory({
  archived,
  description,
  tag,
  tagId,
  title,
}: {
  archived: boolean;
  description: string | null;
  tag: Tag | null | undefined;
  tagId: string;
  title: string;
}) {
  const t = useI18n();
  const s = useServices({
    CollectionRulesService,
    DocsService,
    TagService,
    WorkbenchService,
    WorkspaceService,
  });
  const tagList = s.tagService.tagList;
  const workbench = s.workbenchService.workbench;
  const regional = useRegionalPreferences();
  const tagColor = useLiveData(tag?.color$);
  const { createPage } = usePageHelper(
    s.workspaceService.workspace.docCollection,
  );
  const opts = EXP.useAllDocsOptions("tagDetail");
  const pref = opts.displayPreference;
  const [ctx] = useState(() =>
    EXP.createDocExplorerContext(pref, { scopeTagId: tagId }),
  );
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

  const documents = useLiveData(tagList.documentUsageState$(tagId));
  const database = useLiveData(tagList.databaseUsageState$(tagId));
  const error = documents.error ?? database.error;

  const [rawGroups, setRawGroups] = useState<DocGroup[]>([]);
  useEffect(() => {
    const sub = s.collectionRulesService
      .watch({
        filters: TAG_SCOPE_FILTERS,
        groupBy: pref.groupBy,
        orderBy: pref.orderBy,
      })
      .subscribe({ error: console.error, next: (r) => setRawGroups(r.groups) });
    return () => sub.unsubscribe();
  }, [pref.groupBy, pref.orderBy, s.collectionRulesService]);

  const docTitles = useLiveData(
    useMemo(
      () =>
        LiveData.computed((get) => {
          const map = new Map<string, string>();
          for (const [id, doc] of get(s.docsService.list.docsMap$)) {
            map.set(id, get(doc.title$)?.trim() ?? "");
          }
          return map;
        }),
      [s.docsService],
    ),
  );

  const [searchQuery, setSearchQuery] = useState("");
  const needle = searchQuery.trim().toLocaleLowerCase();
  const untitled = t["Untitled"]();
  const matches = (text: string) =>
    !needle || text.toLocaleLowerCase().includes(needle);

  // The server assignment is authoritative; local rules only order/group it.
  const taggedGroups = useMemo(() => {
    const assigned = new Set(documents.ids ?? []);
    return rawGroups
      .map((group) => ({
        ...group,
        items: group.items.filter((id) => assigned.has(id)),
      }))
      .filter((group) => group.items.length > 0);
  }, [documents.ids, rawGroups]);
  const visibleGroups = useMemo(
    () =>
      needle
        ? taggedGroups
            .map((group) => ({
              ...group,
              items: group.items.filter((id) =>
                (docTitles.get(id) || untitled)
                  .toLocaleLowerCase()
                  .includes(needle),
              ),
            }))
            .filter((group) => group.items.length > 0)
        : taggedGroups,
    [docTitles, needle, taggedGroups, untitled],
  );
  useEffect(() => ctx.groups$.next(visibleGroups), [ctx, visibleGroups]);

  const visibleRows = database.rows.filter((row) =>
    matches(`${row.rowTitle || untitled}\n${row.databaseTitle}`),
  );
  const docTotal = new Set(taggedGroups.flatMap((g) => g.items)).size;
  const rowTotal = database.rows.length;
  const docVisible = new Set(visibleGroups.flatMap((g) => g.items)).size;

  const [kind, setKind] = useState<UsageKind>("documents");
  const effectiveKind: UsageKind =
    docTotal === 0 && rowTotal > 0
      ? "rows"
      : rowTotal === 0
        ? "documents"
        : kind;

  const tplApp = useTemplateApplicationAction("all-pages");
  const tagCommands = useWorkspaceTagCommands();
  const assignAndOpen = (
    docId: string,
    mode?: "edgeless" | "page",
    ev?: MouseEvent | ReactMouseEvent,
  ) => {
    // Same contract as the sidebar's create-in-tag: open even if tagging fails.
    void tag?.tag(docId).catch((error) => tagCommands.reportError(error));
    workbench.openDoc(mode ? { docId, mode } : docId, {
      at: inferOpenMode(ev),
    });
  };
  const openBlank = (
    mode?: "edgeless" | "page",
    ev?: MouseEvent | ReactMouseEvent,
  ) => {
    const rec = createPage(mode, { show: false });
    assignAndOpen(rec.id, mode, ev);
  };
  const openTpl = async (srcId: string, ev?: MouseEvent | ReactMouseEvent) => {
    const res = await tplApp.apply(srcId, {
      creationContext: {},
      date: new Date(),
      regionalPreferences: regional,
    });
    if (!res.ok) return false;
    assignAndOpen(res.docId, undefined, ev);
    return true;
  };
  const createMenuItems =
    tag && !archived ? (
      <PageListNewPageMenuItems
        disabled={tplApp.pending}
        workbookContext={tag.id}
        onWorkbookCreated={(id) =>
          void tag.tag(id).catch((error) => tagCommands.reportError(error))
        }
        onCreateEdgeless={(ev) => openBlank("edgeless", ev)}
        onCreateFromTemplate={openTpl}
        onCreatePage={(ev) => openBlank("page", ev)}
        templateCategoryFilter={SKIP_ONBOARDING}
        templateSuggestionSurface={TemplateSuggestionSurface.AllPagesNewPage}
      />
    ) : undefined;

  const loading =
    !error &&
    docTotal === 0 &&
    rowTotal === 0 &&
    (documents.status === "loading" || database.status === "loading");
  const empty = !error && !loading && docTotal === 0 && rowTotal === 0;
  const noMatches =
    Boolean(needle) &&
    (effectiveKind === "documents" ? docVisible : visibleRows.length) === 0;
  const kindLabel = (label: string, count: number) =>
    `${label} · ${new Intl.NumberFormat(t.language).format(count)}`;

  const renderContent = () => {
    if (loading) return <UI.Loading />;
    if (empty)
      return (
        <UI.EmptyState
          data-myoxus-ui-role="tag-detail-empty-state"
          media={<UI.ThemedImg alt="" fluid lightSrc={getArtworkUrl("tags")} />}
          title={
            <UI.EmptyStateTitle>
              {t["com.myoxus.selectPage.empty"]()}
            </UI.EmptyStateTitle>
          }
        />
      );
    if (noMatches)
      return (
        <UI.EmptyState
          cta={
            <UI.Button onClick={() => setSearchQuery("")} variant="secondary">
              {t["com.myoxus.database.view.clear-search"]()}
            </UI.Button>
          }
          description={t["com.myoxus.database.index.no-results-description"]()}
          title={t["com.myoxus.cmdk.no-results"]()}
        />
      );
    if (effectiveKind === "rows")
      return (
        <UI.Stack miw={0} w="100%">
          <TagDatabaseRowList orderBy={pref.orderBy} rows={visibleRows} />
          <UI.ListPaginationBar
            hasMore={database.hasMore}
            loadMoreLabel={t["com.myoxus.database.load-more"]()}
            loading={database.status === "loading"}
            mode="loadMore"
            onLoadMore={() => void tagList.loadMoreDatabaseUsages(tagId)}
          />
        </UI.Stack>
      );
    return <EXP.DocsExplorer listScrollOwner="parent" measuredCards />;
  };

  return (
    <EXP.DocExplorerContext.Provider value={ctx}>
      <ViewHeader>
        <TagDetailHeader
          actions={
            <UI.HeaderMenuButton
              ariaLabel={t["com.myoxus.common.open-menu"]()}
              data-testid="tag-detail-display-menu-trigger"
              items={
                <EXP.ExplorerDisplayMenu
                  leadingItems={createMenuItems}
                  displayPreference={pref}
                  onDisplayPreferenceChange={opts.setDisplayPreference}
                />
              }
            />
          }
          left={
            <EXP.ViewToggle
              onViewChange={(view) => {
                if (view !== "graph") opts.setViewMode(view);
              }}
              view={opts.viewMode}
            />
          }
          tagId={tagId}
          title={title}
        />
      </ViewHeader>
      <ViewBody>
        <UI.PageContentRail
          data-myoxus-ui-role="tag-detail-content-rail"
          fill
          width="wide"
        >
          <UI.Stack
            component="section"
            data-myoxus-ui-role="tag-detail-body-stack"
            flex="1 1 auto"
            mih={0}
            miw={0}
            w="100%"
          >
            <UI.Stack gap="xs" data-myoxus-ui-role="tag-detail-heading">
              <UI.Group align="center" gap="sm" wrap="wrap">
                <UI.ColorSwatch
                  data-myoxus-ui-role="tag-detail-heading-color"
                  shape="circle"
                  size="var(--mantine-spacing-md)"
                  tagColorRole={tagColor ?? "tag.grey"}
                />
                <UI.MyoxusTitle order={1} typographySlot="section-title">
                  {title}
                </UI.MyoxusTitle>
                {!loading && docTotal + rowTotal > 0 ? (
                  <UI.Badge
                    data-myoxus-ui-role="tag-detail-heading-count"
                    tone="neutral"
                  >
                    {new Intl.NumberFormat(t.language).format(
                      docTotal + rowTotal,
                    )}
                  </UI.Badge>
                ) : null}
                {archived ? (
                  <UI.Badge tone="neutral">
                    {t["com.myoxus.tags.status.archived"]()}
                  </UI.Badge>
                ) : null}
              </UI.Group>
              {description ? (
                <UI.MyoxusText
                  data-myoxus-ui-role="tag-detail-description"
                  tone="secondary"
                  typographySlot="body-small"
                >
                  {description}
                </UI.MyoxusText>
              ) : null}
            </UI.Stack>
            {error ? (
              <UI.Notice
                title={t["com.myoxus.database.selector.error-title"]()}
                tone="error"
              >
                {t["com.myoxus.database.selector.error-description"]()}
                <UI.Button
                  onClick={() => void tagList.retryCatalog()}
                  variant="secondary"
                >
                  {t["Retry"]()}
                </UI.Button>
              </UI.Notice>
            ) : null}
            {empty || loading ? null : (
              <UI.ListViewToolbar
                scope={
                  docTotal > 0 && rowTotal > 0 ? (
                    <UI.MyoxusSegmentedControl
                      aria-label={title}
                      data={[
                        {
                          label: kindLabel(
                            t["com.myoxus.workspace-pages.kind.documents"](),
                            docTotal,
                          ),
                          value: "documents",
                        },
                        {
                          label: kindLabel(
                            t["com.myoxus.database.rows.title"](),
                            rowTotal,
                          ),
                          value: "rows",
                        },
                      ]}
                      data-myoxus-ui-role="tag-detail-usage-kind"
                      layout="inline"
                      onChange={(next) => {
                        if (next === "documents" || next === "rows")
                          setKind(next);
                      }}
                      value={effectiveKind}
                    />
                  ) : undefined
                }
                search={
                  <UI.SearchInput
                    aria-label={t["com.myoxus.common.search"]()}
                    onChange={setSearchQuery}
                    placeholder={t["com.myoxus.common.search"]()}
                    value={searchQuery}
                  />
                }
              />
            )}
            <UI.Box
              data-myoxus-ui-role="tag-detail-viewport"
              display="flex"
              flex="1 1 auto"
              mih={0}
              miw={0}
              w="100%"
            >
              {renderContent()}
            </UI.Box>
          </UI.Stack>
        </UI.PageContentRail>
      </ViewBody>
    </EXP.DocExplorerContext.Provider>
  );
}

/** Desktop detail route displaying documents and database rows assigned to one tag. */
export function TagDetail(props: { tagId?: string }) {
  const translations = useI18n();
  const { archived, description, missing, rawName, tagEntity } =
    useTagDetailScope(props.tagId);

  if (missing || !props.tagId) {
    return <WorkbenchRouteNotFound />;
  }

  const resolvedTitle = rawName?.trim() || translations["Untitled"]();

  return (
    <>
      <ViewIcon icon="tag" />
      <ViewTitle title={resolvedTitle} />
      <TagDetailInventory
        key={props.tagId}
        archived={archived}
        description={description}
        tag={tagEntity}
        tagId={props.tagId}
        title={resolvedTitle}
      />
    </>
  );
}

export function Component() {
  const params = useParams<{ tagId: string }>();
  return <TagDetail tagId={params.tagId} />;
}
