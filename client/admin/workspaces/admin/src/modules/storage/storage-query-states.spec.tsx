/** @vitest-environment happy-dom */
// SPDX-License-Identifier: AGPL-3.0-or-later
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  queries: {} as Record<
    string,
    {
      data?: any;
      error?: Error;
      isLoading: boolean;
      isValidating: boolean;
      mutate: ReturnType<typeof vi.fn>;
    }
  >,
  assign: vi.fn(),
  remove: vi.fn(),
  dryRunGc: vi.fn(),
  runGc: vi.fn(),
  success: vi.fn(),
  error: vi.fn(),
}));
vi.mock("../../use-query", () => ({
  useQuery: ({ query }: any) => mocks.queries[query.id],
  gqlFetcher: vi.fn(),
}));
vi.mock("../../use-mutation", () => ({
  useMutation: ({ mutation }: any) => ({
    trigger:
      mutation.id === "reassignWorkspaceOwnerMutation"
        ? mocks.assign
        : mutation.id === "adminDryRunBlobGcMutation"
          ? mocks.dryRunGc
          : mutation.id === "adminRunBlobGcMutation"
            ? mocks.runGc
            : mocks.remove,
    isMutating: false,
  }),
}));
vi.mock("@myoxus/ui-facade", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/ui-facade")>();
  return {
    ...actual,
    notify: {
      ...actual.notify,
      success: mocks.success,
      error: mocks.error,
    },
  };
});

const appConfigMock = vi.hoisted(() => ({
  value: {
    schema: null,
    appConfig: {} as Record<string, unknown>,
    patchedAppConfig: {} as Record<string, unknown>,
    update: vi.fn(),
    saveGroup: vi.fn().mockResolvedValue(undefined),
    resetGroup: vi.fn(),
    isGroupDirty: (_module: string) => false as boolean,
    isGroupSaving: () => false,
    getGroupVersion: () => 0,
    fieldErrorsByPath: {},
    updates: undefined as Record<string, unknown> | undefined,
    isLoading: false,
    schemaError: null as Error | null,
    valuesError: null as Error | null,
  },
}));
vi.mock("../settings/use-app-config", () => ({
  useAppConfig: () => appConfigMock.value,
}));
vi.mock("../common", () => ({
  useRevalidateServerConfig: () => vi.fn(),
}));

import { StoragePage } from "./index";
import { OrphanedWorkspacesContent } from "./orphaned-workspaces";

const orphan = {
  id: "workspace-orphan",
  name: "Ownerless QA",
  memberCount: 1,
  createdAt: "2026-01-01T00:00:00Z",
};
function renderOrphans() {
  return render(
    <MyoxusUIProvider>
      <OrphanedWorkspacesContent />
    </MyoxusUIProvider>,
  );
}
async function selectOwner() {
  fireEvent.click(screen.getByRole("button", { name: "Assign" }));
  fireEvent.click(screen.getByRole("combobox", { name: "Select user…" }));
  fireEvent.click(
    await screen.findByRole("option", { name: "Admin (admin@example.test)" }),
  );
  fireEvent.blur(screen.getByRole("combobox", { name: "Select user…" }));
}
describe("Storage query state and mutation ownership", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    for (const id of [
      "serverDirectoriesQuery",
      "orphanedWorkspacesQuery",
      "orphanedWorkspacesCountQuery",
      "listUsersQuery",
      "adminBlobGcStatusQuery",
    ]) {
      mocks.queries[id] = {
        isLoading: false,
        isValidating: false,
        mutate: vi.fn().mockResolvedValue(undefined),
      };
    }
    mocks.queries.adminBlobGcStatusQuery.data = {
      admin: {
        blobGcStatus: {
          enabled: false,
          gracePeriodHours: 24,
          batchSize: 500,
          currentScan: {
            mode: "dry_run",
            startedAt: "2026-12-23T09:00:00Z",
            finishedAt: "2026-12-23T09:00:01Z",
            gracePeriodHours: 24,
            batchSize: 500,
            workspaceUsageFenceReady: true,
            batchLimitReached: false,
            scannedObjects: 5,
            scannedBytes: 4096,
            orphanObjects: 2,
            orphanBytes: 2048,
            reclaimedObjects: 0,
            reclaimedBytes: 0,
            reclaimedDbRows: 0,
            staleMultipartUploadsReclaimed: 0,
            expiredPdfJobsReclaimed: 0,
            skippedGracePeriod: 1,
            skippedFenced: 0,
            skippedRereferenced: 0,
            deleteErrors: 0,
            namespaces: [
              {
                namespace: "copilot",
                scannedObjects: 5,
                scannedBytes: 4096,
                orphanObjects: 2,
                orphanBytes: 2048,
                reclaimedObjects: 0,
                reclaimedBytes: 0,
                skippedGracePeriod: 1,
                skippedFenced: 0,
                skippedRereferenced: 0,
                deleteErrors: 0,
              },
            ],
          },
          lastRun: {
            id: "audit-run-1",
            eventKey: "storage.blob_gc.dry_run",
            actorKind: "user",
            actorLabel: "admin@example.test",
            createdAt: "2026-12-23T09:00:01Z",
            report: {
              reclaimedObjects: 0,
              reclaimedBytes: 0,
            },
          },
        },
      },
    };
    mocks.queries.serverDirectoriesQuery.data = {
      admin: {
        serverDirectories: [
          {
            name: "Blob Storage",
            path: "/storage",
            exists: true,
            totalBytes: 1,
            freeBytes: 100,
            capacityBytes: 101,
            entryCount: 1,
          },
        ],
      },
    };
    mocks.queries.orphanedWorkspacesQuery.data = {
      admin: { orphanedWorkspaces: [orphan] },
    };
    mocks.queries.orphanedWorkspacesCountQuery.data = {
      admin: { orphanedWorkspacesCount: 1 },
    };
    mocks.queries.listUsersQuery.data = {
      admin: {
        users: [
          { id: "user-admin", name: "Admin", email: "admin@example.test" },
        ],
      },
    };
    mocks.assign
      .mockReset()
      .mockResolvedValue({ admin: { reassignWorkspaceOwner: true } });
    mocks.remove
      .mockReset()
      .mockResolvedValue({ admin: { deleteWorkspace: true } });
  });
  afterEach(cleanup);

  test("rejected reassignment keeps the selected owner and never reports success", async () => {
    mocks.assign.mockResolvedValue({
      admin: { reassignWorkspaceOwner: false },
    });
    renderOrphans();
    await selectOwner();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(mocks.error).toHaveBeenCalledWith({
        title: "Failed to reassign owner",
      }),
    );
    expect(
      (
        screen.getByRole("combobox", {
          name: "Select user…",
        }) as HTMLInputElement
      ).value,
    ).toBe("Admin (admin@example.test)");
    expect(mocks.success).not.toHaveBeenCalled();
    expect(mocks.queries.orphanedWorkspacesQuery.mutate).not.toHaveBeenCalled();
  });

  test("applied reassignment locks actions through list/count readback and cannot repeat the write", async () => {
    let finish!: () => void;
    mocks.queries.orphanedWorkspacesQuery.mutate.mockReturnValue(
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
    );
    renderOrphans();
    await selectOwner();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(mocks.queries.orphanedWorkspacesQuery.mutate).toHaveBeenCalled(),
    );
    expect(
      (screen.getByRole("button", { name: "Assign" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Assign" }));
    expect(mocks.assign).toHaveBeenCalledTimes(1);
    await act(async () => finish());
    await waitFor(() =>
      expect(
        mocks.queries.orphanedWorkspacesCountQuery.mutate,
      ).toHaveBeenCalledWith(undefined, { throwOnError: false }),
    );
    expect(mocks.assign).toHaveBeenCalledWith({
      workspaceId: "workspace-orphan",
      newOwnerId: "user-admin",
    });
  });

  test("rejected deletion retains typed confirmation and never reports an applied write", async () => {
    mocks.remove.mockResolvedValue({ admin: { deleteWorkspace: false } });
    renderOrphans();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    const dialog = await screen.findByRole("dialog", {
      name: "Delete orphaned workspace",
    });
    const confirm = within(dialog).getByRole("button", {
      name: "Delete permanently",
    }) as HTMLButtonElement;
    expect(confirm.disabled).toBe(true);
    fireEvent.change(within(dialog).getByPlaceholderText("Workspace ID"), {
      target: { value: orphan.id },
    });
    fireEvent.click(confirm);
    await waitFor(() => expect(mocks.error).toHaveBeenCalled());
    expect(mocks.remove).toHaveBeenCalledWith({ id: orphan.id });
    expect(
      (within(dialog).getByPlaceholderText("Workspace ID") as HTMLInputElement)
        .value,
    ).toBe(orphan.id);
    expect(mocks.success).not.toHaveBeenCalled();
    expect(mocks.queries.orphanedWorkspacesQuery.mutate).not.toHaveBeenCalled();
  });

  test("renders honest StoragePage status summary with real disk free space across loaded, fallback, loading and error states", () => {
    appConfigMock.value = {
      ...appConfigMock.value,
      isLoading: false,
      schemaError: null,
      valuesError: null,
      appConfig: {
        storage: {
          backend: "s3",
          min_free_space_mb: 2048,
          default_workspace_quota_mb: 5120,
        },
      },
      patchedAppConfig: {
        storage: {
          backend: "s3",
          min_free_space_mb: 2048,
          default_workspace_quota_mb: 5120,
        },
      },
    };
    mocks.queries.serverDirectoriesQuery.data = {
      admin: {
        serverDirectories: [
          {
            name: "Logs",
            path: "/var/log/myoxus",
            exists: true,
            totalBytes: 1024,
            freeBytes: 10 * 1073741824,
            capacityBytes: 100 * 1073741824,
            entryCount: 4,
          },
          {
            name: "Blob Storage",
            path: "/var/lib/myoxus/blobs",
            exists: true,
            totalBytes: 4096,
            freeBytes: 42 * 1073741824,
            capacityBytes: 200 * 1073741824,
            entryCount: 12,
          },
        ],
      },
    };
    const { rerender } = render(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );
    const summary = screen.getByTestId("storage-status-summary");
    expect(summary.textContent).toContain("Amazon S3 / S3-compatible");
    // Prefers existing "Blob Storage" freeBytes over min_free_space_mb threshold
    expect(summary.textContent).toContain("42.00\u00a0GB");
    expect(summary.textContent).not.toContain("2,048\u00a0MB");
    expect(summary.textContent).toContain("5,120\u00a0MB");

    // Local and unknown future backends localize known slugs and fall back cleanly to raw backendRaw
    appConfigMock.value = {
      ...appConfigMock.value,
      appConfig: {
        storage: {
          backend: "local",
          min_free_space_mb: 2048,
          default_workspace_quota_mb: 5120,
        },
      },
      patchedAppConfig: {
        storage: {
          backend: "local",
          min_free_space_mb: 2048,
          default_workspace_quota_mb: 5120,
        },
      },
    };
    rerender(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );
    expect(screen.getByTestId("storage-status-summary").textContent).toContain(
      "Local",
    );

    appConfigMock.value = {
      ...appConfigMock.value,
      appConfig: {
        storage: {
          backend: "r2",
          min_free_space_mb: 2048,
          default_workspace_quota_mb: 5120,
        },
      },
      patchedAppConfig: {
        storage: {
          backend: "r2",
          min_free_space_mb: 2048,
          default_workspace_quota_mb: 5120,
        },
      },
    };
    rerender(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );
    expect(screen.getByTestId("storage-status-summary").textContent).toContain(
      "Cloudflare R2",
    );

    appConfigMock.value = {
      ...appConfigMock.value,
      appConfig: {
        storage: {
          backend: "gcs-next",
          min_free_space_mb: 2048,
          default_workspace_quota_mb: 5120,
        },
      },
      patchedAppConfig: {
        storage: {
          backend: "gcs-next",
          min_free_space_mb: 2048,
          default_workspace_quota_mb: 5120,
        },
      },
    };
    rerender(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );
    expect(screen.getByTestId("storage-status-summary").textContent).toContain(
      "gcs-next",
    );
    expect(
      screen.getByTestId("storage-status-summary").textContent,
    ).not.toContain("admin.storage.backend.");

    // Falls back to minimum freeBytes among existing directories when Blob Storage is absent/missing
    mocks.queries.serverDirectoriesQuery.data = {
      admin: {
        serverDirectories: [
          {
            name: "Blob Storage",
            path: "/var/lib/myoxus/blobs",
            exists: false,
            totalBytes: 0,
            freeBytes: 99 * 1073741824,
            capacityBytes: 200 * 1073741824,
            entryCount: 0,
          },
          {
            name: "Logs",
            path: "/var/log/myoxus",
            exists: true,
            totalBytes: 1024,
            freeBytes: 12 * 1073741824,
            capacityBytes: 100 * 1073741824,
            entryCount: 4,
          },
          {
            name: "Git Sync",
            path: "/var/lib/myoxus/git-sync",
            exists: true,
            totalBytes: 2048,
            freeBytes: 8 * 1073741824,
            capacityBytes: 100 * 1073741824,
            entryCount: 2,
          },
        ],
      },
    };
    rerender(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );
    expect(screen.getByTestId("storage-status-summary").textContent).toContain(
      "8.00\u00a0GB",
    );

    // Loading/error states show honest em-dash instead of stale or threshold values
    mocks.queries.serverDirectoriesQuery.isLoading = true;
    appConfigMock.value = {
      ...appConfigMock.value,
      isLoading: true,
    };
    rerender(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByTestId("storage-status-summary").textContent,
    ).not.toContain("gcs-next");
    expect(
      screen.getByTestId("storage-status-summary").textContent,
    ).not.toContain("8.00\u00a0GB");

    mocks.queries.serverDirectoriesQuery.isLoading = false;
    mocks.queries.serverDirectoriesQuery.error = new Error("disk probe failed");
    appConfigMock.value = {
      ...appConfigMock.value,
      isLoading: false,
      valuesError: new Error("config failed"),
    };
    rerender(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );
    expect(
      screen.getByTestId("storage-status-summary").textContent,
    ).not.toContain("gcs-next");
    expect(
      screen.getByTestId("storage-status-summary").textContent,
    ).not.toContain("8.00\u00a0GB");
  });

  test("isolates dirty sticky bar and tab badge per field set across shared storage module", () => {
    appConfigMock.value = {
      ...appConfigMock.value,
      isLoading: false,
      schemaError: null,
      valuesError: null,
      appConfig: {
        storage: {
          root: "/data",
          max_upload_mb: 100,
          backend: "local",
        },
      },
      patchedAppConfig: {
        storage: {
          root: "/data",
          max_upload_mb: 250,
          backend: "local",
        },
      },
      isGroupDirty: (module: string) => module === "storage",
      updates: { "storage.max_upload_mb": { from: 100, to: 250 } },
    };

    render(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );

    const elevatedBars = document.querySelectorAll(
      '[data-myoxus-ui-role="config-page-save-actions"][data-elevated="true"]',
    );
    expect(elevatedBars).toHaveLength(1);
    expect(
      screen
        .getByTestId("storage-tab-workspace-storage")
        .querySelector('[data-myoxus-ui-role="status-dot:warning"]'),
    ).not.toBeNull();
    expect(
      screen
        .getByTestId("storage-tab-blob-storage")
        .querySelector('[data-myoxus-ui-role="status-dot:warning"]'),
    ).toBeNull();
    expect(
      screen
        .getByTestId("storage-tab-blob-gc")
        .querySelector('[data-myoxus-ui-role="status-dot:warning"]'),
    ).toBeNull();
  });

  test("renders Blob GC orphan summary, executes dry-run preview, and requires modal confirmation before running GC", async () => {
    mocks.dryRunGc.mockResolvedValue({
      admin: {
        dryRunBlobGc: {
          ...mocks.queries.adminBlobGcStatusQuery.data.admin.blobGcStatus
            .currentScan,
          orphanObjects: 2,
          orphanBytes: 2048,
        },
      },
    });
    mocks.runGc.mockResolvedValue({
      admin: {
        runBlobGc: {
          ...mocks.queries.adminBlobGcStatusQuery.data.admin.blobGcStatus
            .currentScan,
          mode: "execute",
          reclaimedObjects: 2,
          reclaimedBytes: 2048,
          reclaimedDbRows: 1,
        },
      },
    });

    render(
      <MyoxusUIProvider>
        <StoragePage />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByTestId("storage-tab-blob-gc"));
    expect(screen.getByTestId("blob-gc-ns-row-copilot").textContent).toContain(
      "copilot",
    );
    expect(screen.getByTestId("blob-gc-summary-metrics").textContent).toContain(
      "2.0\u00a0KB",
    );
    expect(
      screen.getByTestId("blob-gc-last-run-details").textContent,
    ).toContain("2026");

    // Dry run triggers audited dry-run mutation without opening confirm dialog.
    fireEvent.click(screen.getByTestId("blob-gc-dry-run-btn"));
    await waitFor(() => expect(mocks.dryRunGc).toHaveBeenCalledTimes(1));
    expect(mocks.runGc).not.toHaveBeenCalled();

    // Run GC opens confirmation dialog first and only executes with confirm: true after confirmation.
    fireEvent.click(screen.getByTestId("blob-gc-run-btn"));
    const confirmBtn = await screen.findByTestId("admin-confirm-modal-confirm");
    expect(mocks.runGc).not.toHaveBeenCalled();
    fireEvent.click(confirmBtn);
    await waitFor(() =>
      expect(mocks.runGc).toHaveBeenCalledWith({ confirm: true }),
    );
  });
});
