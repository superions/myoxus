// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import {
  type DocumentGraphSelection,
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
  suspense: false,
  suppressErrorNotification: true,
} as const;

/**
 * Dockable Local Document Graph sidecard centered on the currently open
 * document with 1-hop / 2-hop depth control, direction filtering, and
 * one-click handoff to the full workspace Document Graph.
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
          first: 80,
          includeOccurrences: false,
        },
      },
    },
    LOCAL_GRAPH_QUERY_CONFIG,
  );

  const graph = useMemo(() => {
    const response = (data as DocumentGraphQuery | undefined)?.workspace
      ?.documentGraph;
    return response
      ? normalizeDocumentGraphResponse(response, workspaceId)
      : null;
  }, [data, workspaceId]);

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
    <DetailPageContextScrollRoot data-testid="document-local-graph-sidecard">
      <Stack pb="xs">
        <Group justify="space-between" wrap="nowrap">
          <MyoxusSegmentedControl
            layout="inline"
            data={depthData}
            value={depth}
            onChange={(next) => {
              if (next === "1" || next === "2") setDepth(next);
            }}
            testId="local-graph-depth-control"
          />
          <Group wrap="nowrap">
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

        {isLoading ? (
          <Stack align="center" justify="center" mih="12rem">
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
          <Box miw={0} data-testid="local-graph-canvas-wrapper">
            <Suspense
              fallback={
                <Stack align="center" justify="center" mih="18rem">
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
                }}
              />
            </Suspense>
          </Box>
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
