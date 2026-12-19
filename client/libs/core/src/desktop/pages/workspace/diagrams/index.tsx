import { remapBpmnTemplateIds } from "@myoxus/core/modules/bpmn-editor/remap-bpmn-ids";
import { MermaidDiagramsService } from "@myoxus/core/modules/mermaid-diagrams";
import {
  DiagramTemplatePickerPopover,
  type DiagramTemplateSelection,
  normalizeDiagramTemplateType,
} from "@myoxus/core/modules/template-doc";
import { DocsService, type DocRecord } from "@myoxus/core/modules/doc";
import { DocumentLifecycleStore } from "@myoxus/core/modules/doc/stores/document-lifecycle";
import { GuardService } from "@myoxus/core/modules/permissions";
import { useGuard } from "@myoxus/core/components/guard/use-guard";
import {
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import { PlusIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import {
  AspectRatio,
  Badge,
  Button,
  EmptyState,
  FilterBar,
  FilterChip,
  FilterChipTrigger,
  Group,
  ListViewToolbar,
  Loading,
  MyoxusText,
  MyoxusTitle,
  Notice,
  Text,
  notify,
  PageContentRail,
  RadioCard,
  RadioCardGroup,
  RadioCardIndicator,
  SearchInput,
  SimpleGrid,
  Stack,
  SurfaceList,
  SurfaceListAction,
  SurfaceListItem,
  SurfaceListMeta,
  SurfaceListText,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitle,
} from "@myoxus/ui-facade";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

import {
  DIAGRAM_CATALOG,
  DIAGRAM_CATALOG_CATEGORIES,
  type DiagramCatalogCategory,
  type DiagramCatalogId,
  getDiagramCatalogEntries,
  getDiagramCatalogMaturity,
  recentDiagramDocs,
  resolveCatalogSelection,
} from "./catalog";
import { DiagramCatalogPreview } from "./diagram-preview";

const DEFAULT_CATALOG_ID: DiagramCatalogId = "flowchart";

const MERMAID_CATALOG_ID_BY_TYPE: Readonly<Record<string, DiagramCatalogId>> = {
  architecture: "architecture",
  block: "block",
  c4: "c4",
  class: "class",
  classdiagram: "class",
  "classdiagram-v2": "class",
  cynefin: "cynefin",
  er: "er",
  erdiagram: "er",
  "event-modeling": "event-modeling",
  eventmodeling: "event-modeling",
  flowchart: "flowchart",
  "flowchart-elk": "flowchart",
  gantt: "gantt",
  "git-graph": "git-graph",
  gitgraph: "git-graph",
  ishikawa: "ishikawa",
  journey: "journey",
  kanban: "kanban",
  mindmap: "mindmap",
  packet: "packet",
  pie: "pie",
  quadrant: "quadrant",
  quadrantchart: "quadrant",
  radar: "radar",
  requirement: "requirement",
  requirementdiagram: "requirement",
  sankey: "sankey",
  sequence: "sequence",
  sequencediagram: "sequence",
  state: "state",
  statediagram: "state",
  "statediagram-v2": "state",
  swimlanes: "swimlanes",
  timeline: "timeline",
  "tree-view": "tree-view",
  treeview: "tree-view",
  treemap: "treemap",
  venn: "venn",
  wardley: "wardley",
  "xy-chart": "xy-chart",
  xychart: "xy-chart",
};

function resolveMermaidTemplateCatalogTarget(diagramType: string): {
  catalogId: DiagramCatalogId;
  edgelessPlacement?: "native";
} {
  const normalized = normalizeDiagramTemplateType(diagramType).toLowerCase();
  const catalogId = MERMAID_CATALOG_ID_BY_TYPE[normalized] ?? "flowchart";
  const catalogEntry = DIAGRAM_CATALOG.find((item) => item.id === catalogId);
  return {
    catalogId,
    edgelessPlacement:
      catalogEntry?.format === "mermaid"
        ? catalogEntry.edgelessPlacement
        : undefined,
  };
}

/**
 * Every diagram entry point from `/diagrams` opens uniformly in Edgeless so
 * newly created, recovered and recent diagrams never depend on a stale
 * document primaryMode.
 */
export function diagramEdgelessOpenTarget(
  docId: string,
  options?: { readonly editBpmn?: boolean },
) {
  const search = new URLSearchParams({ mode: "edgeless" });
  if (options?.editBpmn) search.set("editBpmn", "1");
  return `/${encodeURIComponent(docId)}?${search.toString()}`;
}

const CATEGORY_LABEL_KEYS = {
  all: "com.myoxus.diagrams.catalog.category.all",
  data: "com.myoxus.diagrams.catalog.category.data",
  planning: "com.myoxus.diagrams.catalog.category.planning",
  popular: "com.myoxus.diagrams.catalog.category.popular",
  processes: "com.myoxus.diagrams.catalog.category.processes",
  software: "com.myoxus.diagrams.catalog.category.software",
} as const;

const DESCRIPTION_KEYS = {
  architecture: "com.myoxus.diagrams.catalog.type.architecture.description",
  block: "com.myoxus.diagrams.catalog.type.block.description",
  bpmn: "com.myoxus.diagrams.catalog.type.bpmn.description",
  c4: "com.myoxus.diagrams.catalog.type.c4.description",
  class: "com.myoxus.diagrams.catalog.type.class.description",
  cynefin: "com.myoxus.diagrams.catalog.type.cynefin.description",
  er: "com.myoxus.diagrams.catalog.type.er.description",
  "event-modeling":
    "com.myoxus.diagrams.catalog.type.event-modeling.description",
  flowchart: "com.myoxus.diagrams.catalog.type.flowchart.description",
  gantt: "com.myoxus.diagrams.catalog.type.gantt.description",
  "git-graph": "com.myoxus.diagrams.catalog.type.git-graph.description",
  ishikawa: "com.myoxus.diagrams.catalog.type.ishikawa.description",
  journey: "com.myoxus.diagrams.catalog.type.journey.description",
  kanban: "com.myoxus.diagrams.catalog.type.kanban.description",
  mindmap: "com.myoxus.diagrams.catalog.type.mindmap.description",
  packet: "com.myoxus.diagrams.catalog.type.packet.description",
  pie: "com.myoxus.diagrams.catalog.type.pie.description",
  quadrant: "com.myoxus.diagrams.catalog.type.quadrant.description",
  radar: "com.myoxus.diagrams.catalog.type.radar.description",
  requirement: "com.myoxus.diagrams.catalog.type.requirement.description",
  sankey: "com.myoxus.diagrams.catalog.type.sankey.description",
  sequence: "com.myoxus.diagrams.catalog.type.sequence.description",
  state: "com.myoxus.diagrams.catalog.type.state.description",
  swimlanes: "com.myoxus.diagrams.catalog.type.swimlanes.description",
  timeline: "com.myoxus.diagrams.catalog.type.timeline.description",
  "tree-view": "com.myoxus.diagrams.catalog.type.tree-view.description",
  treemap: "com.myoxus.diagrams.catalog.type.treemap.description",
  venn: "com.myoxus.diagrams.catalog.type.venn.description",
  wardley: "com.myoxus.diagrams.catalog.type.wardley.description",
  "xy-chart": "com.myoxus.diagrams.catalog.type.xy-chart.description",
} as const;

const MATURITY_LABEL_KEYS = {
  alpha: "com.myoxus.diagrams.catalog.maturity.alpha",
  beta: "com.myoxus.diagrams.catalog.maturity.beta",
} as const;

function formatRecentDate(language: string | undefined, timestamp?: number) {
  if (!timestamp) return "";
  const date = new Date(timestamp);
  const today = new Date();
  const startOfDate = new Date(
    date.getFullYear(),
    date.getMonth(),
    date.getDate(),
  ).getTime();
  const startOfToday = new Date(
    today.getFullYear(),
    today.getMonth(),
    today.getDate(),
  ).getTime();
  const dayDelta = Math.round((startOfDate - startOfToday) / 86_400_000);

  if (dayDelta >= -1 && dayDelta <= 0) {
    return new Intl.RelativeTimeFormat(language, { numeric: "auto" }).format(
      dayDelta,
      "day",
    );
  }
  return new Intl.DateTimeFormat(language, {
    day: "numeric",
    month: "short",
    year: date.getFullYear() === today.getFullYear() ? undefined : "numeric",
  }).format(date);
}

/** Presentation only: lifecycle and access remain owned by their shared stores.
 * Missing format never authorizes a Mermaid label or loads a document to guess
 * its content. An available historical target can still open its normal route. */
function RecentDiagram({
  diagram,
  onOpen,
}: {
  diagram: DocRecord;
  onOpen: (id: string, event?: ReactMouseEvent) => void;
}) {
  const t = useI18n();
  const metadata = useLiveData(diagram.meta$);
  const lifecycle = useService(DocumentLifecycleStore);
  const state$ = useMemo(
    () => lifecycle.state$(diagram.id),
    [diagram.id, lifecycle],
  );
  const state = useLiveData(state$);
  const canRead = useGuard("Doc_Read", diagram.id, {
    revalidate: "if-missing",
  });
  const status = metadata.trash
    ? t.Deleted()
    : state === "not-found"
      ? t["com.myoxus.reference.target-unavailable"]()
      : canRead === false
        ? t["com.myoxus.no-permission"]()
        : canRead === undefined || !metadata.id
          ? t.Loading()
          : null;
  // Remote membership can await first leaf loading until the normal route is
  // opened. Metadata is already available here: do not conflate lazy source
  // loading with catalog loading or deadlock an authorized target behind it.
  const disabled =
    Boolean(metadata.trash) ||
    state === "not-found" ||
    canRead !== true ||
    !metadata.id;
  const format =
    metadata.diagramFormat === "bpmn" || metadata.diagramFormat === "mermaid"
      ? metadata.diagramFormat
      : null;
  const type = DIAGRAM_CATALOG.find(
    (entry) => entry.id === metadata.diagramType && entry.format === format,
  );
  const formatLabel =
    type?.label ??
    (format === "bpmn"
      ? "BPMN"
      : format === "mermaid"
        ? "Mermaid"
        : t["com.myoxus.diagrams.catalog.format-unavailable"]());
  // A cached root title is not permission to expose a denied document's name.
  const title =
    canRead === true ? metadata.title || t.Untitled() : t.Untitled();
  return (
    <SurfaceListItem density="compact" data-myoxus-ui-role="recent-diagram-row">
      <SurfaceListAction
        disabled={disabled}
        onClick={(event) => {
          if (!disabled) onOpen(diagram.id, event);
        }}
        onAuxClick={(event) => {
          if (!disabled && event.button === 1) {
            event.preventDefault();
            onOpen(diagram.id, event);
          }
        }}
        data-testid="recent-diagram-item"
      >
        <SurfaceListText kind="title" component="span">
          {title}
        </SurfaceListText>
        <SurfaceListMeta layout="inline">
          {status ? (
            <Text>{status}</Text>
          ) : (
            <>
              <Badge
                surface="floating"
                tone={
                  format === "bpmn"
                    ? "success"
                    : format === "mermaid"
                      ? "info"
                      : "neutral"
                }
              >
                {formatLabel}
              </Badge>
              <MyoxusText
                component="span"
                typographySlot="caption"
                tone="secondary"
              >
                {formatRecentDate(
                  t.language,
                  metadata.updatedDate ?? metadata.createDate,
                )}
              </MyoxusText>
            </>
          )}
        </SurfaceListMeta>
      </SurfaceListAction>
    </SurfaceListItem>
  );
}

export const DiagramsPage = () => {
  const t = useI18n();
  const diagramsLabel = t["com.myoxus.workspaceSubPath.diagrams"]();
  const mermaidDiagramsService = useService(MermaidDiagramsService);
  const guardService = useService(GuardService);
  const workbench = useService(WorkbenchService).workbench;
  const diagrams = useLiveData(mermaidDiagramsService.diagramDocs$);
  const listReady = useLiveData(useService(DocsService).list.isReady$);
  const [category, setCategory] = useState<DiagramCatalogCategory>("popular");
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedId, setSelectedId] =
    useState<DiagramCatalogId>(DEFAULT_CATALOG_ID);
  const creation = useLiveData(mermaidDiagramsService.creation$);
  const location = useLiveData(workbench.location$);
  const recoveryId = new URLSearchParams(location.search).get("recoverDiagram");
  const creating = Boolean(creation?.busy);
  const creationBlocked =
    creating || Boolean(creation?.failed) || Boolean(recoveryId);
  useEffect(() => {
    if (recoveryId) mermaidDiagramsService.restoreCreation(recoveryId);
  }, [mermaidDiagramsService, recoveryId]);
  const retainTarget = useCallback(
    (docId: string) => {
      const next = new URLSearchParams(location.search);
      next.set("recoverDiagram", docId);
      workbench.open(`/diagrams?${next}`, {
        at: "active",
        replaceHistory: true,
      });
    },
    [location.search, workbench],
  );
  useEffect(() => {
    if (
      !creation ||
      creation.origin === "import" ||
      creation.origin === "template-library"
    )
      return;
    if ((creation.busy || creation.failed) && !recoveryId)
      retainTarget(creation.docId);
    // Completion belongs to the currently mounted catalog, not an async event
    // callback from a page the user has already left. A remount observes it too.
    if (!creation.busy && !creation.failed && recoveryId === creation.docId) {
      const completed = mermaidDiagramsService.diagramDoc$(
        creation.docId,
      ).value;
      workbench.open(
        diagramEdgelessOpenTarget(creation.docId, {
          editBpmn: completed?.meta$.value.diagramFormat === "bpmn",
        }),
        { at: "active", replaceHistory: true },
      );
    }
  }, [creation, mermaidDiagramsService, recoveryId, retainTarget, workbench]);
  const normalizedSearch = searchQuery.trim().toLocaleLowerCase();
  const visibleCatalog = useMemo(() => {
    const entries = getDiagramCatalogEntries(category);
    if (!normalizedSearch) return entries;
    return entries.filter((entry) => {
      const description = t[DESCRIPTION_KEYS[entry.id]]();
      return `${entry.label} ${description}`
        .toLocaleLowerCase()
        .includes(normalizedSearch);
    });
  }, [category, normalizedSearch, t]);
  const visibleSelectedEntry =
    visibleCatalog.find((entry) => entry.id === selectedId) ??
    visibleCatalog[0] ??
    null;
  const recentDiagrams = useMemo(() => recentDiagramDocs(diagrams), [diagrams]);
  useEffect(() => {
    for (const diagram of recentDiagrams) {
      guardService.revalidateDocPermissionIfMissing?.("Doc_Read", diagram.id);
    }
  }, [guardService, recentDiagrams]);
  const visibleRecentDiagrams = useLiveData(
    useMemo(
      () =>
        LiveData.computed((get) => {
          if (!normalizedSearch) return recentDiagrams;
          const untitled = t.Untitled();
          return recentDiagrams.filter((diagram) => {
            if (get(guardService.can$("Doc_Read", diagram.id)) !== true) {
              return false;
            }
            const title = (
              get(diagram.meta$).title || untitled
            ).toLocaleLowerCase();
            return title.includes(normalizedSearch);
          });
        }),
      [guardService, normalizedSearch, recentDiagrams, t],
    ),
  );

  const changeCategory = useCallback((nextCategory: DiagramCatalogCategory) => {
    setCategory(nextCategory);
    setSelectedId((current) => resolveCatalogSelection(nextCategory, current));
  }, []);

  const createDiagram = useCallback(async () => {
    if (
      !visibleSelectedEntry ||
      creationBlocked ||
      mermaidDiagramsService.creation$.value?.busy
    )
      return;
    try {
      const pending =
        visibleSelectedEntry.format === "bpmn"
          ? mermaidDiagramsService.createDiagram({
              format: "bpmn",
              title: visibleSelectedEntry.label,
              type: "bpmn",
            })
          : mermaidDiagramsService.createDiagram({
              format: "mermaid",
              source: visibleSelectedEntry.source,
              edgelessPlacement: visibleSelectedEntry.edgelessPlacement,
              title: visibleSelectedEntry.label,
              type: visibleSelectedEntry.id,
            });
      const target = mermaidDiagramsService.creation$.value?.docId;
      if (target) retainTarget(target);
      await pending;
    } catch {
      notify.error({
        title: t["com.myoxus.diagrams.catalog.create-error"](),
      });
    }
  }, [
    creationBlocked,
    mermaidDiagramsService,
    retainTarget,
    visibleSelectedEntry,
    t,
  ]);

  const createDiagramFromTemplate = useCallback(
    async ({ entry, source }: DiagramTemplateSelection) => {
      if (creationBlocked || mermaidDiagramsService.creation$.value?.busy) {
        return;
      }
      const pending =
        entry.format === "bpmn"
          ? mermaidDiagramsService.createDiagram({
              format: "bpmn",
              source: remapBpmnTemplateIds(source),
              title: entry.title,
              type: "bpmn",
            })
          : (() => {
              const target = resolveMermaidTemplateCatalogTarget(
                entry.diagramType,
              );
              return mermaidDiagramsService.createDiagram({
                format: "mermaid",
                source,
                edgelessPlacement: target.edgelessPlacement,
                title: entry.title,
                type: target.catalogId,
              });
            })();
      const targetDocId = mermaidDiagramsService.creation$.value?.docId;
      if (targetDocId) retainTarget(targetDocId);
      await pending;
    },
    [creationBlocked, mermaidDiagramsService, retainTarget],
  );

  const retryCreation = async () => {
    const docId = recoveryId ?? creation?.docId;
    if (!docId || mermaidDiagramsService.creation$.value?.busy) return;
    retainTarget(docId);
    await mermaidDiagramsService.retryCreation(docId);
  };
  const discardCreation = () => {
    const docId = recoveryId ?? creation?.docId;
    if (!docId || creating) return;
    try {
      mermaidDiagramsService.discardCreation(docId);
      const next = new URLSearchParams(location.search);
      next.delete("recoverDiagram");
      workbench.open(`/diagrams${next.size ? `?${next}` : ""}`, {
        at: "active",
        replaceHistory: true,
      });
    } catch {
      notify.error(t["com.myoxus.common.operation-failed"]());
    }
  };

  const openDiagram = useCallback(
    (docId: string, event?: ReactMouseEvent) => {
      workbench.openDoc(
        { docId, mode: "edgeless" },
        { at: inferOpenMode(event) },
      );
    },
    [workbench],
  );

  return (
    <>
      <ViewTitle title={diagramsLabel} />
      <ViewIcon icon="edgeless" />
      <ViewHeader>
        <WorkbenchHeaderFrame
          data-myoxus-ui-role="diagrams-header-frame"
          title={
            <WorkbenchHeaderTitle data-myoxus-ui-role="diagrams-header-title">
              {diagramsLabel}
            </WorkbenchHeaderTitle>
          }
          right={
            <Group gap="xs" wrap="nowrap">
              <DiagramTemplatePickerPopover
                multiFamily
                triggerVariant="button"
                buttonVariant="secondary"
                triggerLabel={t[
                  "com.myoxus.editor.toolbar.diagram-templates"
                ]()}
                position="bottom-end"
                hideWhenEmpty
                hasExistingContent={false}
                disabled={creationBlocked}
                testId="diagram-template-pack-trigger"
                onSelectTemplate={createDiagramFromTemplate}
              />
              <Button
                variant="primary"
                prefix={<PlusIcon />}
                onClick={createDiagram}
                disabled={creationBlocked || !visibleSelectedEntry}
                aria-busy={creating}
                data-testid="create-selected-diagram-button"
              >
                {visibleSelectedEntry
                  ? t["com.myoxus.diagrams.catalog.create"]({
                      type: visibleSelectedEntry.label,
                    })
                  : t["com.myoxus.diagrams.catalog.new-title"]()}
              </Button>
            </Group>
          }
        />
      </ViewHeader>
      <ViewBody>
        <PageContentRail
          fill
          scroll
          spacious
          width="wide"
          data-myoxus-ui-role="diagrams-content-rail"
        >
          <Stack gap="lg" w="100%" data-myoxus-ui-role="diagram-catalog">
            <Stack gap="xs">
              <MyoxusTitle order={2} typographySlot="section-title">
                {t["com.myoxus.diagrams.catalog.new-title"]()}
              </MyoxusTitle>
              <MyoxusText tone="secondary">
                {t["com.myoxus.diagrams.catalog.new-description"]()}
              </MyoxusText>
            </Stack>

            {creation && (creation.busy || creation.failed) && (
              <Notice
                title={
                  creating
                    ? t.Loading()
                    : t["com.myoxus.diagrams.catalog.create-error"]()
                }
                tone={creating ? "info" : "error"}
                data-testid="diagram-creation-recovery"
              >
                <Stack>
                  <Text>{creation.title || t.Untitled()}</Text>
                  <Group>
                    <Button
                      variant="primary"
                      loading={creating}
                      disabled={creating}
                      onClick={retryCreation}
                    >
                      {t.Retry()}
                    </Button>
                    <Button
                      variant="secondary"
                      disabled={creating}
                      onClick={discardCreation}
                    >
                      {t["com.myoxus.moveToTrash.title"]()}
                    </Button>
                  </Group>
                </Stack>
              </Notice>
            )}

            <ListViewToolbar
              search={
                <SearchInput
                  aria-label={t["com.myoxus.common.search"]()}
                  data-testid="diagram-catalog-search"
                  onChange={setSearchQuery}
                  placeholder={t["com.myoxus.common.search"]()}
                  value={searchQuery}
                />
              }
              filters={
                <FilterBar
                  aria-label={t["com.myoxus.diagrams.catalog.categories"]()}
                >
                  {DIAGRAM_CATALOG_CATEGORIES.map((categoryId) => {
                    const active = categoryId === category;
                    return (
                      <FilterChip key={categoryId} active={active}>
                        <FilterChipTrigger
                          tone={active ? "primary" : "secondary"}
                          onClick={() => changeCategory(categoryId)}
                          aria-pressed={active}
                          data-testid={`diagram-category-${categoryId}`}
                        >
                          {t[CATEGORY_LABEL_KEYS[categoryId]]()}
                        </FilterChipTrigger>
                      </FilterChip>
                    );
                  })}
                </FilterBar>
              }
            />

            {visibleCatalog.length > 0 ? (
              <RadioCardGroup
                value={visibleSelectedEntry?.id ?? ""}
                onChange={(value) => setSelectedId(value as DiagramCatalogId)}
                aria-label={t["com.myoxus.diagrams.catalog.selection-label"]()}
              >
                <SimpleGrid cols={{ base: 2, sm: 3, lg: 4, xl: 5 }}>
                  {visibleCatalog.map((entry) => {
                    const maturity = getDiagramCatalogMaturity(entry.id);
                    return (
                      <RadioCard
                        key={entry.id}
                        value={entry.id}
                        density="compact"
                        h="100%"
                        data-testid={`diagram-type-${entry.id}`}
                        data-maturity={maturity}
                        data-myoxus-ui-role="diagram-catalog-card"
                      >
                        <Stack gap="xs" h="100%">
                          <AspectRatio
                            ratio={120 / 82}
                            w="100%"
                            aria-hidden="true"
                          >
                            <DiagramCatalogPreview kind={entry.preview} />
                          </AspectRatio>
                          <Group
                            align="center"
                            justify="space-between"
                            gap="xs"
                            wrap="nowrap"
                          >
                            <Group gap="xs" wrap="nowrap" miw={0} flex={1}>
                              <MyoxusText typographySlot="h5" truncate miw={0}>
                                {entry.label}
                              </MyoxusText>
                              {maturity !== "stable" ? (
                                <Badge
                                  tone={
                                    maturity === "beta" ? "info" : "neutral"
                                  }
                                  data-testid={`diagram-maturity-${entry.id}`}
                                  data-maturity={maturity}
                                  style={{ flexShrink: 0 }}
                                >
                                  {t[MATURITY_LABEL_KEYS[maturity]]()}
                                </Badge>
                              ) : null}
                            </Group>
                            <RadioCardIndicator />
                          </Group>
                          <MyoxusText
                            typographySlot="caption"
                            tone="secondary"
                            lineClamp={2}
                          >
                            {t[DESCRIPTION_KEYS[entry.id]]()}
                          </MyoxusText>
                          {entry.sourceOnly ? (
                            <Stack gap="xs">
                              <Badge
                                tone="info"
                                data-testid={`diagram-support-${entry.id}`}
                              >
                                {t[
                                  "com.myoxus.editor.mermaid.source-first-title"
                                ]()}
                              </Badge>
                              <MyoxusText
                                typographySlot="caption"
                                tone="secondary"
                                lineClamp={2}
                              >
                                {t[
                                  "com.myoxus.editor.mermaid.source-first-copy"
                                ]()}
                              </MyoxusText>
                            </Stack>
                          ) : null}
                        </Stack>
                      </RadioCard>
                    );
                  })}
                </SimpleGrid>
              </RadioCardGroup>
            ) : (
              <EmptyState
                cta={
                  <Button
                    onClick={() => setSearchQuery("")}
                    variant="secondary"
                  >
                    {t["com.myoxus.database.view.clear-search"]()}
                  </Button>
                }
                title={t["com.myoxus.cmdk.no-results"]()}
              />
            )}
          </Stack>

          <Stack gap="sm" w="100%" data-myoxus-ui-role="recent-diagrams">
            <MyoxusTitle order={3} typographySlot="section-title">
              {t["com.myoxus.diagrams.catalog.recent"]()}
            </MyoxusTitle>
            {recentDiagrams.length ? (
              visibleRecentDiagrams.length ? (
                <SurfaceList
                  label={t["com.myoxus.diagrams.catalog.recent"]()}
                  data-testid="recent-diagrams-list"
                >
                  {visibleRecentDiagrams.map((diagram) => (
                    <RecentDiagram
                      key={diagram.id}
                      diagram={diagram}
                      onOpen={openDiagram}
                    />
                  ))}
                </SurfaceList>
              ) : (
                <MyoxusText
                  data-testid="recent-diagrams-no-results"
                  tone="secondary"
                  typographySlot="body-small"
                >
                  {t["com.myoxus.cmdk.no-results"]()}
                </MyoxusText>
              )
            ) : listReady ? (
              <EmptyState
                title={t["com.myoxus.diagrams.catalog.recent-empty"]()}
              />
            ) : (
              <Loading />
            )}
          </Stack>
        </PageContentRail>
      </ViewBody>
    </>
  );
};

export const Component = () => <DiagramsPage />;
