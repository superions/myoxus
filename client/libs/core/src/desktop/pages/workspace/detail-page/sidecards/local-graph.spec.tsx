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

import { DocumentLocalGraphSidecard } from "./local-graph";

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
});
