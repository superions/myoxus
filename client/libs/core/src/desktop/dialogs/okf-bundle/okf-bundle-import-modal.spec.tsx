// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import * as GQL from "@myoxus/graphql";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const harness = vi.hoisted(() => ({
  services: new Map<unknown, unknown>(),
  record: undefined as Record<string, unknown> | undefined,
  queryError: undefined as Error | undefined,
  queryMutate: vi.fn(),
  triggers: new Map<unknown, (...args: unknown[]) => unknown>(),
  prepareWorkspaceImport: vi.fn(),
  uploadWorkspaceImportParts: vi.fn(),
  rerenderHost: null as (() => void) | null,
}));

vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useService: (token: unknown) => harness.services.get(token),
  useServiceOptional: (token: unknown) => harness.services.get(token) ?? null,
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      { language: "en" },
      {
        get: (target, prop) =>
          prop in target
            ? (target as Record<PropertyKey, unknown>)[prop]
            : () => String(prop),
      },
    ),
}));

vi.mock("@myoxus/core/components/guard/use-guard", () => ({
  useGuard: () => true,
}));

vi.mock("@myoxus/core/components/hooks/use-mutation", () => ({
  useMutation: ({ mutation }: { mutation: unknown }) => ({
    trigger: (...args: unknown[]) => {
      const fn = harness.triggers.get(mutation);
      if (!fn) throw new Error(`Missing mock trigger for ${String(mutation)}`);
      return fn(...args);
    },
    isMutating: false,
  }),
}));

vi.mock("@myoxus/core/components/hooks/use-query", () => ({
  useQuery: (request: unknown) => ({
    data:
      request && harness.record
        ? { workspaceImport: harness.record }
        : undefined,
    error: request ? harness.queryError : undefined,
    mutate: async (next?: { workspaceImport?: Record<string, unknown> }) => {
      harness.queryMutate(next);
      if (next && "workspaceImport" in next) {
        harness.record = next.workspaceImport;
        harness.queryError = undefined;
        harness.rerenderHost?.();
      }
      return next;
    },
  }),
}));

vi.mock("../import-workspace/workspace-import", async (original) => {
  const actual =
    await original<typeof import("../import-workspace/workspace-import")>();
  return {
    ...actual,
    prepareWorkspaceImport: (...args: unknown[]) =>
      harness.prepareWorkspaceImport(...args),
    uploadWorkspaceImportParts: (...args: unknown[]) =>
      harness.uploadWorkspaceImportParts(...args),
  };
});

import { WORKSPACE_IMPORT_PART_BYTES } from "../import-workspace/workspace-import";
import {
  OkfBundleImportModal,
  resolveOkfImportStepIndex,
} from "./okf-bundle-import-modal";

function setupOkfModal() {
  const invalidateIndex = vi.fn();
  harness.services.clear();
  harness.record = undefined;
  harness.queryError = undefined;
  harness.queryMutate.mockReset();
  harness.triggers.clear();
  harness.prepareWorkspaceImport.mockReset();
  harness.uploadWorkspaceImportParts.mockReset();

  harness.services.set(WorkspaceService, {
    workspace: { id: "ws-1", flavour: "selfhosted" },
  });
  harness.services.set(OrganizeService, {
    folderTree: { allFolderRows$: new LiveData([]) },
  });
  harness.services.set(DocumentMetadataCacheService, { invalidateIndex });

  harness.prepareWorkspaceImport.mockResolvedValue({
    sourceHash: "sha256:abc",
    sourceSizeBytes: 128,
    parts: [{ partNumber: 1, sha256: "sha256:abc", sizeBytes: 128 }],
  });
  harness.uploadWorkspaceImportParts.mockResolvedValue(undefined);

  const createUpload = vi.fn(async () => ({
    createWorkspaceImportUpload: {
      workspaceImportId: "imp-1",
      partSizeBytes: WORKSPACE_IMPORT_PART_BYTES,
      parts: [{ partNumber: 1, uploadUrl: "/upload/1" }],
    },
  }));
  const completeUpload = vi.fn(async () => ({
    completeWorkspaceImportUpload: {
      id: "imp-1",
      status: "staged",
      queuedOperation: null,
      progressCurrent: 0,
      progressTotal: 0,
    },
  }));
  const previewImport = vi.fn(async (): Promise<Record<string, unknown>> => ({
    previewWorkspaceImport: {
      id: "imp-1",
      status: "previewed",
      queuedOperation: null,
      progressCurrent: 1,
      progressTotal: 1,
      preview: {
        detectedFormat: "okf_bundle",
        proposedWorkspaceTitle: "Ops Bundle",
        applyAllowed: true,
        counts: { documents: 2, assets: 0 },
        diagnostics: [],
        targetPlan: {
          okf: {
            bundleTitle: "Ops Bundle",
            conceptCount: 2,
            overviewCount: 1,
            skippedLogCount: 0,
            targetOverviewPreservedExisting: false,
            validation: {
              errorCount: 0,
              warningCount: 0,
              infoCount: 0,
              findings: [],
            },
          },
        },
      },
    },
  }));
  const applyImport = vi.fn(async () => ({
    applyWorkspaceImport: {
      id: "imp-1",
      status: "succeeded",
      queuedOperation: null,
      progressCurrent: 1,
      progressTotal: 1,
    },
  }));
  const cancelImport = vi.fn(async () => ({
    cancelWorkspaceImport: { id: "imp-1", status: "cancelled" },
  }));

  harness.triggers.set(GQL.createWorkspaceImportUploadMutation, createUpload);
  harness.triggers.set(
    GQL.completeWorkspaceImportUploadMutation,
    completeUpload,
  );
  harness.triggers.set(GQL.previewWorkspaceImportMutation, previewImport);
  harness.triggers.set(GQL.applyWorkspaceImportMutation, applyImport);
  harness.triggers.set(GQL.cancelWorkspaceImportMutation, cancelImport);

  return {
    invalidateIndex,
    createUpload,
    completeUpload,
    previewImport,
    applyImport,
    cancelImport,
  };
}

function renderModal() {
  const close = vi.fn();
  const view = render(
    <MyoxusUIProvider>
      <OkfBundleImportModal close={close} />
    </MyoxusUIProvider>,
  );
  harness.rerenderHost = () => {
    view.rerender(
      <MyoxusUIProvider>
        <OkfBundleImportModal close={close} />
      </MyoxusUIProvider>,
    );
  };
  return { close, view };
}

function selectBundleFile() {
  const input = document.body.querySelector(
    'input[type="file"]',
  ) as HTMLInputElement | null;
  expect(input).not.toBeNull();
  const file = new File(["PK\x03\x04"], "ops.okf.zip", {
    type: "application/zip",
  });
  fireEvent.change(input!, { target: { files: [file] } });
}

beforeEach(() => {
  harness.rerenderHost = null;
});

afterEach(cleanup);

describe("OkfBundleImportModal", () => {
  test("never flashes okf-import-failed while preview queues from staged and invalidates metadata cache on success", async () => {
    const { invalidateIndex, previewImport } = setupOkfModal();
    let resolvePreview!: (value: Record<string, unknown>) => void;
    previewImport.mockImplementationOnce(
      () =>
        new Promise<Record<string, unknown>>((resolve) => {
          resolvePreview = resolve;
        }),
    );

    renderModal();
    selectBundleFile();

    // Wait until completeUpload has written `staged` and previewImport is in flight.
    await waitFor(() => expect(previewImport).toHaveBeenCalledTimes(1));
    expect(screen.queryByTestId("okf-import-failed")).toBeNull();

    resolvePreview({
      previewWorkspaceImport: {
        id: "imp-1",
        status: "previewed",
        queuedOperation: null,
        progressCurrent: 1,
        progressTotal: 1,
        preview: {
          detectedFormat: "okf_bundle",
          proposedWorkspaceTitle: "Ops Bundle",
          applyAllowed: true,
          counts: { documents: 2, assets: 0 },
          diagnostics: [],
          targetPlan: {
            okf: {
              bundleTitle: "Ops Bundle",
              conceptCount: 2,
              overviewCount: 1,
              skippedLogCount: 0,
              targetOverviewPreservedExisting: false,
            },
          },
        },
      },
    });

    await waitFor(() =>
      expect(screen.getByTestId("okf-import-preview").isConnected).toBe(true),
    );
    expect(screen.queryByTestId("okf-import-failed")).toBeNull();

    fireEvent.click(screen.getByTestId("okf-import-apply"));
    await waitFor(() =>
      expect(screen.getByTestId("okf-import-succeeded").isConnected).toBe(true),
    );
    expect(invalidateIndex).toHaveBeenCalledWith("okf-bundle-import");
    expect(invalidateIndex).toHaveBeenCalledTimes(1);
  });

  test("offers staged preview retry instead of terminal failure when preview queuing fails", async () => {
    const { previewImport } = setupOkfModal();
    previewImport.mockRejectedValueOnce(new Error("preview queue unavailable"));

    renderModal();
    selectBundleFile();

    await waitFor(() =>
      expect(screen.getByTestId("okf-import-staged-recovery").isConnected).toBe(
        true,
      ),
    );
    expect(screen.queryByTestId("okf-import-failed")).toBeNull();

    fireEvent.click(screen.getByTestId("okf-import-retry-preview"));
    await waitFor(() =>
      expect(screen.getByTestId("okf-import-preview").isConnected).toBe(true),
    );
    expect(previewImport).toHaveBeenCalledTimes(2);
  });

  test("renders explicit query error recovery and cancels server import on Start Over even without a loaded record", async () => {
    const { cancelImport } = setupOkfModal();
    renderModal();
    selectBundleFile();

    await waitFor(() =>
      expect(screen.getByTestId("okf-import-preview").isConnected).toBe(true),
    );

    // Simulate a polling failure where `record` is absent and `query.error` is set.
    harness.record = undefined;
    harness.queryError = new Error("gateway timeout");
    harness.rerenderHost?.();

    await waitFor(() =>
      expect(screen.getByTestId("okf-import-query-error").isConnected).toBe(
        true,
      ),
    );
    fireEvent.click(screen.getByTestId("okf-import-start-over"));
    await waitFor(() =>
      expect(cancelImport).toHaveBeenCalledWith({ workspaceImportId: "imp-1" }),
    );
  });

  test("cancels incomplete upload and lands on error screen instead of staged preview retry when part upload fails", async () => {
    const { cancelImport } = setupOkfModal();
    harness.uploadWorkspaceImportParts.mockRejectedValueOnce(
      new Error("part PUT 500"),
    );

    renderModal();
    selectBundleFile();

    await waitFor(() =>
      expect(screen.getByTestId("okf-import-error").isConnected).toBe(true),
    );
    expect(screen.queryByTestId("okf-import-staged-recovery")).toBeNull();
    expect(cancelImport).toHaveBeenCalledWith({ workspaceImportId: "imp-1" });
  });

  test("maps upload phases and server statuses accurately onto stepper steps", () => {
    expect(resolveOkfImportStepIndex("idle")).toBe(0);
    expect(resolveOkfImportStepIndex("preparing")).toBe(0);
    expect(resolveOkfImportStepIndex("uploading")).toBe(0);
    expect(resolveOkfImportStepIndex("error")).toBe(0);
    expect(resolveOkfImportStepIndex("completing")).toBe(1);
    expect(
      resolveOkfImportStepIndex("idle", {
        status: "staged",
        queuedOperation: null,
        preview: null,
      }),
    ).toBe(1);
    expect(
      resolveOkfImportStepIndex("idle", {
        status: "previewed",
        queuedOperation: null,
        preview: null,
      }),
    ).toBe(1);
    expect(
      resolveOkfImportStepIndex("idle", {
        status: "queued",
        queuedOperation: "apply",
        preview: null,
      }),
    ).toBe(2);
    expect(
      resolveOkfImportStepIndex("idle", {
        status: "succeeded",
        queuedOperation: null,
        preview: null,
      }),
    ).toBe(3);
  });

  test("shows destination summary in preview and never reports clean validation when errorCount is non-zero", async () => {
    const { previewImport } = setupOkfModal();
    previewImport.mockResolvedValueOnce({
      previewWorkspaceImport: {
        id: "imp-1",
        status: "previewed",
        queuedOperation: null,
        progressCurrent: 1,
        progressTotal: 1,
        preview: {
          detectedFormat: "okf_bundle",
          proposedWorkspaceTitle: "Ops Bundle",
          applyAllowed: false,
          counts: { documents: 2, assets: 0 },
          diagnostics: [],
          targetPlan: {
            okf: {
              bundleTitle: "Ops Bundle",
              conceptCount: 2,
              overviewCount: 1,
              skippedLogCount: 0,
              targetOverviewPreservedExisting: false,
              validation: {
                errorCount: 2,
                warningCount: 0,
                infoCount: 0,
                findings: [],
              },
            },
          },
        },
      },
    });

    renderModal();
    selectBundleFile();

    await waitFor(() =>
      expect(screen.getByTestId("okf-import-preview").isConnected).toBe(true),
    );
    const destination = screen.getByTestId("okf-import-preview-destination");
    expect(destination.textContent).toContain(
      "com.myoxus.okf-bundle.import.target-root",
    );
    expect(destination.textContent).toContain(
      "com.myoxus.okf-bundle.import.placement.new-subfolder",
    );
    const badge = screen.getByTestId("okf-import-validation-badge");
    expect(badge.textContent).toBe("com.myoxus.okf-bundle.validation.errors");
  });

  test("omits redundant confirmation diagnostics accordion when OKF preview already projects skipped logs, preserved overview, and findings", async () => {
    const { previewImport } = setupOkfModal();
    previewImport.mockResolvedValueOnce({
      previewWorkspaceImport: {
        id: "imp-1",
        status: "previewed",
        queuedOperation: null,
        progressCurrent: 1,
        progressTotal: 1,
        preview: {
          detectedFormat: "okf_bundle",
          proposedWorkspaceTitle: "Ops Bundle",
          applyAllowed: true,
          counts: { documents: 1, assets: 0 },
          diagnostics: [
            {
              code: "MIX_WORKSPACE_IMPORT_VAULT_CONTENT_NORMALIZED",
              severity: "informational",
            },
            {
              code: "MIX_WORKSPACE_IMPORT_ACTIVITY_HISTORY_OMITTED",
              severity: "informational",
            },
            {
              code: "MIX_WORKSPACE_IMPORT_MEMBERSHIPS_OMITTED",
              severity: "informational",
            },
            {
              code: "MIX_WORKSPACE_IMPORT_SESSIONS_OMITTED",
              severity: "informational",
            },
            {
              code: "MIX_WORKSPACE_IMPORT_SHARING_PUBLICATIONS_OMITTED",
              severity: "informational",
            },
            {
              code: "MIX_WORKSPACE_IMPORT_COMMENTS_OMITTED",
              severity: "informational",
            },
            {
              code: "MIX_WORKSPACE_IMPORT_EXTERNAL_INTEGRATIONS_CREDENTIALS_OMITTED",
              severity: "informational",
            },
          ],
          targetPlan: {
            okf: {
              bundleTitle: "Ops Bundle",
              conceptCount: 1,
              overviewCount: 0,
              skippedLogCount: 1,
              targetOverviewPreservedExisting: true,
              validation: {
                errorCount: 0,
                warningCount: 0,
                infoCount: 1,
                findings: [
                  {
                    code: "I205",
                    severity: "info",
                    path: "index.md",
                    message: "root index.md omits optional `license` field",
                  },
                ],
              },
            },
          },
        },
      },
    });

    renderModal();
    selectBundleFile();

    await waitFor(() =>
      expect(screen.getByTestId("okf-import-preview").isConnected).toBe(true),
    );
    expect(screen.getByTestId("okf-import-validation-badge").textContent).toBe(
      "com.myoxus.okf-bundle.validation.notes",
    );
    expect(screen.queryByTestId("okf-import-diagnostics-accordion")).toBeNull();
    expect(
      screen.getByTestId("okf-import-overview-preserved").isConnected,
    ).toBe(true);
  });
});
