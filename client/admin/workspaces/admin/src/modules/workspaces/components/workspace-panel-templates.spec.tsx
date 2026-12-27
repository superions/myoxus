import type { ReactElement } from "react";
/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, render, screen } from "@testing-library/react";

import { afterEach, describe, expect, test, vi } from "vitest";

import { WorkspacePanel } from "./workspace-panel";

const queryState = vi.hoisted(() => ({
  memberCount: 0,
  templateInstances: [] as unknown[],
  templateAssignments: [] as unknown[],
  catalogEntries: [] as unknown[],
  calls: [] as Array<{ queryId: string; variables: unknown }>,
}));

vi.mock("../../../use-query", () => ({
  useQuery: (opts: { query: { id: string }; variables: unknown }) => {
    queryState.calls.push({
      queryId: opts.query.id,
      variables: opts.variables,
    });

    if (opts.query.id === "workspaceTemplateInstancesQuery") {
      return {
        data: {
          admin: {
            workspaceTemplateInstances: queryState.templateInstances,
          },
        },
        error: null,
        isLoading: false,
        isValidating: false,
      };
    }

    if (opts.query.id === "templateAssignmentsQuery") {
      return {
        data: {
          admin: {
            templateAssignments: queryState.templateAssignments,
          },
        },
        error: null,
        isLoading: false,
        isValidating: false,
      };
    }

    if (opts.query.id === "templateCatalogQuery") {
      return {
        data: {
          admin: {
            templateCatalog: queryState.catalogEntries,
            templateCatalogCount: queryState.catalogEntries.length,
          },
        },
        error: null,
        isLoading: false,
        isValidating: false,
      };
    }

    return {
      data: {
        admin: {
          adminWorkspace: {
            id: "ws-test",
            public: false,
            createdAt: "2026-01-01T00:00:00Z",
            name: "Test Workspace",
            avatarKey: null,
            enableAi: false,
            enableSharing: false,
            enableUrlPreview: false,
            enableDocEmbedding: false,
            features: [],
            memberCount: queryState.memberCount,
            publicPageCount: 0,
            snapshotCount: 1,
            snapshotSize: 512,
            blobCount: 0,
            blobSize: 0,
            storageQuotaBytes: null,
            storageQuotaUsed: 0,
            owner: {
              id: "u-1",
              name: "Owner",
              email: "o@test.com",
              avatarUrl: null,
            },
            sharedLinks: [],
            members: [],
          },
        },
      },
      error: null,
      isLoading: false,
      isValidating: false,
    };
  },
}));

vi.mock("../../../use-mutation", () => ({
  useMutation: () => ({ trigger: vi.fn(), isMutating: false }),
  useMutateQueryResource: () => vi.fn(),
}));

vi.mock("../../common", () => ({
  useServerConfig: () => ({
    availableWorkspaceFeatures: [],
  }),
}));

function renderWithFacade(ui: ReactElement) {
  return render(<MyoxusUIProvider>{ui}</MyoxusUIProvider>);
}

function setupMocks(
  memberCount: number,
  templateInstances: unknown[] = [],
  catalogEntries: unknown[] = [],
  templateAssignments: unknown[] = [],
) {
  queryState.memberCount = memberCount;
  queryState.templateInstances = templateInstances;
  queryState.templateAssignments = templateAssignments;
  queryState.catalogEntries = catalogEntries;
  queryState.calls = [];
}

describe("WorkspacePanel — Templates section with GraphQL data", () => {
  afterEach(() => {
    cleanup();
  });

  test("shows active presentation templates and excludes disabled policies and retired instances", async () => {
    setupMocks(
      2,
      [
        {
          id: "inst-disabled",
          templateId: "tpl-archived",
          revisionId: "rev-old-12345678",
          state: "Ok",
          lastSyncedAt: null,
          lastErrorMessage: null,
        },
        {
          id: "inst-retired",
          templateId: "tpl-retired",
          revisionId: "rev-ret-12345678",
          state: "Retired",
          lastSyncedAt: null,
          lastErrorMessage: null,
        },
      ],
      [
        {
          id: "tpl-deck",
          slug: "myoxus-clean-16x9",
          title: "Myoxus Clean 16:9",
          kind: "presentation",
          status: "Active",
        },
        {
          id: "tpl-diagram",
          slug: "myoxus-mermaid-templates",
          title: "Mermaid Starter Pack",
          kind: "Diagram",
          status: "Active",
        },
        {
          id: "tpl-archived",
          slug: "old-deck",
          title: "Archived Deck",
          kind: "document",
          status: "Archived",
        },
        {
          id: "tpl-retired",
          slug: "retired-doc",
          title: "Retired Template",
          kind: "document",
          status: "Active",
        },
      ],
      [
        {
          id: "pol-deck",
          workspaceId: "ws-test",
          templateId: "tpl-deck",
          provisioningMode: "ManagedUntilLocalEdit",
          isEnabled: true,
        },
        {
          id: "pol-diagram",
          workspaceId: "ws-test",
          templateId: "tpl-diagram",
          provisioningMode: "ManagedUntilLocalEdit",
          isEnabled: true,
        },
        {
          id: "pol-archived",
          workspaceId: "ws-test",
          templateId: "tpl-archived",
          provisioningMode: "ManagedUntilLocalEdit",
          isEnabled: false,
        },
      ],
    );
    renderWithFacade(
      <WorkspacePanel workspaceId="ws-test" onClose={vi.fn()} />,
    );

    expect(screen.getByText("Myoxus Clean 16:9")).not.toBeNull();
    expect(screen.getByText("Presentation")).not.toBeNull();
    expect(screen.getByText("Mermaid Starter Pack")).not.toBeNull();
    expect(screen.getByText("Diagram")).not.toBeNull();
    expect(screen.queryByText("Archived Deck")).toBeNull();
    expect(screen.queryByText("Retired Template")).toBeNull();
    expect(
      screen.queryByText("No templates assigned to this workspace."),
    ).toBeNull();
  });

  test("shows error message for instances in PascalCase Error state", async () => {
    setupMocks(
      2,
      [
        {
          id: "inst-err",
          templateId: "tpl-err",
          revisionId: "rev-err-abcdef99",
          state: "Error",
          lastSyncedAt: null,
          lastErrorMessage: "Bundle extraction failed",
        },
      ],
      [
        {
          id: "tpl-err",
          slug: "broken",
          title: "Broken Template",
          status: "Active",
        },
      ],
    );
    renderWithFacade(
      <WorkspacePanel workspaceId="ws-test" onClose={vi.fn()} />,
    );

    expect(screen.getByText("Error")).not.toBeNull();
    expect(screen.getByText("Bundle extraction failed")).not.toBeNull();
  });

  test("hides Templates section for personal workspace (memberCount = 1)", async () => {
    setupMocks(1);
    renderWithFacade(
      <WorkspacePanel workspaceId="ws-test" onClose={vi.fn()} />,
    );

    expect(screen.queryByText("Manage Templates")).toBeNull();
  });
});
