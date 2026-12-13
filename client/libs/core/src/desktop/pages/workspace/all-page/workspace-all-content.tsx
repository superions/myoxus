// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import * as EXP from "@myoxus/core/components/explorer/pages-view";
import { Filters } from "@myoxus/core/components/filter";
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { EmptyCollectionDetail } from "@myoxus/core/components/myoxus/empty";
import {
  Import,
  PageListNewPageButton,
} from "@myoxus/core/components/page-list";
import { PageRegistrationRecovery } from "@myoxus/core/components/page-registration-recovery";
import { SelectionExportDialog } from "./selection-export-dialog";
import { usePageHelper } from "@myoxus/core/editor/virgultum/page-list/utils";
import { AllDocsSavedFiltersService } from "@myoxus/core/modules/all-docs";
import * as NAV from "@myoxus/core/modules/all-docs/navigation";
import { CollectionService } from "@myoxus/core/modules/collection";
import { CollectionRulesService } from "@myoxus/core/modules/collection-rules";
import type { FilterParams } from "@myoxus/core/modules/collection-rules/types";
import { getDatabaseWorkspaceAvailability } from "@myoxus/core/modules/database/availability";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { FavoriteService } from "@myoxus/core/modules/favorite";
import { GlobalContextService } from "@myoxus/core/modules/global-context";
import {
  type TemplateCategoryFilter,
  TemplateDocService,
  TemplateSuggestionSurface,
} from "@myoxus/core/modules/template-doc";
import { useTemplateApplicationAction } from "@myoxus/core/modules/template-doc/view/use-template-application";
import * as WB from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  composeWorkspacePageGroups,
  parseWorkspacePageKey,
  useDatabasePages,
} from "@myoxus/core/modules/workspace-pages";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import { ExportIcon, FilterIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useService, useServices } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  lazy,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
  type RefObject,
  useRef,
  Suspense,
  useEffect,
  useMemo,
  useState,
} from "react";
import { catchError, map, of } from "rxjs";

import { AllDocsSavedFilters } from "./saved-filters";
import {
  AllContentTagCatalogState,
  AllContentTagGroupFrame,
  isTagsGroupBy,
  tagsGroupBy,
  useAllContentTagScope,
} from "./tag-scope";

const EMPTY_RAW_GROUPS: Array<{ items: string[]; key: string }> = [];

const DocumentGraphWorkspaceView = lazy(async () => ({
  default: (
    await import("@myoxus/core/modules/document-graph/view/document-graph-workspace-view")
  ).DocumentGraphWorkspaceView,
}));

const SKIP_ONBOARDING: TemplateCategoryFilter = { exclude: ["onboarding"] };
const SYSTEM_EXCLUSIONS: FilterParams[] = [
  ...(["empty-journal", "trash", "template"] as const).map((key) => ({
    key,
    method: "is",
    type: "system",
    value: "false",
  })),
  { key: "docKind", method: "is", type: "system", value: "content" },
];

type DraftState = {
  filters: FilterParams[];
  preview: FilterParams[] | null;
  seed: FilterParams | null;
};

type HeaderProps = {
  createAction?: ReactNode;
  fileActions?: ReactNode;
  menuRef?: RefObject<HTMLButtonElement | null>;
  displayPreference: EXP.ExplorerDisplayPreference;
  includeGraph?: boolean;
  onDisplayPreferenceChange: (next: EXP.ExplorerDisplayPreference) => void;
  onEditCollectionRules?: () => void;
  onViewChange: (view: EXP.AllContentView) => void;
  title?: string;
  view: EXP.AllContentView;
};

const renderNotice = (spec: {
  body?: ReactNode;
  testId?: string;
  title: string;
  tone?: "error";
}) => (
  <UI.Notice data-testid={spec.testId} title={spec.title} tone={spec.tone}>
    {spec.body}
  </UI.Notice>
);

export function AllDocsHeader(cfg: HeaderProps) {
  const t = useI18n();
  const rulesText = t["com.myoxus.editCollection.rules"]();
  return (
    <UI.WorkbenchHeaderFrame
      data-myoxus-ui-role="all-docs-header-frame"
      left={
        <EXP.ViewToggle
          includeGraph={cfg.includeGraph}
          onViewChange={cfg.onViewChange}
          view={cfg.view}
        />
      }
      title={
        cfg.title ? (
          <UI.WorkbenchHeaderContextPath
            current={cfg.title}
            parents={[t["Collections"]()]}
          />
        ) : (
          <UI.WorkbenchHeaderTitle>
            {t["All content"]()}
          </UI.WorkbenchHeaderTitle>
        )
      }
      right={
        <>
          {cfg.onEditCollectionRules ? (
            <UI.Button
              data-testid="all-docs-edit-collection-rules"
              onClick={cfg.onEditCollectionRules}
              prefix={<FilterIcon />}
              size="small"
              variant="secondary"
            >
              {rulesText}
            </UI.Button>
          ) : null}
          {cfg.createAction}
          {cfg.view !== "graph" ? (
            <UI.HeaderMenuButton
              ref={cfg.menuRef}
              ariaLabel={t["com.myoxus.common.open-menu"]()}
              data-testid="all-docs-header-menu-trigger"
              items={
                <EXP.ExplorerDisplayMenu
                  leadingItems={cfg.fileActions}
                  displayPreference={cfg.displayPreference}
                  onDisplayPreferenceChange={cfg.onDisplayPreferenceChange}
                />
              }
            />
          ) : null}
        </>
      }
    />
  );
}

function AllContentInventory(opts: ReturnType<typeof EXP.useAllDocsOptions>) {
  const t = useI18n();
  const s = useServices({
    AllDocsSavedFiltersService,
    CollectionRulesService,
    CollectionService,
    DocsService,
    DocumentMetadataCacheService,
    FavoriteService,
    GlobalContextService,
    TemplateDocService,
    ViewService: WB.ViewService,
    WorkbenchService: WB.WorkbenchService,
    WorkspaceDialogService,
    WorkspaceService,
  });
  const ws = s.workspaceService.workspace;
  const view = s.viewService.view;
  const wb = s.workbenchService.workbench;
  const regional = useRegionalPreferences();
  const { openPromptModal } = UI.usePromptModal();
  const { createPage } = usePageHelper(ws.docCollection);
  const nav$ = useMemo(
    () =>
      view.location$.selector((l) =>
        NAV.parseAllDocsNavigationSearch(l.search),
      ),
    [view.location$],
  );
  const nav = useLiveData(nav$);
  const colId = nav.kind === "collection" ? nav.collectionId : null;
  const sfId = nav.kind === "savedFilter" ? nav.savedFilterId : null;
  const inTags = nav.kind === "tags";
  const colReady = useLiveData(s.collectionService.collectionDataReady$);
  const savedList = useLiveData(s.allDocsSavedFiltersService.savedFilters$);
  const activeSaved = sfId
    ? (savedList.find((x) => x.id === sfId) ?? null)
    : null;
  const col$ = useMemo(
    () => (colId ? s.collectionService.collection$(colId) : null),
    [colId, s.collectionService],
  );
  const col = useLiveData(col$);
  const colMeta = useLiveData(col ? col.info$ : null);
  const heading = colMeta ? colMeta.name?.trim() || t["Untitled"]() : null;
  useEffect(() => {
    if ((sfId && !activeSaved) || (colId && colReady && !col))
      view.replace(NAV.allDocsNavigationTo({ kind: "all" }));
  }, [activeSaved, col, colId, colReady, sfId, view]);
  const routeActive = WB.useIsActiveView();
  useEffect(() => {
    if (!routeActive || !col) return;
    const gc = s.globalContextService.globalContext;
    gc.collectionId.set(col.id);
    gc.isCollection.set(true);
    return () => {
      gc.collectionId.set(null);
      gc.isCollection.set(false);
    };
  }, [col, routeActive, s.globalContextService.globalContext]);
  const [draft, setDraft] = useState<DraftState | null>(null);
  const custom = draft
    ? (draft.preview ?? draft.filters)
    : (activeSaved?.filters ?? null);
  const docFilters = useMemo(
    () =>
      custom ??
      (nav.kind === "favorites"
        ? NAV.allDocsFavoriteFilters
        : NAV.allDocsDefaultFilters),
    [custom, nav.kind],
  );
  const dbFilters = useMemo(
    () =>
      custom ?? (nav.kind === "favorites" ? [NAV.allDocsFavoriteFilter] : []),
    [custom, nav.kind],
  );
  const activePref = useMemo(
    () =>
      inTags
        ? { ...opts.displayPreference, groupBy: tagsGroupBy }
        : opts.displayPreference,
    [inTags, opts.displayPreference],
  );
  const [ctx] = useState(() => EXP.createDocExplorerContext(activePref));
  useEffect(() => ctx.displayPreference$.next(activePref), [activePref, ctx]);
  // Subscribe via LiveData.from so warm workspaces evaluate the initial group
  // list synchronously on render 1 instead of flashing an empty frame until a
  // post-paint `useEffect` subscribes.
  const rawGroups$ = useMemo(
    () =>
      LiveData.from(
        s.collectionRulesService
          .watch({
            extraAllowList: colMeta?.allowList,
            extraFilters: SYSTEM_EXCLUSIONS,
            filters: colMeta ? colMeta.rules.filters : docFilters,
            groupBy: activePref.groupBy,
            orderBy: activePref.orderBy,
          })
          .pipe(
            map((result) => result.groups),
            catchError((error) => {
              console.error(error);
              return of(EMPTY_RAW_GROUPS);
            }),
          ),
        EMPTY_RAW_GROUPS,
      ),
    [
      activePref.groupBy,
      activePref.orderBy,
      colMeta,
      docFilters,
      s.collectionRulesService,
    ],
  );
  const rawGroups = useLiveData(rawGroups$);
  const docMeta = useLiveData(
    useMemo(
      () =>
        LiveData.computed((get) => {
          const out = new Map<
            string,
            {
              createdAt?: number;
              id: string;
              title: string;
              updatedAt?: number;
            }
          >();
          for (const rec of get(s.docsService.list.docsMap$).values()) {
            const m = get(rec.meta$);
            out.set(rec.id, {
              createdAt: m.createDate,
              id: rec.id,
              title: m.title ?? "",
              updatedAt: m.updatedDate,
            });
          }
          return out;
        }),
      [s.docsService],
    ),
  );
  const favs = useLiveData(s.favoriteService.favoriteList.list$);
  const [searchQuery, setSearchQuery] = useState("");
  const needle = searchQuery.trim().toLocaleLowerCase();
  const untitled = t["Untitled"]();
  const tagScope = useAllContentTagScope(rawGroups, inTags);
  const filteredDocGroups = useMemo(() => {
    if (!needle) return tagScope.groups;
    const filtered = tagScope.groups.map((group) => ({
      ...group,
      items: group.items.filter((docId) =>
        (docMeta.get(docId)?.title?.trim() || untitled)
          .toLocaleLowerCase()
          .includes(needle),
      ),
    }));
    return inTags
      ? filtered.filter((group) => group.items.length > 0)
      : filtered;
  }, [docMeta, inTags, needle, tagScope.groups, untitled]);
  useEffect(
    () => ctx.groups$.next(filteredDocGroups),
    [ctx, filteredDocGroups],
  );
  const serverWsId = getDatabaseWorkspaceAvailability(ws).serverWorkspaceId;
  const dbPages = useDatabasePages(col || inTags ? null : serverWsId);
  const filteredDatabases = useMemo(
    () =>
      needle
        ? dbPages.records.filter((db) =>
            db.title.toLocaleLowerCase().includes(needle),
          )
        : dbPages.records,
    [dbPages.records, needle],
  );
  const databaseFavorites = useMemo(
    () => new Set(favs.filter((f) => f.type === "database").map((f) => f.id)),
    [favs],
  );
  const mixedGroups = useMemo(
    () =>
      composeWorkspacePageGroups({
        databaseFavorites,
        databases: filteredDatabases,
        documentGroups: filteredDocGroups,
        documentMetadata: docMeta,
        filters: dbFilters,
        groupBy: activePref.groupBy,
        orderBy: activePref.orderBy,
      }),
    [
      activePref.groupBy,
      activePref.orderBy,
      databaseFavorites,
      dbFilters,
      docMeta,
      filteredDatabases,
      filteredDocGroups,
    ],
  );
  const metaIdx = useLiveData(s.documentMetadataCacheService.watchIndexState());
  const isCloud = ws.flavour !== "local";
  useEffect(() => {
    // Hydrate the workspace metadata index immediately on direct `/all` entry
    // instead of waiting for sidebar chrome to trigger hydration.
    if (!isCloud) return;
    void s.documentMetadataCacheService.hydrateIndex().catch(() => undefined);
  }, [isCloud, s.documentMetadataCacheService]);
  const tplApp = useTemplateApplicationAction(col ? "collection" : "all-pages");
  const tplOn = useLiveData(s.templateDocService.setting.enablePageTemplate$);
  const tplId = useLiveData(s.templateDocService.setting.pageTemplateDocId$);

  const openBlank = (
    mode?: "edgeless" | "page",
    ev?: MouseEvent | ReactMouseEvent,
  ) => {
    const rec = createPage(mode, { show: false });
    col?.addDoc(rec.id);
    wb.openDoc(mode ? { docId: rec.id, mode } : rec.id, {
      at: inferOpenMode(ev),
    });
  };
  const openTpl = async (srcId: string, ev?: MouseEvent | ReactMouseEvent) => {
    const res = await tplApp.apply(srcId, {
      creationContext: {},
      date: new Date(),
      regionalPreferences: regional,
    });
    if (!res.ok) return false;
    col?.addDoc(res.docId);
    wb.openDoc(res.docId, { at: inferOpenMode(ev) });
    return true;
  };

  const askName = (
    title: string,
    confirmText: string,
    onConfirm: (name: string) => void,
    extra?: { defaultValue?: string; desc?: string },
  ) =>
    openPromptModal({
      cancelText: t["Cancel"](),
      children: extra?.desc,
      confirmButtonOptions: { variant: "primary" },
      confirmText,
      defaultValue: extra?.defaultValue,
      inputOptions: {
        placeholder: t["com.myoxus.all-docs.saved-filters.name-placeholder"](),
      },
      label: t["com.myoxus.all-docs.saved-filters.name"](),
      onConfirm,
      title,
    });

  const saveFilter = () => {
    const filters = draft?.preview ?? draft?.filters ?? [];
    if (sfId && activeSaved) {
      s.allDocsSavedFiltersService.updateSavedFilter(sfId, { filters });
      return setDraft(null);
    }
    askName(
      t["com.myoxus.all-docs.saved-filters.save-title"](),
      t["com.myoxus.all-docs.saved-filters.save-confirm"](),
      (name) => {
        const made = s.allDocsSavedFiltersService.createSavedFilter({
          filters,
          name,
        });
        setDraft(null);
        view.push(
          NAV.allDocsNavigationTo({
            kind: "savedFilter",
            savedFilterId: made.id,
          }),
        );
      },
      { desc: t["com.myoxus.all-docs.saved-filters.save-description"]() },
    );
  };

  const navTo = (dest: Parameters<typeof NAV.allDocsNavigationTo>[0]) => {
    view.push(NAV.allDocsNavigationTo(dest));
    setDraft(null);
  };

  const selected = useLiveData(ctx.selectedItemKeys$);
  const menuRef = useRef<HTMLButtonElement>(null);
  const [exportIds, setExportIds] = useState<string[]>();
  const documentIds = useMemo(() => {
    if (!selected.length) return [];
    const visible = new Set(mixedGroups.flatMap((group) => group.items));
    return selected.flatMap((key) => {
      const item = parseWorkspacePageKey(key);
      return visible.has(key) && item?.kind === "document" ? [item.id] : [];
    });
  }, [selected, mixedGroups]);
  const exportHint = !selected.length
    ? t["com.myoxus.export.selection.choose"]()
    : selected.length > 100
      ? t["com.myoxus.export.selection.limit"]()
      : selected.length !== documentIds.length
        ? t["com.myoxus.export.selection.documents"]()
        : undefined;
  const createBtn = (
    <PageListNewPageButton
      aria-busy={tplApp.pending}
      data-myoxus-ui-role="all-docs-create-document"
      disabled={tplApp.pending}
      onCreateDoc={(ev) =>
        tplOn && tplId ? openTpl(tplId, ev) : (openBlank(undefined, ev), true)
      }
      workbookContext={colId ?? undefined}
      onWorkbookCreated={(id) => col?.addDoc(id)}
      onCreateEdgeless={(ev) => openBlank("edgeless", ev)}
      onCreateFromTemplate={openTpl}
      onCreatePage={(ev) => openBlank("page", ev)}
      size="small"
      templateCategoryFilter={SKIP_ONBOARDING}
      templateSuggestionSurface={
        col
          ? TemplateSuggestionSurface.CollectionNewPage
          : TemplateSuggestionSurface.AllPagesNewPage
      }
    >
      {t["New Page"]()}
    </PageListNewPageButton>
  );

  const searchEmptyState = needle ? (
    <UI.EmptyState
      cta={
        <UI.Button onClick={() => setSearchQuery("")} variant="secondary">
          {t["com.myoxus.database.view.clear-search"]()}
        </UI.Button>
      }
      description={t["com.myoxus.database.index.no-results-description"]()}
      title={t["com.myoxus.cmdk.no-results"]()}
    />
  ) : undefined;

  const isCollectionEmpty = Boolean(
    col &&
    colMeta?.allowList.length === 0 &&
    colMeta.rules.filters.length === 0,
  );
  const hideForMeta =
    isCloud && metaIdx.rows.length === 0 && metaIdx.phase !== "ready";
  const renderViewport = () => {
    if (hideForMeta) return null;
    if (col)
      return isCollectionEmpty ? (
        <EmptyCollectionDetail collection={col} />
      ) : (
        <EXP.DocsExplorer empty={searchEmptyState} listScrollOwner="parent" />
      );
    if (inTags)
      return tagScope.catalogState.status === "ready" ||
        tagScope.catalogState.tags.length > 0 ? (
        <EXP.DocsExplorer
          ListGroupFrameComponent={AllContentTagGroupFrame}
          empty={searchEmptyState}
          listScrollOwner="parent"
          measuredCards
          preserveEmptyGroups={!needle}
        />
      ) : null;
    if (serverWsId)
      return (
        <EXP.WorkspacePagesExplorer
          databases={filteredDatabases}
          empty={searchEmptyState}
          groups={mixedGroups}
          loadState={dbPages}
          reload={dbPages.reload}
          retry={dbPages.retry}
          workspaceId={serverWsId}
        />
      );
    return BUILD_CONFIG.isWeb ? (
      renderNotice({
        body: t["com.myoxus.database.server-backed-only.description"](),
        title: t["com.myoxus.database.server-backed-only.title"](),
        tone: "error",
      })
    ) : (
      <EXP.DocsExplorer
        empty={searchEmptyState}
        listScrollOwner="parent"
        measuredCards
      />
    );
  };

  const metaNotice = !isCloud
    ? null
    : metaIdx.phase === "error"
      ? renderNotice({
          body: (
            <UI.Button
              onClick={() => {
                s.documentMetadataCacheService.invalidateIndex(
                  "all-pages-retry",
                );
                void s.documentMetadataCacheService
                  .hydrateIndex()
                  .catch(() => undefined);
              }}
              variant="secondary"
            >
              {t["Retry"]()}
            </UI.Button>
          ),
          testId: "all-pages-document-metadata-error",
          title: t["com.myoxus.error.unexpected-error.title"](),
          tone: "error",
        })
      : metaIdx.rows.length === 0 &&
          (metaIdx.phase === "loading" || metaIdx.phase === "unloaded")
        ? renderNotice({
            body: <UI.Loading />,
            testId: "all-pages-document-metadata-loading",
            title: t["Loading"](),
          })
        : null;

  const onRemoveSavedFilter = (id: string) => {
    const pos = savedList.findIndex((x) => x.id === id);
    const rest = savedList.filter((x) => x.id !== id);
    const next = rest[Math.max(0, pos - 1)] ?? rest[0];
    s.allDocsSavedFiltersService.removeSavedFilter(id);
    if (sfId === id) {
      view.push(
        NAV.allDocsNavigationTo(
          next
            ? { kind: "savedFilter", savedFilterId: next.id }
            : { kind: "all" },
        ),
      );
    }
  };
  const onEditSavedFilter = () =>
    activeSaved &&
    askName(
      t["com.myoxus.all-docs.saved-filters.rename-title"](),
      t["com.myoxus.all-docs.saved-filters.update-confirm"](),
      (name) =>
        s.allDocsSavedFiltersService.updateSavedFilter(activeSaved.id, {
          name,
        }),
      { defaultValue: activeSaved.name },
    );
  const openCollectionEditor = col
    ? () => {
        track.collection.collection.$.editCollection();
        s.workspaceDialogService.open("collection-editor", {
          collectionId: col.id,
          mode: "rule",
        });
      }
    : undefined;
  const onPrefChange = (next: EXP.ExplorerDisplayPreference) => {
    if (!inTags) return opts.setDisplayPreference(next);
    if (!isTagsGroupBy(next.groupBy)) {
      opts.setDisplayPreference(next);
      return view.replace(NAV.allDocsNavigationTo({ kind: "all" }));
    }
    opts.setDisplayPreference({
      ...next,
      groupBy: opts.displayPreference.groupBy,
    });
  };
  const onViewChange = (v: EXP.AllContentView) =>
    v === "graph"
      ? view.replace(
          NAV.allDocsNavigationTo({ kind: "all" }, { view: "graph" }),
        )
      : opts.setViewMode(v);
  return (
    <EXP.DocExplorerContext.Provider value={ctx}>
      <WB.ViewTitle title={heading ?? t["All content"]()} />
      <WB.ViewIcon icon="allDocs" />
      <WB.ViewHeader>
        <AllDocsHeader
          createAction={createBtn}
          menuRef={menuRef}
          fileActions={
            nav.kind === "all" ? (
              <>
                <Import
                  returnFocusRef={menuRef}
                  onComplete={(result) => {
                    if (result.entryId) wb.openDoc(result.entryId);
                    else if (result.docIds.length === 1)
                      wb.openDoc(
                        result.pptx
                          ? { docId: result.docIds[0], mode: "edgeless" }
                          : result.docIds[0],
                      );
                  }}
                />
                {isCloud && (
                  <UI.MenuItem
                    prefixIcon={<ExportIcon />}
                    disabled={!!exportHint}
                    data-testid="export-selection"
                    onSelect={() => setExportIds(documentIds)}
                  >
                    {exportHint ??
                      t["com.myoxus.export.selection.title"]({
                        count: String(documentIds.length),
                      })}
                  </UI.MenuItem>
                )}
              </>
            ) : undefined
          }
          displayPreference={activePref}
          includeGraph={nav.kind === "all" || nav.kind === "tags"}
          onDisplayPreferenceChange={onPrefChange}
          onEditCollectionRules={openCollectionEditor}
          onViewChange={onViewChange}
          title={heading ?? undefined}
          view={opts.viewMode}
        />
      </WB.ViewHeader>
      {exportIds && nav.kind === "all" && (
        <SelectionExportDialog
          docIds={exportIds}
          onClose={() => {
            setExportIds(undefined);
            requestAnimationFrame(() => menuRef.current?.focus());
          }}
        />
      )}
      <WB.ViewBody>
        <UI.PageContentRail
          data-myoxus-ui-role="all-docs-content-rail"
          fill
          scroll
          spacious
          width="wide"
        >
          <UI.Stack
            component="section"
            data-myoxus-ui-role="all-docs-body-stack"
            data-testid="all-docs-body"
            flex="1 1 auto"
            mih={0}
            miw={0}
            w="100%"
          >
            <PageRegistrationRecovery />
            {col ? (
              isCollectionEmpty ? null : (
                <UI.ListViewToolbar
                  search={
                    <UI.SearchInput
                      aria-label={t["com.myoxus.common.search"]()}
                      onChange={setSearchQuery}
                      placeholder={t["com.myoxus.common.search"]()}
                      value={searchQuery}
                    />
                  }
                />
              )
            ) : (
              <AllDocsSavedFilters
                activeSavedFilterId={sfId}
                allActive={nav.kind === "all" && draft === null}
                hiddenAdd={draft !== null}
                onActiveAll={() => navTo({ kind: "all" })}
                onActiveSavedFilter={(id) =>
                  navTo({ kind: "savedFilter", savedFilterId: id })
                }
                onActiveTags={() => navTo({ kind: "tags" })}
                onAddFilter={(seed) => {
                  if (nav.kind !== "savedFilter" && nav.kind !== "tags")
                    view.push(NAV.allDocsNavigationTo({ kind: "all" }));
                  const baseFilters = activeSaved?.filters
                    ? [...activeSaved.filters]
                    : [];
                  setDraft({
                    filters: baseFilters,
                    preview: [...baseFilters, seed],
                    seed,
                  });
                }}
                onEditSavedFilter={onEditSavedFilter}
                onRemoveSavedFilter={onRemoveSavedFilter}
                onSearchChange={setSearchQuery}
                savedFilters={savedList}
                searchQuery={searchQuery}
                tagsActive={inTags}
              />
            )}
            {!col && draft ? (
              <UI.ToolbarSurface
                data-myoxus-ui-role="all-docs-filter-editor-surface"
                justify="flex-start"
              >
                <UI.Box flex="1 1 auto" miw={0}>
                  <Filters
                    defaultDraftFilter={draft.seed}
                    filters={draft.filters}
                    includeAllPagesOnly
                    key={sfId ?? "all"}
                    onChange={(filters) =>
                      setDraft((p) => (p ? { ...p, filters } : p))
                    }
                    onPreviewChange={(preview) =>
                      setDraft((p) => (p ? { ...p, preview } : p))
                    }
                  />
                </UI.Box>
                <UI.FilterBar data-myoxus-ui-role="all-docs-filter-actions">
                  <UI.Button onClick={() => setDraft(null)} variant="plain">
                    {t["Cancel"]()}
                  </UI.Button>
                  <UI.Button onClick={saveFilter}>{t["Save"]()}</UI.Button>
                </UI.FilterBar>
              </UI.ToolbarSurface>
            ) : null}
            {inTags ? (
              <AllContentTagCatalogState
                onRetry={tagScope.retry}
                state={tagScope.catalogState}
              />
            ) : null}
            {metaNotice}
            <UI.Box
              data-myoxus-ui-role="all-docs-docs-viewport"
              display="flex"
              flex="1 1 auto"
              mih={0}
              miw={0}
              w="100%"
            >
              {renderViewport()}
            </UI.Box>
          </UI.Stack>
        </UI.PageContentRail>
      </WB.ViewBody>
    </EXP.DocExplorerContext.Provider>
  );
}

/** Unified All-Content route serving list/grid/masonry/graph, Collections, Tags, and Saved Filters. */
export function AllPage() {
  const t = useI18n();
  const view = useService(WB.ViewService).view;
  const wsId = useService(WorkspaceService).workspace.id;
  const opts = EXP.useAllDocsOptions();
  const isGraph$ = useMemo(
    () =>
      view.location$.selector(
        (l) =>
          NAV.parseAllDocsNavigationSearch(l.search).kind === "all" &&
          NAV.parseAllDocsDisplayView(l.search) === "graph",
      ),
    [view.location$],
  );
  const isGraph = useLiveData(isGraph$);
  if (!isGraph) return <AllContentInventory {...opts} />;
  return (
    <>
      <WB.ViewTitle title={t["All content"]()} />
      <WB.ViewIcon icon="allDocs" />
      <WB.WorkbenchToolLayoutBinding viewFamily="graph" workspaceId={wsId} />
      <WB.ViewHeader>
        <AllDocsHeader
          displayPreference={opts.displayPreference}
          includeGraph
          onDisplayPreferenceChange={opts.setDisplayPreference}
          onViewChange={(v) => {
            if (v === "graph") return;
            opts.setViewMode(v);
            view.replace(NAV.allDocsNavigationTo({ kind: "all" }));
          }}
          view="graph"
        />
      </WB.ViewHeader>
      <WB.ViewBody>
        <Suspense
          fallback={
            <UI.PageContentRail fill width="full">
              <UI.Stack
                align="center"
                flex="1 1 auto"
                justify="center"
                mih={0}
                w="100%"
              >
                <UI.Loading />
              </UI.Stack>
            </UI.PageContentRail>
          }
        >
          <DocumentGraphWorkspaceView />
        </Suspense>
      </WB.ViewBody>
    </>
  );
}

export const Component = () => <AllPage />;
