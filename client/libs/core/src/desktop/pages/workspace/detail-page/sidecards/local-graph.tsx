// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import {
  documentGraphTargetKey,
  type DocumentGraphSelection,
  type DocumentGraphViewModel,
  normalizeDocumentGraphResponse,
} from "@myoxus/core/modules/document-graph/model";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import {
  WorkspaceService,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import {
  DocumentGraphDirection,
  type DocumentGraphQuery,
  documentGraphQuery,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { ExpandFullIcon, NetworkIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import {
  Box,
  Button,
  DetailPageContextScrollRoot,
  EmptyState,
  EmptyStateTitle,
  Group,
  IconButton,
  Loading,
  Menu,
  MenuItem,
  MenuPanel,
  MyoxusSegmentedControl,
  Stack,
} from "@myoxus/ui-facade";
import { lazy, Suspense, useCallback, useMemo, useState } from "react";

const DocumentGraphFlow = lazy(async () => ({
  default: (
    await import("@myoxus/core/modules/document-graph/visual/graph-flow")
  ).DocumentGraphFlow,
}));

const LOCAL_GRAPH_QUERY_CONFIG = {
  keepPreviousData: true,
  suspense: false,
  suppressErrorNotification: true,
} as const;

export const LOCAL_GRAPH_MAX_NEIGHBORS = 24;

/**
 * Deterministically bounds high-degree hub neighborhoods for the narrow right
 * rail so local graphs stay legible while exposing an exact overflow count to
 * hand off into the full workspace graph.
 */
export function capLocalGraphNeighborhood(
  graph: DocumentGraphViewModel,
  focusDocId: string,
  depth: 1 | 2,
  maxNonFocusNodes = LOCAL_GRAPH_MAX_NEIGHBORS,
): { graph: DocumentGraphViewModel; hiddenCount: number } {
  const focusNode =
    graph.nodes.find(
      (node) =>
        node.docId === focusDocId &&
        (!graph.workspaceId ||
          !node.workspaceId ||
          node.workspaceId === graph.workspaceId),
    ) ?? graph.nodes.find((node) => node.docId === focusDocId);
  if (!focusNode) {
    return { graph, hiddenCount: 0 };
  }

  const nonFocusNodes = graph.nodes.filter(
    (node) => node.key !== focusNode.key,
  );
  if (nonFocusNodes.length <= maxNonFocusNodes) {
    return { graph, hiddenCount: 0 };
  }

  let keptNonFocus: typeof nonFocusNodes;
  if (depth === 1) {
    const directOccurrenceByKey = new Map<string, number>();
    for (const edge of graph.edges) {
      if (
        edge.sourceKey === focusNode.key &&
        edge.targetKey !== focusNode.key
      ) {
        directOccurrenceByKey.set(
          edge.targetKey,
          (directOccurrenceByKey.get(edge.targetKey) ?? 0) +
            edge.occurrenceCount,
        );
      } else if (
        edge.targetKey === focusNode.key &&
        edge.sourceKey !== focusNode.key
      ) {
        directOccurrenceByKey.set(
          edge.sourceKey,
          (directOccurrenceByKey.get(edge.sourceKey) ?? 0) +
            edge.occurrenceCount,
        );
      }
    }
    const rankedNonFocus = [...nonFocusNodes].sort(
      (left, right) =>
        (directOccurrenceByKey.get(right.key) ?? 0) -
          (directOccurrenceByKey.get(left.key) ?? 0) ||
        left.label.localeCompare(right.label) ||
        left.key.localeCompare(right.key),
    );
    keptNonFocus = rankedNonFocus.slice(0, maxNonFocusNodes);
  } else {
    const subgraphDegreeByKey = new Map<string, number>();
    const maxIncidentOccurrenceByKey = new Map<string, number>();
    const adjacency = new Map<string, Set<string>>();
    const addAdj = (a: string, b: string) => {
      if (a === b) return;
      let setA = adjacency.get(a);
      if (!setA) {
        setA = new Set();
        adjacency.set(a, setA);
      }
      setA.add(b);
    };

    for (const edge of graph.edges) {
      addAdj(edge.sourceKey, edge.targetKey);
      addAdj(edge.targetKey, edge.sourceKey);
      subgraphDegreeByKey.set(
        edge.sourceKey,
        (subgraphDegreeByKey.get(edge.sourceKey) ?? 0) + 1,
      );
      if (edge.targetKey !== edge.sourceKey) {
        subgraphDegreeByKey.set(
          edge.targetKey,
          (subgraphDegreeByKey.get(edge.targetKey) ?? 0) + 1,
        );
      }
      maxIncidentOccurrenceByKey.set(
        edge.sourceKey,
        Math.max(
          maxIncidentOccurrenceByKey.get(edge.sourceKey) ?? 0,
          edge.occurrenceCount,
        ),
      );
      maxIncidentOccurrenceByKey.set(
        edge.targetKey,
        Math.max(
          maxIncidentOccurrenceByKey.get(edge.targetKey) ?? 0,
          edge.occurrenceCount,
        ),
      );
    }
    for (const ref of graph.databaseReferences) {
      const targetKey = documentGraphTargetKey(
        ref.targetWorkspaceId,
        ref.targetDocId,
        ref.rawTargetDocId,
      );
      subgraphDegreeByKey.set(
        targetKey,
        (subgraphDegreeByKey.get(targetKey) ?? 0) + 1,
      );
    }
    const rankedNonFocus = [...nonFocusNodes].sort(
      (left, right) =>
        (subgraphDegreeByKey.get(right.key) ?? 0) -
          (subgraphDegreeByKey.get(left.key) ?? 0) ||
        (maxIncidentOccurrenceByKey.get(right.key) ?? 0) -
          (maxIncidentOccurrenceByKey.get(left.key) ?? 0) ||
        left.label.localeCompare(right.label) ||
        left.key.localeCompare(right.key),
    );

    // Preserve deterministic depth-2 rank order while guaranteeing every kept
    // node remains connected to focusNode via retained edges (no floating 2-hop islands).
    const initialCandidateKeys = new Set([
      focusNode.key,
      ...rankedNonFocus.slice(0, maxNonFocusNodes).map((node) => node.key),
    ]);
    const reachable = new Set<string>([focusNode.key]);
    const queue = [focusNode.key];
    let head = 0;
    while (head < queue.length) {
      const current = queue[head]!;
      head += 1;
      for (const neighbor of adjacency.get(current) ?? []) {
        if (initialCandidateKeys.has(neighbor) && !reachable.has(neighbor)) {
          reachable.add(neighbor);
          queue.push(neighbor);
        }
      }
    }

    keptNonFocus = rankedNonFocus
      .slice(0, maxNonFocusNodes)
      .filter((node) => reachable.has(node.key));
    const keptSet = new Set(keptNonFocus.map((node) => node.key));

    // Backfill remaining slots in exact rank order from candidates connected to
    // the already-reachable subgraph.
    let progress = true;
    while (keptNonFocus.length < maxNonFocusNodes && progress) {
      progress = false;
      for (const candidate of rankedNonFocus) {
        if (keptNonFocus.length >= maxNonFocusNodes) break;
        if (keptSet.has(candidate.key)) continue;
        const neighbors = adjacency.get(candidate.key);
        let touchesReachable = false;
        if (neighbors) {
          for (const neighbor of neighbors) {
            if (reachable.has(neighbor)) {
              touchesReachable = true;
              break;
            }
          }
        }
        if (touchesReachable) {
          keptNonFocus.push(candidate);
          keptSet.add(candidate.key);
          reachable.add(candidate.key);
          progress = true;
          // Restart scan so a higher-ranked 2-hop node whose bridge was just
          // added can now be admitted before lower-ranked nodes.
          break;
        }
      }
    }
  }

  const keptNodeKeys = new Set([
    focusNode.key,
    ...keptNonFocus.map((node) => node.key),
  ]);
  const filteredNodes = [focusNode, ...keptNonFocus];
  const filteredEdges = graph.edges.filter(
    (edge) =>
      keptNodeKeys.has(edge.sourceKey) && keptNodeKeys.has(edge.targetKey),
  );
  const filteredDatabaseRefs = graph.databaseReferences.filter((ref) =>
    keptNodeKeys.has(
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
    graph: {
      ...graph,
      nodes: filteredNodes,
      edges: filteredEdges,
      databaseReferences: filteredDatabaseRefs,
      databases: graph.databases
        .filter((db) => visibleDatabaseIds.has(db.id))
        .map((db) => ({
          ...db,
          references: filteredDatabaseRefs.filter(
            (ref) => ref.databaseId === db.id,
          ),
        })),
    },
    hiddenCount: nonFocusNodes.length - keptNonFocus.length,
  };
}

/**
 * Dockable Local Document Graph sidecard centered on the currently open
 * document with 1-hop / 2-hop depth control, direction filtering, top-24
 * deterministic neighborhood capping, and one-click handoff to the full
 * workspace Document Graph in Focused Ego Mode.
 *
 * React Flow is lazily loaded only when this sidecard is opened so core
 * document routes stay free of heavy graph runtime bundles.
 */
export function DocumentLocalGraphSidecard({ docId }: { docId: string }) {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const workspaceId = workspace.id;
  const workspaces = useService(WorkspacesService);
  const workbench = useService(WorkbenchService).workbench;
  const { jumpToPage } = useNavigateHelper();

  const [depth, setDepth] = useState<"1" | "2">("1");
  const [direction, setDirection] = useState<DocumentGraphDirection>(
    DocumentGraphDirection.Both,
  );
  const [selection, setSelection] = useState<DocumentGraphSelection | null>(
    null,
  );

  const { data, error, isLoading } = useQuery(
    {
      query: documentGraphQuery,
      variables: {
        workspaceId,
        input: {
          focusDocId: docId,
          direction,
          depth: Number(depth),
          first: 250,
          includeOccurrences: false,
        },
      },
    },
    LOCAL_GRAPH_QUERY_CONFIG,
  );

  const rawGraph = useMemo(() => {
    const response = (data as DocumentGraphQuery | undefined)?.workspace
      ?.documentGraph;
    return response
      ? normalizeDocumentGraphResponse(response, workspaceId)
      : null;
  }, [data, workspaceId]);

  const capped = useMemo(() => {
    if (!rawGraph) return null;
    return capLocalGraphNeighborhood(
      rawGraph,
      docId,
      depth === "2" ? 2 : 1,
      LOCAL_GRAPH_MAX_NEIGHBORS,
    );
  }, [depth, docId, rawGraph]);

  const graph = capped?.graph ?? null;
  const hiddenCount = capped?.hiddenCount ?? 0;

  const openDocument = useCallback(
    async (targetDocId: string, targetWorkspaceId: string) => {
      const opened =
        targetWorkspaceId !== workspaceId
          ? workspaces.openByWorkspaceId(targetWorkspaceId)
          : undefined;
      const target =
        targetWorkspaceId === workspaceId ? workspace : opened?.workspace;
      if (!target) return;
      try {
        if (
          !(await target.scope.get(GuardService).can("Doc_Read", targetDocId))
        )
          return;
        if (targetWorkspaceId === workspaceId) {
          workbench.openDoc(targetDocId, { at: "active" });
        } else {
          jumpToPage(targetWorkspaceId, targetDocId);
        }
      } finally {
        opened?.dispose();
      }
    },
    [jumpToPage, workbench, workspace, workspaceId, workspaces],
  );

  const openDatabase = useCallback(
    (databaseId: string) =>
      workbench.open(`/databases/${databaseId}`, { at: "active" }),
    [workbench],
  );

  const openFullGraph = useCallback(() => {
    workbench.open(`/all?view=graph&focusDocId=${encodeURIComponent(docId)}`, {
      at: "active",
    });
  }, [docId, workbench]);

  const depthData = useMemo(
    () => [
      {
        value: "1",
        label: t["com.myoxus.documentGraph.local.depth-one"](),
      },
      {
        value: "2",
        label: t["com.myoxus.documentGraph.local.depth-two"](),
      },
    ],
    [t],
  );

  const hasConnections = Boolean(
    graph && (graph.edges.length > 0 || graph.databaseReferences.length > 0),
  );

  return (
    <DetailPageContextScrollRoot
      display="flex"
      flex="1 1 auto"
      flexDirection="column"
      h="100%"
      minHeight={0}
      data-testid="document-local-graph-sidecard"
    >
      <Stack flex="1 1 auto" h="100%" mih={0} pb="xs">
        <Group flex="0 0 auto" gap="xs" justify="space-between" wrap="wrap">
          <MyoxusSegmentedControl
            layout="inline"
            data={depthData}
            value={depth}
            onChange={(next) => {
              if (next === "1" || next === "2") setDepth(next);
            }}
            testId="local-graph-depth-control"
          />
          <Group gap="xs" wrap="nowrap">
            <Menu
              items={
                <MenuPanel>
                  {[
                    DocumentGraphDirection.Both,
                    DocumentGraphDirection.Incoming,
                    DocumentGraphDirection.Outgoing,
                  ].map((value) => (
                    <MenuItem
                      key={value}
                      selected={direction === value}
                      onSelect={() => setDirection(value)}
                    >
                      {directionLabel(t, value)}
                    </MenuItem>
                  ))}
                </MenuPanel>
              }
            >
              <Button
                size="compact"
                variant="secondary"
                prefix={<NetworkIcon />}
                data-testid="local-graph-direction-trigger"
              >
                {directionLabel(t, direction)}
              </Button>
            </Menu>
            <IconButton
              size="sm"
              icon={<ExpandFullIcon />}
              aria-label={t["com.myoxus.documentGraph.local.open-full"]()}
              tooltip={t["com.myoxus.documentGraph.local.open-full"]()}
              onClick={openFullGraph}
              data-testid="local-graph-open-full"
            />
          </Group>
        </Group>

        {isLoading &&
        (!graph || !rawGraph?.nodes.some((node) => node.docId === docId)) ? (
          <Stack align="center" flex="1 1 auto" justify="center" mih="12rem">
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
            data-testid="local-graph-error"
          />
        ) : !graph || !hasConnections ? (
          <EmptyState
            title={
              <EmptyStateTitle icon={<NetworkIcon />}>
                {t["com.myoxus.documentGraph.empty.title"]()}
              </EmptyStateTitle>
            }
            description={t["com.myoxus.documentGraph.empty.description"]()}
            data-testid="local-graph-empty"
          />
        ) : (
          <>
            <Stack
              flex="1 1 auto"
              h="100%"
              mih="24rem"
              miw={0}
              data-testid="local-graph-canvas-wrapper"
            >
              <Suspense
                fallback={
                  <Stack
                    align="center"
                    flex="1 1 auto"
                    justify="center"
                    mih="24rem"
                  >
                    <Loading />
                  </Stack>
                }
              >
                <DocumentGraphFlow
                  compact
                  focusDocId={docId}
                  graph={graph}
                  selection={selection}
                  onSelect={setSelection}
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
                  }}
                />
              </Suspense>
            </Stack>
            {hiddenCount > 0 ? (
              <Box flex="0 0 auto">
                <Button
                  size="compact"
                  variant="secondary"
                  block
                  prefix={<ExpandFullIcon />}
                  onClick={openFullGraph}
                  data-testid="local-graph-more-in-full"
                >
                  {t["com.myoxus.documentGraph.local.more-in-full"]({
                    count: String(hiddenCount),
                  })}
                </Button>
              </Box>
            ) : null}
          </>
        )}
      </Stack>
    </DetailPageContextScrollRoot>
  );
}

function directionLabel(
  t: ReturnType<typeof useI18n>,
  value: DocumentGraphDirection,
) {
  switch (value) {
    case DocumentGraphDirection.Incoming:
      return t["com.myoxus.documentGraph.direction.incoming"]();
    case DocumentGraphDirection.Outgoing:
      return t["com.myoxus.documentGraph.direction.outgoing"]();
    case DocumentGraphDirection.Both:
    default:
      return t["com.myoxus.documentGraph.direction.both"]();
  }
}
