// SPDX-License-Identifier: AGPL-3.0-or-later

// @vitest-environment happy-dom
import { readFileSync } from "node:fs";
import { join } from "node:path";

import {
  DocumentGraphDirection,
  DocumentGraphLinkKind,
  DocumentGraphStaleState,
  DocumentGraphTargetState,
} from "@myoxus/graphql";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { normalizeDocumentGraphResponse } from "../model";
import { DocumentGraphDetails } from "./document-graph-details";
import { DocumentGraphToolbar } from "./document-graph-toolbar";
import { resolveReadableFocusCandidate } from "./document-graph-workspace-view";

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

const root = process.cwd();
const read = (path: string) => readFileSync(join(root, path), "utf8");

function makeSampleGraph() {
  return normalizeDocumentGraphResponse(
    {
      nodes: [
        {
          docId: "doc-hub",
          workspaceId: "ws-1",
          rawDocId: "doc-hub",
          title: "Hub Document",
          documentType: "guide",
          status: "published",
          classification: null,
          deleted: false,
          redacted: false,
        },
        {
          docId: "doc-leaf",
          workspaceId: "ws-1",
          rawDocId: "doc-leaf",
          title: "Leaf Document",
          documentType: "note",
          status: "draft",
          classification: null,
          deleted: false,
          redacted: false,
        },
        {
          docId: "doc-foreign",
          workspaceId: "ws-other",
          rawDocId: "doc-foreign",
          title: "Foreign Workspace Doc",
          documentType: "note",
          status: null,
          classification: null,
          deleted: false,
          redacted: false,
        },
        {
          docId: "doc-deleted",
          workspaceId: "ws-1",
          rawDocId: "doc-deleted",
          title: "Deleted Doc",
          documentType: null,
          status: null,
          classification: null,
          deleted: true,
          redacted: false,
        },
        {
          docId: "doc-redacted",
          workspaceId: "ws-1",
          rawDocId: "doc-redacted",
          title: null,
          documentType: null,
          status: null,
          classification: null,
          deleted: false,
          redacted: true,
        },
      ],
      edges: [
        {
          sourceDocId: "doc-hub",
          targetDocId: "doc-leaf",
          targetWorkspaceId: "ws-1",
          rawTargetDocId: "doc-leaf",
          targetState: DocumentGraphTargetState.Available,
          linkKind: DocumentGraphLinkKind.InlineReference,
          occurrenceCount: 2,
          firstOccurrencePreview: null,
          staleState: DocumentGraphStaleState.Current,
          occurrences: [],
        },
        {
          sourceDocId: "doc-hub",
          targetDocId: "doc-foreign",
          targetWorkspaceId: "ws-other",
          rawTargetDocId: "doc-foreign",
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
        occurrenceCount: 3,
        currentCount: 5,
        staleCount: 0,
        queuedCount: 0,
        extractingCount: 0,
        failedCount: 0,
        deletedCount: 1,
        missingStateCount: 0,
      },
    },
    "ws-1",
  );
}

describe("document graph Workbench context ownership", () => {
  afterEach(() => {
    cleanup();
  });

  test("uses one selection-scoped central capability and no local details layout", () => {
    const view = read(
      "client/libs/core/src/modules/document-graph/view/document-graph-workspace-view.tsx",
    );
    const page = read(
      "client/libs/core/src/desktop/pages/workspace/all-page/workspace-all-content.tsx",
    );
    const header = read(
      "client/libs/core/src/desktop/pages/workspace/all-page/workspace-all-content.tsx",
    );

    expect(page).toContain('viewFamily="graph"');
    expect(view).toContain('surfaceId="graph-details"');
    expect(view).toContain("{graph && selection ? (");
    expect(view).toContain('view.showTool("graph-details")');
    expect(view).toContain('view.showDefaultTool("graph-details")');
    expect(view).toContain("if (!graph || !selection) return;");
    expect(view).toContain("if (!stillAvailable) setSelection(null)");
    expect(view).not.toContain("detailsVisible");
    expect(view).not.toContain("<Grid");
    expect(view).not.toContain("preferredSelection");
    expect(page).not.toContain("graphDetailsVisible");
    expect(header).not.toContain("document-graph-details-toggle");
  });

  test("resolves local readable focus candidates while ignoring foreign, deleted, and redacted documents", () => {
    const graph = makeSampleGraph();
    const hubKey = graph.nodes.find((n) => n.docId === "doc-hub")!.key;
    const leafKey = graph.nodes.find((n) => n.docId === "doc-leaf")!.key;
    const foreignKey = graph.nodes.find((n) => n.docId === "doc-foreign")!.key;
    const deletedKey = graph.nodes.find((n) => n.docId === "doc-deleted")!.key;

    // Prefers currently selected local readable doc.
    expect(
      resolveReadableFocusCandidate(graph, { kind: "document", id: leafKey }),
    ).toBe("doc-leaf");
    // Falls back to highest-degree local readable doc when selection is null, foreign, or deleted.
    expect(resolveReadableFocusCandidate(graph, null)).toBe("doc-hub");
    expect(
      resolveReadableFocusCandidate(graph, {
        kind: "document",
        id: foreignKey,
      }),
    ).toBe("doc-hub");
    expect(
      resolveReadableFocusCandidate(graph, {
        kind: "document",
        id: deletedKey,
      }),
    ).toBe("doc-hub");
    // Returns undefined when zero local readable documents exist.
    const unreadableOnly = {
      ...graph,
      nodes: graph.nodes.filter((n) => n.key !== hubKey && n.key !== leafKey),
    };
    expect(resolveReadableFocusCandidate(unreadableOnly, null)).toBeUndefined();
  });

  test("gates Focus graph here action in DocumentGraphDetails to local readable documents", () => {
    const graph = makeSampleGraph();
    const leafKey = graph.nodes.find((n) => n.docId === "doc-leaf")!.key;
    const foreignKey = graph.nodes.find((n) => n.docId === "doc-foreign")!.key;
    const deletedKey = graph.nodes.find((n) => n.docId === "doc-deleted")!.key;
    const onFocusDocument = vi.fn();

    const { rerender } = render(
      <MyoxusUIProvider>
        <DocumentGraphDetails
          graph={graph}
          selection={{ kind: "document", id: leafKey }}
          onFocusDocument={onFocusDocument}
          onOpenDocument={vi.fn()}
          onOpenDatabase={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    const focusBtn = screen.getByTestId("document-graph-focus-here");
    expect((focusBtn as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(focusBtn);
    expect(onFocusDocument).toHaveBeenCalledWith("doc-leaf");

    // Disabled when already focused on the same document.
    rerender(
      <MyoxusUIProvider>
        <DocumentGraphDetails
          focusDocId="doc-leaf"
          graph={graph}
          selection={{ kind: "document", id: leafKey }}
          onFocusDocument={onFocusDocument}
          onOpenDocument={vi.fn()}
          onOpenDatabase={vi.fn()}
        />
      </MyoxusUIProvider>,
    );
    expect(
      (screen.getByTestId("document-graph-focus-here") as HTMLButtonElement)
        .disabled,
    ).toBe(true);

    // Hidden for cross-workspace or deleted documents.
    rerender(
      <MyoxusUIProvider>
        <DocumentGraphDetails
          graph={graph}
          selection={{ kind: "document", id: foreignKey }}
          onFocusDocument={onFocusDocument}
          onOpenDocument={vi.fn()}
          onOpenDatabase={vi.fn()}
        />
      </MyoxusUIProvider>,
    );
    expect(screen.queryByTestId("document-graph-focus-here")).toBeNull();

    rerender(
      <MyoxusUIProvider>
        <DocumentGraphDetails
          graph={graph}
          selection={{ kind: "document", id: deletedKey }}
          onFocusDocument={onFocusDocument}
          onOpenDocument={vi.fn()}
          onOpenDatabase={vi.fn()}
        />
      </MyoxusUIProvider>,
    );
    expect(screen.queryByTestId("document-graph-focus-here")).toBeNull();
  });

  test("toggles depth controls and suppresses showOrphans filter count in Focused Ego Mode", () => {
    const graph = makeSampleGraph();
    const onFocusDepthChange = vi.fn();
    const { rerender } = render(
      <MyoxusUIProvider>
        <DocumentGraphToolbar
          canFocus
          colorBy="none"
          direction={DocumentGraphDirection.Both}
          filterOptions={{
            statuses: [],
            documentTypes: [],
            classifications: [],
          }}
          filterOptionsLoading={false}
          focusDepth={1}
          graph={graph}
          metadataFilter={undefined}
          nodeDisplayMode="auto"
          scope="overview"
          selectedTagIds={[]}
          selection={null}
          showOrphans
          tagOptions={[]}
          onColorByChange={vi.fn()}
          onDirectionChange={vi.fn()}
          onFocusDepthChange={onFocusDepthChange}
          onMetadataFilterChange={vi.fn()}
          onNodeDisplayModeChange={vi.fn()}
          onScopeChange={vi.fn()}
          onSelect={vi.fn()}
          onSelectedTagIdsChange={vi.fn()}
          onShowDetails={vi.fn()}
          onShowOrphansChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    expect(screen.queryByTestId("document-graph-depth-control")).toBeNull();
    expect(
      screen.getByTestId("document-graph-filters-trigger").textContent,
    ).toContain("1");

    rerender(
      <MyoxusUIProvider>
        <DocumentGraphToolbar
          canFocus
          colorBy="none"
          direction={DocumentGraphDirection.Both}
          filterOptions={{
            statuses: [],
            documentTypes: [],
            classifications: [],
          }}
          filterOptionsLoading={false}
          focusDepth={1}
          graph={graph}
          metadataFilter={undefined}
          nodeDisplayMode="auto"
          scope="focus"
          selectedTagIds={[]}
          selection={null}
          showOrphans
          tagOptions={[]}
          onColorByChange={vi.fn()}
          onDirectionChange={vi.fn()}
          onFocusDepthChange={onFocusDepthChange}
          onMetadataFilterChange={vi.fn()}
          onNodeDisplayModeChange={vi.fn()}
          onScopeChange={vi.fn()}
          onSelect={vi.fn()}
          onSelectedTagIdsChange={vi.fn()}
          onShowDetails={vi.fn()}
          onShowOrphansChange={vi.fn()}
        />
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("document-graph-depth-3").textContent).toContain(
      "com.myoxus.documentGraph.local.depth-three",
    );
    expect(
      screen.getByTestId("document-graph-filters-trigger").textContent,
    ).not.toContain("1");
    fireEvent.click(screen.getByTestId("document-graph-depth-3"));
    expect(onFocusDepthChange).toHaveBeenCalledWith(3);
  });
});
