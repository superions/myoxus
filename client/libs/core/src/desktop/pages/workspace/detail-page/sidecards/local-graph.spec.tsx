// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

// @vitest-environment happy-dom
import {
  DocumentGraphDirection,
  DocumentGraphLinkKind,
  DocumentGraphStaleState,
  DocumentGraphTargetState,
} from "@myoxus/graphql";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const { mockOpen, mockOpenDoc, mockUseQuery } = vi.hoisted(() => ({
  mockOpen: vi.fn(),
  mockOpenDoc: vi.fn(),
  mockUseQuery: vi.fn(),
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {},
      {
        get: (_, prop) => (args?: Record<string, string>) =>
          args ? `${String(prop)}:${JSON.stringify(args)}` : String(prop),
      },
    ),
}));

vi.mock("@myoxus/core/components/hooks/use-query", () => ({
  useQuery: (...args: unknown[]) => mockUseQuery(...args),
}));

vi.mock("@myoxus/core/components/hooks/use-navigate-helper", () => ({
  useNavigateHelper: () => ({ jumpToPage: vi.fn() }),
}));

vi.mock("@myoxus/core/modules/document-graph/visual/graph-flow", () => ({
  DocumentGraphFlow: ({
    compact,
    focusDocId,
    graph,
  }: {
    compact?: boolean;
    focusDocId?: string;
    graph: { nodes: Array<{ label: string }>; edges: unknown[] };
  }) => (
    <div
      data-testid="mock-document-graph-flow"
      data-compact={String(Boolean(compact))}
      data-focus={focusDocId ?? ""}
      data-node-count={String(graph.nodes.length)}
      data-edge-count={String(graph.edges.length)}
    />
  ),
}));

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  return {
    ...actual,
    useService: (token: { name?: string }) => {
      if (token?.name === "WorkspaceService") {
        return {
          workspace: {
            id: "ws-1",
            scope: {
              get: () => ({ can: async () => true }),
            },
          },
        };
      }
      if (token?.name === "WorkspacesService") {
        return { openByWorkspaceId: vi.fn() };
      }
      if (token?.name === "WorkbenchService") {
        return {
          workbench: {
            open: mockOpen,
            openDoc: mockOpenDoc,
          },
        };
      }
      return {};
    },
  };
});

import {
  capLocalGraphNeighborhood,
  DocumentLocalGraphSidecard,
} from "./local-graph";
import { normalizeDocumentGraphResponse } from "@myoxus/core/modules/document-graph/model";

function makeGraphQueryData() {
  return {
    workspace: {
      id: "ws-1",
      documentGraph: {
        nodes: [
          {
            docId: "doc-focus",
            workspaceId: "ws-1",
            rawDocId: "doc-focus",
            title: "Focus Doc",
            documentType: null,
            status: null,
            classification: null,
            deleted: false,
            redacted: false,
          },
          {
            docId: "doc-neighbor",
            workspaceId: "ws-1",
            rawDocId: "doc-neighbor",
            title: "Neighbor Doc",
            documentType: null,
            status: null,
            classification: null,
            deleted: false,
            redacted: false,
          },
        ],
        edges: [
          {
            sourceDocId: "doc-focus",
            targetDocId: "doc-neighbor",
            targetWorkspaceId: "ws-1",
            rawTargetDocId: "doc-neighbor",
            targetState: DocumentGraphTargetState.Available,
            linkKind: DocumentGraphLinkKind.InlineReference,
            occurrenceCount: 1,
            firstOccurrencePreview: null,
            staleState: DocumentGraphStaleState.Current,
            occurrences: [],
          },
        ],
        databaseReferences: [],
        indexStatus: {
          staleState: DocumentGraphStaleState.Current,
          indexedAt: null,
          queuedAt: null,
          startedAt: null,
          failedAt: null,
          errorCode: null,
          errorMessage: null,
          attemptCount: 0,
          occurrenceCount: 1,
          currentCount: 2,
          staleCount: 0,
          queuedCount: 0,
          extractingCount: 0,
          failedCount: 0,
          deletedCount: 0,
          missingStateCount: 0,
        },
      },
    },
  };
}

describe("DocumentLocalGraphSidecard", () => {
  beforeEach(() => {
    mockOpen.mockReset();
    mockOpenDoc.mockReset();
    mockUseQuery.mockReset();
    mockUseQuery.mockReturnValue({
      data: makeGraphQueryData(),
      error: undefined,
      isLoading: false,
    });
  });

  afterEach(() => {
    cleanup();
  });

  test("queries focused 1-hop graph by default, switches to 2-hop, and opens full graph", async () => {
    render(
      <MyoxusUIProvider>
        <DocumentLocalGraphSidecard docId="doc-focus" />
      </MyoxusUIProvider>,
    );

    expect(mockUseQuery).toHaveBeenCalledWith(
      expect.objectContaining({
        variables: expect.objectContaining({
          workspaceId: "ws-1",
          input: expect.objectContaining({
            focusDocId: "doc-focus",
            direction: DocumentGraphDirection.Both,
            depth: 1,
          }),
        }),
      }),
      expect.anything(),
    );

    const flow = await screen.findByTestId("mock-document-graph-flow");
    expect(flow.getAttribute("data-compact")).toBe("true");
    expect(flow.getAttribute("data-focus")).toBe("doc-focus");
    expect(flow.getAttribute("data-node-count")).toBe("2");

    const twoHopsLabel = screen.getByText(
      "com.myoxus.documentGraph.local.depth-two",
    );
    fireEvent.click(twoHopsLabel);

    await waitFor(() => {
      expect(mockUseQuery).toHaveBeenLastCalledWith(
        expect.objectContaining({
          variables: expect.objectContaining({
            input: expect.objectContaining({
              focusDocId: "doc-focus",
              depth: 2,
            }),
          }),
        }),
        expect.anything(),
      );
    });

    fireEvent.click(screen.getByTestId("local-graph-open-full"));
    expect(mockOpen).toHaveBeenCalledWith(
      "/all?view=graph&focusDocId=doc-focus",
      { at: "active" },
    );
  });

  test("shows empty state when the focused document has no connections", () => {
    mockUseQuery.mockReturnValue({
      data: {
        workspace: {
          id: "ws-1",
          documentGraph: {
            ...makeGraphQueryData().workspace.documentGraph,
            edges: [],
            databaseReferences: [],
          },
        },
      },
      error: undefined,
      isLoading: false,
    });

    render(
      <MyoxusUIProvider>
        <DocumentLocalGraphSidecard docId="doc-focus" />
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("local-graph-empty")).toBeTruthy();
  });

  test("caps ultra-high-degree hubs to top 24 neighbors at depth 1 and offers handoff to full graph", async () => {
    const neighborNodes = Array.from({ length: 30 }, (_, idx) => ({
      docId: `doc-n-${String(idx).padStart(2, "0")}`,
      workspaceId: "ws-1",
      rawDocId: `doc-n-${String(idx).padStart(2, "0")}`,
      title: `Neighbor ${String(idx).padStart(2, "0")}`,
      documentType: null,
      status: null,
      classification: null,
      deleted: false,
      redacted: false,
    }));
    const edges = neighborNodes.map((node, idx) => ({
      sourceDocId: "doc-focus",
      targetDocId: node.docId,
      targetWorkspaceId: "ws-1",
      rawTargetDocId: node.docId,
      targetState: DocumentGraphTargetState.Available,
      linkKind: DocumentGraphLinkKind.InlineReference,
      // Give higher indices larger occurrence counts to prove occurrence ranking.
      occurrenceCount: idx + 1,
      firstOccurrencePreview: null,
      staleState: DocumentGraphStaleState.Current,
      occurrences: [],
    }));
    const rawResponse = {
      ...makeGraphQueryData().workspace.documentGraph,
      nodes: [
        makeGraphQueryData().workspace.documentGraph.nodes[0]!,
        ...neighborNodes,
      ],
      edges,
    };

    mockUseQuery.mockReturnValue({
      data: { workspace: { id: "ws-1", documentGraph: rawResponse } },
      error: undefined,
      isLoading: false,
    });

    render(
      <MyoxusUIProvider>
        <DocumentLocalGraphSidecard docId="doc-focus" />
      </MyoxusUIProvider>,
    );

    const flow = await screen.findByTestId("mock-document-graph-flow");
    // Focus node + top 24 neighbors = 25 nodes.
    expect(flow.getAttribute("data-node-count")).toBe("25");
    expect(flow.getAttribute("data-edge-count")).toBe("24");

    const moreButton = screen.getByTestId("local-graph-more-in-full");
    expect(moreButton.textContent).toContain(
      'com.myoxus.documentGraph.local.more-in-full:{"count":"6"}',
    );
    fireEvent.click(moreButton);
    expect(mockOpen).toHaveBeenCalledWith(
      "/all?view=graph&focusDocId=doc-focus",
      { at: "active" },
    );

    // Verify deterministic depth-1 ranking drops lowest occurrence counts (00..05).
    const normalized = normalizeDocumentGraphResponse(rawResponse, "ws-1");
    const cappedDepth1 = capLocalGraphNeighborhood(normalized, "doc-focus", 1);
    expect(cappedDepth1.hiddenCount).toBe(6);
    const keptIds = new Set(cappedDepth1.graph.nodes.map((node) => node.docId));
    expect(keptIds.has("doc-focus")).toBe(true);
    expect(keptIds.has("doc-n-29")).toBe(true);
    expect(keptIds.has("doc-n-06")).toBe(true);
    expect(keptIds.has("doc-n-05")).toBe(false);
  });

  test("ranks depth-2 hub capping by subgraph degree then max incident occurrence count", () => {
    const neighborNodes = Array.from({ length: 26 }, (_, idx) => ({
      docId: `doc-n-${String(idx).padStart(2, "0")}`,
      workspaceId: "ws-1",
      rawDocId: `doc-n-${String(idx).padStart(2, "0")}`,
      title: `Node ${String(idx).padStart(2, "0")}`,
      documentType: null,
      status: null,
      classification: null,
      deleted: false,
      redacted: false,
    }));
    const edges = [
      ...neighborNodes.map((node) => ({
        sourceDocId: "doc-focus",
        targetDocId: node.docId,
        targetWorkspaceId: "ws-1",
        rawTargetDocId: node.docId,
        targetState: DocumentGraphTargetState.Available,
        linkKind: DocumentGraphLinkKind.InlineReference,
        occurrenceCount: node.docId === "doc-n-25" ? 5 : 1,
        firstOccurrencePreview: null,
        staleState: DocumentGraphStaleState.Current,
        occurrences: [],
      })),
      // Give doc-n-24 an extra edge so it wins on subgraphDegree = 2.
      {
        sourceDocId: "doc-n-24",
        targetDocId: "doc-n-00",
        targetWorkspaceId: "ws-1",
        rawTargetDocId: "doc-n-00",
        targetState: DocumentGraphTargetState.Available,
        linkKind: DocumentGraphLinkKind.InlineReference,
        occurrenceCount: 1,
        firstOccurrencePreview: null,
        staleState: DocumentGraphStaleState.Current,
        occurrences: [],
      },
    ];
    const normalized = normalizeDocumentGraphResponse(
      {
        ...makeGraphQueryData().workspace.documentGraph,
        nodes: [
          makeGraphQueryData().workspace.documentGraph.nodes[0]!,
          ...neighborNodes,
        ],
        edges,
      },
      "ws-1",
    );

    const cappedDepth2 = capLocalGraphNeighborhood(normalized, "doc-focus", 2);
    expect(cappedDepth2.hiddenCount).toBe(2);
    const keptIds = new Set(cappedDepth2.graph.nodes.map((node) => node.docId));
    expect(keptIds.has("doc-n-24")).toBe(true);
    expect(keptIds.has("doc-n-25")).toBe(true);
    expect(keptIds.has("doc-n-22")).toBe(false);
    expect(keptIds.has("doc-n-23")).toBe(false);
  });

  test("depth-2 capping never retains disconnected 2-hop nodes whose 1-hop bridges were dropped", () => {
    // 24 direct 1-hop nodes with degree 3 (focus + 2 peer links each), plus 3 low-degree
    // bridges (degree 2: focus + orphan2hop) feeding a 2-hop node of degree 3.
    const oneHopHigh = Array.from({ length: 24 }, (_, idx) => ({
      docId: `doc-h-${String(idx).padStart(2, "0")}`,
      workspaceId: "ws-1",
      rawDocId: `doc-h-${String(idx).padStart(2, "0")}`,
      title: `Z High ${String(idx).padStart(2, "0")}`,
      documentType: null,
      status: null,
      classification: null,
      deleted: false,
      redacted: false,
    }));
    const bridges = [0, 1, 2].map((idx) => ({
      docId: `doc-b-${idx}`,
      workspaceId: "ws-1",
      rawDocId: `doc-b-${idx}`,
      title: `Bridge ${idx}`,
      documentType: null,
      status: null,
      classification: null,
      deleted: false,
      redacted: false,
    }));
    const twoHop = {
      docId: "doc-2hop",
      workspaceId: "ws-1",
      rawDocId: "doc-2hop",
      title: "A Two Hop Hub",
      documentType: null,
      status: null,
      classification: null,
      deleted: false,
      redacted: false,
    };
    const makeEdge = (sourceDocId: string, targetDocId: string) => ({
      sourceDocId,
      targetDocId,
      targetWorkspaceId: "ws-1",
      rawTargetDocId: targetDocId,
      targetState: DocumentGraphTargetState.Available,
      linkKind: DocumentGraphLinkKind.InlineReference,
      occurrenceCount: 1,
      firstOccurrencePreview: null,
      staleState: DocumentGraphStaleState.Current,
      occurrences: [],
    });
    const edges = [
      ...oneHopHigh.map((node) => makeEdge("doc-focus", node.docId)),
      ...oneHopHigh.map((node, idx) =>
        makeEdge(node.docId, oneHopHigh[(idx + 1) % oneHopHigh.length]!.docId),
      ),
      ...bridges.map((node) => makeEdge("doc-focus", node.docId)),
      ...bridges.map((node) => makeEdge(node.docId, twoHop.docId)),
    ];
    const normalized = normalizeDocumentGraphResponse(
      {
        ...makeGraphQueryData().workspace.documentGraph,
        nodes: [
          makeGraphQueryData().workspace.documentGraph.nodes[0]!,
          ...oneHopHigh,
          ...bridges,
          twoHop,
        ],
        edges,
      },
      "ws-1",
    );

    const capped = capLocalGraphNeighborhood(normalized, "doc-focus", 2);
    expect(capped.graph.nodes).toHaveLength(25);
    expect(capped.hiddenCount).toBe(4);
    // Every retained non-focus node must have at least one retained edge.
    const retainedEdgeEndpoints = new Set(
      capped.graph.edges.flatMap((edge) => [edge.sourceKey, edge.targetKey]),
    );
    for (const node of capped.graph.nodes) {
      if (node.docId === "doc-focus") continue;
      expect(retainedEdgeEndpoints.has(node.key)).toBe(true);
    }
    expect(capped.graph.nodes.some((n) => n.docId === "doc-2hop")).toBe(false);
  });
});
