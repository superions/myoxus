// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import type { BpmnImportResult } from "@myoxus/core/modules/mermaid-diagrams/services/bpmn-import";
import type { DocxImportAttempt } from "@myoxus/core/modules/doc/services/docs";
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

const state = vi.hoisted(() => ({
  services: new Map<unknown, unknown>(),
  jumpToPage: vi.fn(),
  runBpmnImport: vi.fn(),
  showDocxImportNotification: vi.fn(),
  downloadBlob: vi.fn(),
}));

vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useService: (token: unknown) => state.services.get(token),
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

vi.mock("@myoxus/core/components/hooks/use-system-online", () => ({
  useSystemOnline: () => true,
}));

vi.mock("@myoxus/core/components/hooks/use-navigate-helper", () => ({
  useNavigateHelper: () => ({ jumpToPage: state.jumpToPage }),
}));

vi.mock(
  "@myoxus/core/modules/mermaid-diagrams/services/bpmn-import",
  async (original) => {
    const actual =
      await original<
        typeof import("@myoxus/core/modules/mermaid-diagrams/services/bpmn-import")
      >();
    return {
      ...actual,
      runBpmnImport: (...args: unknown[]) => state.runBpmnImport(...args),
    };
  },
);

vi.mock("@virgultum/editor/shared/utils", async (original) => {
  const actual =
    await original<typeof import("@virgultum/editor/shared/utils")>();
  return {
    ...actual,
    downloadBlob: (...args: unknown[]) => state.downloadBlob(...args),
  };
});

vi.mock("./docx-result", async (original) => {
  const actual = await original<typeof import("./docx-result")>();
  return {
    ...actual,
    showDocxImportNotification: (...args: unknown[]) =>
      state.showDocxImportNotification(...args),
  };
});

import { GlobalDialogService } from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc/services/docs";
import { MermaidDiagramsService } from "@myoxus/core/modules/mermaid-diagrams";
import { GuardService } from "@myoxus/core/modules/permissions";
import {
  DefaultServerService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { ImportDialog } from "./document-import-modal";

function setupServices(initialDocx: DocxImportAttempt | null = null) {
  const docxImport$ = new LiveData<DocxImportAttempt | null>(initialDocx);
  const creation$ = new LiveData(null);
  state.services.clear();
  state.services.set(WorkspaceService, {
    workspace: { id: "ws-1", flavour: "myoxus-cloud", docCollection: {} },
  });
  state.services.set(DocsService, { docxImport$ });
  state.services.set(GuardService, {});
  state.services.set(MermaidDiagramsService, { creation$ });
  state.services.set(WorkspaceServerService, {
    server$: new LiveData({ id: "srv-1" }),
  });
  state.services.set(DefaultServerService, { server: { id: "srv-1" } });
  state.services.set(GlobalDialogService, { open: vi.fn() });
  state.services.set(WorkbenchService, {
    workbench: {
      open: vi.fn(),
      activeView$: new LiveData(null),
      location$: new LiveData({ pathname: "/all" }),
    },
  });
  return { docxImport$, creation$ };
}

beforeEach(() => {
  state.jumpToPage.mockReset();
  state.runBpmnImport.mockReset();
  state.showDocxImportNotification.mockReset();
  state.downloadBlob.mockReset();
});

afterEach(cleanup);

describe("ImportDialog", () => {
  test("completed prior Word import does not hijack the format picker on reopen", () => {
    setupServices({
      attemptId: "old-docx",
      workspaceId: "ws-1",
      workspaceName: "Main",
      origin: "/all",
      filename: "done.docx",
      status: "complete",
      id: "doc-1",
      title: "Imported Word",
      ready: true,
      warnings: [],
    });

    render(
      <MyoxusUIProvider>
        <ImportDialog close={vi.fn()} />
      </MyoxusUIProvider>,
    );

    expect(screen.queryByTestId("docx-import-result")).toBeNull();
    expect(
      screen.getByTestId("editor-option-menu-import-markdown-files")
        .isConnected,
    ).toBe(true);
    expect(
      screen.getByTestId("editor-option-menu-import-docx").isConnected,
    ).toBe(true);
  });

  test("active Word import shows DocxImportStatus immediately", () => {
    setupServices({
      attemptId: "active-docx",
      workspaceId: "ws-1",
      workspaceName: "Main",
      origin: "/all",
      filename: "running.docx",
      status: "importing",
    });

    render(
      <MyoxusUIProvider>
        <ImportDialog close={vi.fn()} />
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("docx-import-result").isConnected).toBe(true);
  });

  test("BPMN import renders BpmnImportStatus with per-file diagnostics, download, and retry", async () => {
    setupServices(null);
    const failedFile = new File(["<xml/>"], "broken.bpmn", {
      type: "application/xml",
    });
    const bpmnImport: BpmnImportResult = {
      docIds: [],
      entries: [
        {
          file: failedFile,
          inspection: {
            status: "incomplete-di",
            source: "<definitions/>",
            bytes: new Uint8Array(),
            error: { code: "BPMN_INCOMPLETE_DI" },
          },
          creation: {
            status: "failed",
            docId: "diag-orig-1",
            stage: "content",
          },
        },
      ],
    };
    const retried: BpmnImportResult = {
      docIds: ["diag-orig-1"],
      entries: [
        {
          file: failedFile,
          inspection: {
            status: "incomplete-di",
            source: "<definitions/>",
            bytes: new Uint8Array(),
            error: { code: "BPMN_INCOMPLETE_DI" },
          },
          creation: { status: "ready", docId: "diag-orig-1" },
        },
      ],
    };
    state.runBpmnImport.mockResolvedValueOnce(retried);

    render(
      <MyoxusUIProvider>
        <ImportDialog close={vi.fn()} bpmnImport={bpmnImport} />
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("bpmn-import-results").isConnected).toBe(true);
    expect(screen.getByText("broken.bpmn").isConnected).toBe(true);

    fireEvent.click(screen.getByText("com.myoxus.attachment.download"));
    expect(state.downloadBlob).toHaveBeenCalledWith(failedFile, "broken.bpmn");

    fireEvent.click(screen.getByText("Retry"));
    await waitFor(() => expect(state.runBpmnImport).toHaveBeenCalledTimes(1));
    expect(state.runBpmnImport.mock.calls[0][1]).toBe(bpmnImport);
  });
});
