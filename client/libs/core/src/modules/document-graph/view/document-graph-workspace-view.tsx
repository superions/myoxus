// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import { DocsService } from "@myoxus/core/modules/doc";
import {
  documentGraphTargetKey,
  type DocumentGraphNodeModel,
  type DocumentGraphSelection,
  type DocumentGraphViewModel,
  normalizeDocumentGraphResponse,
} from "@myoxus/core/modules/document-graph/model";
import {
  DocumentGraphFlow,
  type GraphColorBy,
  type GraphNodeDisplayMode,
  type GraphNodeTagInfo,
} from "@myoxus/core/modules/document-graph/visual/graph-flow";
import { GuardService } from "@myoxus/core/modules/permissions";
import {
  TagService,
  workspaceTagColorRoleOrGrey,
} from "@myoxus/core/modules/tag";
import {
  ViewContextSurface,
  ViewService,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import {
  WorkspaceService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import {
  DocumentGraphDirection,
  type DocumentGraphMetadataFilterInput,
  type DocumentGraphQuery,
  documentGraphQuery,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { InfoIcon, NetworkIcon } from "@myoxus/icons/react";
import {
  LiveData,
  useLiveData,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import {
  EmptyState,
  EmptyStateTitle,
  Group,
  Loading,
  MyoxusText,
  PageContentRail,
  Stack,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { DocumentGraphDetails } from "./document-graph-details";
import {
  DocumentGraphToolbar,
  type GraphFocusDepth,
  type GraphScopeMode,
} from "./document-graph-toolbar";
import { useDocumentGraphFilterOptions } from "./filter-options";

const GRAPH_QUERY_CONFIG = {
  keepPreviousData: true,
  suspense: false,
  suppressErrorNotification: true,
} as const;
const GRAPH_VIEW_FAMILY = ["graph"] as const;

// Matches server DocumentGraphLimits::default() (first = 250).
export const GRAPH_QUERY_FIRST = 250;
export const GRAPH_EDGE_LIMIT = 250;
export const GRAPH_NODE_LIMIT = 250;

function isReadableLocalDocumentNode(
  node: DocumentGraphNodeModel,
  workspaceId: string,
): boolean {
  return Boolean(
    node.docId &&
    !node.deleted &&
    !node.redacted &&
    (!workspaceId || !node.workspaceId || node.workspaceId === workspaceId),
  );
}

/**
 * Picks a deterministic readable focus target within the active workspace when
 * entering Focused Ego Mode from Workspace Overview: prefers the currently
 * selected readable local document, otherwise selects the highest-degree
 * readable local document in the active graph.
 */
export function resolveReadableFocusCandidate(
  graph: DocumentGraphViewModel | null,
  selection: DocumentGraphSelection | null,
): string | undefined {
  if (!graph) return undefined;
  if (selection?.kind === "document") {
    const selectedNode = graph.nodes.find((node) => node.key === selection.id);
    if (
      selectedNode &&
      isReadableLocalDocumentNode(selectedNode, graph.workspaceId)
    ) {
      return selectedNode.docId!;
    }
  }

  const readableNodes = graph.nodes.filter((node) =>
    isReadableLocalDocumentNode(node, graph.workspaceId),
  );
  if (readableNodes.length === 0) return undefined;

  const degreeByKey = new Map<string, number>();
  for (const edge of graph.edges) {
    degreeByKey.set(edge.sourceKey, (degreeByKey.get(edge.sourceKey) ?? 0) + 1);
    if (edge.targetKey !== edge.sourceKey) {
      degreeByKey.set(
        edge.targetKey,
        (degreeByKey.get(edge.targetKey) ?? 0) + 1,
      );
    }
  }
  for (const ref of graph.databaseReferences) {
    const targetKey = documentGraphTargetKey(
      ref.targetWorkspaceId,
      ref.targetDocId,
      ref.rawTargetDocId,
    );
    degreeByKey.set(targetKey, (degreeByKey.get(targetKey) ?? 0) + 1);
  }

  const sorted = [...readableNodes].sort(
    (left, right) =>
      (degreeByKey.get(right.key) ?? 0) - (degreeByKey.get(left.key) ?? 0) ||
      left.label.localeCompare(right.label) ||
      left.key.localeCompare(right.key),
  );
  return sorted[0]?.docId ?? undefined;
}

export function DocumentGraphWorkspaceView() {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const workspaceId = workspace.id;
  const workspaces = useService(WorkspacesService);
  const { jumpToPage } = useNavigateHelper();
  const workbench = useService(WorkbenchService).workbench;
  const view = useService(ViewService).view;
  const docsService = useServiceOptional(DocsService);
  const tagService = useServiceOptional(TagService);
  const filterOptions = useDocumentGraphFilterOptions(workspaceId);
  const location = useLiveData(view.location$);
  const focusDocIdParam = useMemo(
    () => new URLSearchParams(location.search).get("focusDocId") || undefined,
    [location.search],
  );
  const appliedFocusParamRef = useRef<string | undefined>(undefined);

  const scope: GraphScopeMode = focusDocIdParam ? "focus" : "overview";
  const [focusDepth, setFocusDepth] = useState<GraphFocusDepth>(1);
  const [direction, setDirection] = useState<DocumentGraphDirection>(
    DocumentGraphDirection.Both,
  );
  const [metadataFilter, setMetadataFilter] =
    useState<DocumentGraphMetadataFilterInput>();
  const [showOrphans, setShowOrphans] = useState(false);
  const [colorBy, setColorBy] = useState<GraphColorBy>("none");
  const [nodeDisplayMode, setNodeDisplayMode] =
    useState<GraphNodeDisplayMode>("auto");
  const [selectedTagIds, setSelectedTagIds] = useState<string[]>([]);
  const [selection, setSelection] = useState<DocumentGraphSelection | null>(
    null,
  );

  const tagMetas = useLiveData(tagService?.tagList.tagMetas$);
  const tagOptions = useMemo(
    () =>
      (tagMetas ?? [])
        .filter((tag) => !tag.archived)
        .map((tag) => ({ value: tag.id, label: tag.name })),
    [tagMetas],
  );

  const { data, error, isLoading } = useQuery(
    {
      query: documentGraphQuery,
      variables: {
        workspaceId,
        input: {
          focusDocId: focusDocIdParam,
          depth: scope === "focus" ? focusDepth : undefined,
          direction,
          first: GRAPH_QUERY_FIRST,
          includeOccurrences: false,
          includeOrphans: scope === "overview" ? showOrphans : false,
          metadataFilter: metadataFilter
            ? {
                statuses: metadataFilter.statuses,
                documentTypes: metadataFilter.documentTypes,
                classifications: metadataFilter.classifications,
              }
            : undefined,
        },
      },
    },
    GRAPH_QUERY_CONFIG,
  );

  const rawGraph = useMemo(() => {
    const response = (data as DocumentGraphQuery | undefined)?.workspace
      ?.documentGraph;
    return response
      ? normalizeDocumentGraphResponse(response, workspaceId)
      : null;
  }, [data, workspaceId]);

  const docIdsKey = useMemo(
    () =>
      rawGraph
        ? rawGraph.nodes
            .map((node) => node.docId)
            .filter((id): id is string => Boolean(id))
            .sort()
            .join(",")
        : "",
    [rawGraph],
  );

  const nodeTagState$ = useMemo(() => {
    if (!docsService || !tagService || !docIdsKey) {
      return new LiveData<{
        byDocId: Map<string, GraphNodeTagInfo[]>;
        idsByDocId: Map<string, Set<string>>;
      }>({ byDocId: new Map(), idsByDocId: new Map() });
    }
    const docIds = docIdsKey.split(",").filter(Boolean);
    return LiveData.computed((get) => {
      const metas = get(tagService.tagList.tagMetas$);
      const metaById = new Map(metas.map((meta) => [meta.id, meta]));
      const byDocId = new Map<string, GraphNodeTagInfo[]>();
      const idsByDocId = new Map<string, Set<string>>();
      for (const docId of docIds) {
        const record = get(docsService.list.doc$(docId));
        if (!record) continue;
        const tagIds = get(record.tagIds$) ?? [];
        if (tagIds.length === 0) continue;
        idsByDocId.set(docId, new Set(tagIds));
        const infos: GraphNodeTagInfo[] = [];
        for (const tagId of tagIds) {
          const meta = metaById.get(tagId);
          if (!meta) continue;
          infos.push({
            name: meta.name,
            color: workspaceTagColorRoleOrGrey(meta.color),
          });
        }
        if (infos.length > 0) {
          byDocId.set(docId, infos);
        }
      }
      return { byDocId, idsByDocId };
    });
  }, [docIdsKey, docsService, tagService]);

  const nodeTagState = useLiveData(nodeTagState$);

  const graph = useMemo<DocumentGraphViewModel | null>(() => {
    if (!rawGraph) return null;
    if (selectedTagIds.length === 0) return rawGraph;
    const wantedTags = new Set(selectedTagIds);
    const matchingNodes = rawGraph.nodes.filter((node) => {
      if (!node.docId) return false;
      const docTags = nodeTagState.idsByDocId.get(node.docId);
      if (!docTags) return false;
      for (const tagId of wantedTags) {
        if (docTags.has(tagId)) return true;
      }
      return false;
    });
    const visibleNodeKeys = new Set(matchingNodes.map((node) => node.key));
    const filteredEdges = rawGraph.edges.filter(
      (edge) =>
        visibleNodeKeys.has(edge.sourceKey) &&
        visibleNodeKeys.has(edge.targetKey),
    );
    const filteredDatabaseRefs = rawGraph.databaseReferences.filter((ref) =>
      visibleNodeKeys.has(
        documentGraphTargetKey(
          ref.targetWorkspaceId,
          ref.targetDocId,
          ref.rawTargetDocId,
        ),
      ),
    );
    const visibleDatabaseIds = new Set(
      filteredDatabaseRefs.map((ref) => ref.databaseId),
    );
    return {
      ...rawGraph,
      nodes: matchingNodes,
      edges: filteredEdges,
      databaseReferences: filteredDatabaseRefs,
      databases: rawGraph.databases
        .filter((db) => visibleDatabaseIds.has(db.id))
        .map((db) => ({
          ...db,
          references: filteredDatabaseRefs.filter(
            (ref) => ref.databaseId === db.id,
          ),
        })),
    };
  }, [nodeTagState.idsByDocId, rawGraph, selectedTagIds]);

  const focusCandidateDocId = useMemo(
    () => resolveReadableFocusCandidate(graph, selection),
    [graph, selection],
  );

  const isTruncated = Boolean(
    rawGraph &&
    (rawGraph.edges.length >= GRAPH_EDGE_LIMIT ||
      rawGraph.nodes.length >= GRAPH_NODE_LIMIT),
  );

  const replaceFocusDocId = useCallback(
    (nextFocusDocId: string | undefined) => {
      const params = new URLSearchParams(location.search);
      if (nextFocusDocId) {
        params.set("focusDocId", nextFocusDocId);
        setFocusDepth(1);
      } else {
        params.delete("focusDocId");
        appliedFocusParamRef.current = undefined;
        setSelection(null);
      }
      const nextSearch = params.toString();
      view.replace({
        pathname: location.pathname,
        search: nextSearch ? `?${nextSearch}` : "",
        hash: location.hash,
      });
    },
    [location.hash, location.pathname, location.search, view],
  );

  const handleScopeChange = useCallback(
    (nextScope: GraphScopeMode) => {
      if (nextScope === "overview") {
        replaceFocusDocId(undefined);
        return;
      }
      if (focusDocIdParam) return;
      if (focusCandidateDocId) {
        replaceFocusDocId(focusCandidateDocId);
      }
    },
    [focusCandidateDocId, focusDocIdParam, replaceFocusDocId],
  );

  const handleFocusDocument = useCallback(
    (docId: string) => {
      replaceFocusDocId(docId);
    },
    [replaceFocusDocId],
  );

  useEffect(() => {
    if (!focusDocIdParam) {
      appliedFocusParamRef.current = undefined;
      return;
    }
    if (!graph) return;
    if (appliedFocusParamRef.current === focusDocIdParam) return;
    const match =
      graph.nodes.find(
        (node) =>
          node.docId === focusDocIdParam &&
          (!graph.workspaceId ||
            !node.workspaceId ||
            node.workspaceId === graph.workspaceId),
      ) ?? graph.nodes.find((node) => node.docId === focusDocIdParam);
    if (match) {
      appliedFocusParamRef.current = focusDocIdParam;
      setSelection({ kind: "document", id: match.key });
    }
  }, [focusDocIdParam, graph]);

  const openDocument = useCallback(
    async (docId: string, targetWorkspaceId: string) => {
      const opened =
        targetWorkspaceId !== workspaceId
          ? workspaces.openByWorkspaceId(targetWorkspaceId)
          : undefined;
      const target =
        targetWorkspaceId === workspaceId ? workspace : opened?.workspace;
      if (!target) return;
      try {
        if (!(await target.scope.get(GuardService).can("Doc_Read", docId)))
          return;
        if (targetWorkspaceId === workspaceId)
          workbench.openDoc(docId, { at: "active" });
        else jumpToPage(targetWorkspaceId, docId);
      } finally {
        opened?.dispose();
      }
    },
    [workbench, workspace, workspaceId, workspaces, jumpToPage],
  );
  const openDatabase = useCallback(
    (databaseId: string) =>
      workbench.open(`/databases/${databaseId}`, { at: "active" }),
    [workbench],
  );
  const select = useCallback((nextSelection: DocumentGraphSelection | null) => {
    setSelection(nextSelection);
  }, []);
  const showDetails = useCallback(() => {
    view.showTool("graph-details");
  }, [view]);

  useEffect(() => {
    if (!graph || !selection) return;
    const stillAvailable =
      selection?.kind === "document"
        ? graph.nodes.some((node) => node.key === selection.id)
        : selection?.kind === "database"
          ? graph.databases.some((database) => database.id === selection.id)
          : false;
    if (!stillAvailable) setSelection(null);
  }, [graph, selection]);

  useEffect(() => {
    if (selection) view.showDefaultTool("graph-details");
  }, [selection, view]);

  const hasRenderableGraph = Boolean(
    graph &&
    (graph.edges.length > 0 ||
      graph.databaseReferences.length > 0 ||
      (scope === "focus" && graph.nodes.length > 0) ||
      (scope === "overview" && showOrphans && graph.nodes.length > 0)),
  );

  return (
    <>
      <PageContentRail
        fill
        scroll
        width="full"
        data-myoxus-ui-role="document-graph-content-rail"
      >
        <Stack
          flex="1 1 auto"
          mih={0}
          data-myoxus-ui-role="document-graph-workspace"
        >
          <DocumentGraphToolbar
            canFocus={Boolean(focusCandidateDocId)}
            colorBy={colorBy}
            direction={direction}
            filterOptions={filterOptions.options}
            filterOptionsLoading={filterOptions.loading}
            focusDepth={focusDepth}
            graph={graph}
            metadataFilter={metadataFilter}
            nodeDisplayMode={nodeDisplayMode}
            scope={scope}
            selectedTagIds={selectedTagIds}
            selection={
              (isLoading && !graph) || error || !graph ? null : selection
            }
            showOrphans={showOrphans}
            tagOptions={tagOptions}
            onColorByChange={setColorBy}
            onDirectionChange={setDirection}
            onFocusDepthChange={setFocusDepth}
            onMetadataFilterChange={setMetadataFilter}
            onNodeDisplayModeChange={setNodeDisplayMode}
            onScopeChange={handleScopeChange}
            onSelect={select}
            onSelectedTagIdsChange={setSelectedTagIds}
            onShowDetails={showDetails}
            onShowOrphansChange={setShowOrphans}
          />
          {!(isLoading && !graph) && !error && isTruncated && graph ? (
            <Group
              gap="xs"
              wrap="nowrap"
              data-testid="document-graph-truncation-notice"
            >
              <InfoIcon />
              <MyoxusText typographySlot="caption" tone="secondary">
                {t["com.myoxus.documentGraph.status.truncated"]({
                  shown: String(graph.nodes.length),
                })}
              </MyoxusText>
            </Group>
          ) : null}
          {isLoading && !graph ? (
            <Stack
              align="center"
              data-testid="document-graph-loading"
              flex="1 1 auto"
              justify="center"
              mih={0}
              w="100%"
            >
              <Loading />
            </Stack>
          ) : error ? (
            <EmptyState
              title={
                <EmptyStateTitle icon={<NetworkIcon />}>
                  {t["com.myoxus.documentGraph.error.title"]()}
                </EmptyStateTitle>
              }
              description={t["com.myoxus.documentGraph.error.description"]()}
              data-testid="document-graph-error"
            />
          ) : !graph || !hasRenderableGraph ? (
            <EmptyState
              title={
                <EmptyStateTitle icon={<NetworkIcon />}>
                  {t["com.myoxus.documentGraph.empty.title"]()}
                </EmptyStateTitle>
              }
              description={t["com.myoxus.documentGraph.empty.description"]()}
              data-testid="document-graph-empty"
            />
          ) : (
            <DocumentGraphFlow
              colorBy={colorBy}
              focusDocId={focusDocIdParam}
              graph={graph}
              layoutMode={scope === "focus" ? "focus" : "force"}
              nodeDisplayMode={nodeDisplayMode}
              nodeTagsByDocId={nodeTagState.byDocId}
              selection={selection}
              onSelect={select}
              onOpenDocument={openDocument}
              onOpenDatabase={openDatabase}
              labels={{
                redacted: t["com.myoxus.documentGraph.state.redacted"](),
                deleted: t["com.myoxus.documentGraph.state.deleted"](),
                document: t["Page"](),
                database: t["com.myoxus.common.kind.database"](),
                edgeCount: (count) =>
                  t["com.myoxus.documentGraph.status.edges"]({
                    count: String(count),
                  }),
                zoomIn: t["com.myoxus.documentGraph.visual.zoom-in"](),
                zoomOut: t["com.myoxus.documentGraph.visual.zoom-out"](),
                fitView: t["com.myoxus.documentGraph.visual.fit"](),
                centerFocus:
                  t["com.myoxus.documentGraph.visual.center-focus"](),
                minimap: t["com.myoxus.documentGraph.visual.minimap"](),
              }}
            />
          )}
        </Stack>
      </PageContentRail>
      {graph && selection ? (
        <ViewContextSurface
          surfaceId="graph-details"
          order={10}
          label={t["com.myoxus.documentGraph.title"]()}
          tooltip={t["com.myoxus.documentGraph.title"]()}
          icon={<NetworkIcon />}
          viewFamilies={GRAPH_VIEW_FAMILY}
        >
          <DocumentGraphDetails
            focusDocId={focusDocIdParam}
            graph={graph}
            selection={selection}
            onFocusDocument={handleFocusDocument}
            onOpenDocument={openDocument}
            onOpenDatabase={openDatabase}
          />
        </ViewContextSurface>
      ) : null}
    </>
  );
}
