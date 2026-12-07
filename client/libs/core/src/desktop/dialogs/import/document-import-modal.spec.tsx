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
  openFilesWith: vi.fn(),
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
    openFilesWith: (...args: unknown[]) => state.openFilesWith(...args),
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
import { OfficeFileInsertDialog } from "./office-file-insert-dialog";

function setupServices(initialDocx: DocxImportAttempt | null = null) {
  const docxImport$ = new LiveData<DocxImportAttempt | null>(initialDocx);
  const pptxImport$ = new LiveData(null);
  const importDocx = vi.fn(async () => null);
  const importPptx = vi.fn(async () => null);
  const creation$ = new LiveData(null);
  state.services.clear();
  state.services.set(WorkspaceService, {
    workspace: { id: "ws-1", flavour: "myoxus-cloud", docCollection: {} },
  });
  state.services.set(DocsService, {
    docxImport$,
    importDocx,
    pptxImport$,
    importPptx,
  });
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
  return { docxImport$, importDocx, creation$ };
}

beforeEach(() => {
  state.jumpToPage.mockReset();
  state.runBpmnImport.mockReset();
  state.showDocxImportNotification.mockReset();
  state.downloadBlob.mockReset();
  state.openFilesWith.mockReset();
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

  test("dropping a .docx file onto the Import Modal imports it directly without opening a file picker", async () => {
    const { importDocx } = setupServices(null);
    const dropped = new File(["docx-bytes"], "proposal.docx", {
      type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    });

    render(
      <MyoxusUIProvider>
        <ImportDialog close={vi.fn()} />
      </MyoxusUIProvider>,
    );

    const dropzone = document.body.querySelector(
      '[data-myoxus-ui-role="import-dialog-dropzone"]',
    );
    expect(dropzone).not.toBeNull();
    fireEvent.drop(dropzone!, {
      dataTransfer: {
        files: [dropped],
        items: [
          {
            kind: "file",
            type: dropped.type,
            getAsFile: () => dropped,
          },
        ],
        types: ["Files"],
      },
    });

    await waitFor(() => expect(importDocx).toHaveBeenCalledTimes(1));
    const [selectFile, originPath] = importDocx.mock.calls[0] as unknown as [
      () => Promise<File | undefined>,
      string,
    ];
    expect(originPath).toBe("/all");
    expect(await selectFile()).toBe(dropped);
    expect(state.openFilesWith).not.toHaveBeenCalled();
  });

  test("OfficeFileInsertDialog executes insert-blocks, linked-subpage, and keep-attachment actions", async () => {
    const { importDocx } = setupServices(null);
    const importOfficeBlocks = vi.fn(async () => ({
      ok: true as const,
      payload: {
        title: "Proposal",
        contentRootIds: ["p1"],
        footnoteDefinitionIds: [],
        blocks: [
          { id: "p1", flavour: "myoxus:paragraph", props: {}, children: [] },
        ],
        warnings: [],
        bestEffort: true,
      },
    }));
    const existingDocs = state.services.get(DocsService) as Record<
      string,
      unknown
    >;
    state.services.set(DocsService, { ...existingDocs, importOfficeBlocks });

    const file = new File(["docx"], "proposal.docx");
    const onInsertBlocks = vi.fn();
    const onInsertLinkedSubPage = vi.fn();
    const onKeepAttachment = vi.fn(async () => {});
    const close = vi.fn();

    const view = render(
      <MyoxusUIProvider>
        <OfficeFileInsertDialog
          file={file}
          targetDocId="page-1"
          onInsertBlocks={onInsertBlocks}
          onInsertLinkedSubPage={onInsertLinkedSubPage}
          onKeepAttachment={onKeepAttachment}
          close={close}
        />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByTestId("office-insert-choice-blocks"));
    await waitFor(() => expect(onInsertBlocks).toHaveBeenCalledTimes(1));
    expect(importOfficeBlocks).toHaveBeenCalledWith(
      expect.objectContaining({
        file,
        targetDocId: "page-1",
        signal: expect.any(AbortSignal),
      }),
    );
    expect(close).toHaveBeenCalledTimes(1);

    view.unmount();
    close.mockReset();
    importDocx.mockResolvedValueOnce({
      attemptId: "a1",
      workspaceId: "ws-1",
      workspaceName: "Main",
      origin: "/all",
      filename: "proposal.docx",
      status: "complete",
      id: "new-subpage-1",
      title: "Proposal",
      warnings: [],
      ready: true,
    } as never);

    const view2 = render(
      <MyoxusUIProvider>
        <OfficeFileInsertDialog
          file={file}
          targetDocId="page-1"
          onInsertBlocks={onInsertBlocks}
          onInsertLinkedSubPage={onInsertLinkedSubPage}
          onKeepAttachment={onKeepAttachment}
          close={close}
        />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByTestId("office-insert-choice-subpage"));
    await waitFor(() =>
      expect(onInsertLinkedSubPage).toHaveBeenCalledWith("new-subpage-1"),
    );
    expect(close).toHaveBeenCalledTimes(1);

    view2.unmount();
    close.mockReset();
    render(
      <MyoxusUIProvider>
        <OfficeFileInsertDialog
          file={file}
          targetDocId="page-1"
          onInsertBlocks={onInsertBlocks}
          onInsertLinkedSubPage={onInsertLinkedSubPage}
          onKeepAttachment={onKeepAttachment}
          close={close}
        />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByTestId("office-insert-choice-attachment"));
    await waitFor(() => expect(onKeepAttachment).toHaveBeenCalledTimes(1));
    expect(close).toHaveBeenCalledTimes(1);

    // Attachment failure uses generic import-failed copy rather than sub-page copy.
    onKeepAttachment.mockRejectedValueOnce(new Error("upload failed"));
    const view3 = render(
      <MyoxusUIProvider>
        <OfficeFileInsertDialog
          file={file}
          targetDocId="page-1"
          onInsertBlocks={onInsertBlocks}
          onInsertLinkedSubPage={onInsertLinkedSubPage}
          onKeepAttachment={onKeepAttachment}
          close={close}
        />
      </MyoxusUIProvider>,
    );
    fireEvent.click(screen.getByTestId("office-insert-choice-attachment"));
    await waitFor(() =>
      expect(document.body.textContent).toContain(
        "com.myoxus.import.status.failed.message",
      ),
    );
    expect(document.body.textContent).not.toContain(
      "com.myoxus.import.word.unknown",
    );
    view3.unmount();
  });

  test("dropping .odt/.rtf/.doc files onto ImportDialog imports directly and OfficeFileInsertDialog unlocks password-protected files inline", async () => {
    const { importDocx } = setupServices(null);
    const odtFile = new File(["odt-bytes"], "brief.odt", {
      type: "application/vnd.oasis.opendocument.text",
    });

    const view = render(
      <MyoxusUIProvider>
        <ImportDialog close={vi.fn()} />
      </MyoxusUIProvider>,
    );

    expect(
      screen.getByTestId("editor-option-menu-import-docx").textContent,
    ).toContain("com.myoxus.import.office");

    const dropzone = document.body.querySelector(
      '[data-myoxus-ui-role="import-dialog-dropzone"]',
    );
    expect(dropzone).not.toBeNull();
    fireEvent.drop(dropzone!, {
      dataTransfer: {
        files: [odtFile],
        items: [{ kind: "file", type: odtFile.type, getAsFile: () => odtFile }],
        types: ["Files"],
      },
    });

    await waitFor(() => expect(importDocx).toHaveBeenCalledTimes(1));
    const [selectFile] = importDocx.mock.calls[0] as unknown as [
      () => Promise<File | undefined>,
    ];
    expect(await selectFile()).toBe(odtFile);
    expect(state.openFilesWith).not.toHaveBeenCalled();

    view.unmount();

    // OfficeFileInsertDialog inline password unlock on password_required -> success.
    const importOfficeBlocks = vi
      .fn()
      .mockResolvedValueOnce({
        ok: false as const,
        reason: "password_required",
      })
      .mockResolvedValueOnce({
        ok: true as const,
        payload: {
          title: "Unlocked ODT",
          contentRootIds: ["p1"],
          footnoteDefinitionIds: [],
          blocks: [
            { id: "p1", flavour: "myoxus:paragraph", props: {}, children: [] },
          ],
          warnings: [],
          bestEffort: true,
        },
      });
    const existingDocs = state.services.get(DocsService) as Record<
      string,
      unknown
    >;
    state.services.set(DocsService, { ...existingDocs, importOfficeBlocks });
    const onInsertBlocks = vi.fn();
    const close = vi.fn();

    render(
      <MyoxusUIProvider>
        <OfficeFileInsertDialog
          file={odtFile}
          targetDocId="page-1"
          onInsertBlocks={onInsertBlocks}
          onInsertLinkedSubPage={vi.fn()}
          onKeepAttachment={vi.fn(async () => {})}
          close={close}
        />
      </MyoxusUIProvider>,
    );

    expect(screen.getByText("ODT")).toBeTruthy();
    fireEvent.click(screen.getByTestId("office-insert-choice-blocks"));
    await waitFor(() =>
      expect(screen.getByTestId("office-insert-password-input")).toBeTruthy(),
    );
    const pwInput = screen.getByTestId(
      "office-insert-password-input",
    ) as HTMLInputElement;
    fireEvent.change(pwInput, { target: { value: "open-sesame" } });
    fireEvent.click(screen.getByTestId("office-insert-password-submit"));

    await waitFor(() => expect(onInsertBlocks).toHaveBeenCalledTimes(1));
    expect(importOfficeBlocks).toHaveBeenLastCalledWith(
      expect.objectContaining({
        file: odtFile,
        targetDocId: "page-1",
        password: "open-sesame",
        signal: expect.any(AbortSignal),
      }),
    );
    expect(close).toHaveBeenCalledTimes(1);
  });

  test("infers dropped .pptx and .potx files and triggers PowerPoint import option", async () => {
    setupServices();
    const docs = state.services.get(DocsService) as {
      importPptx: ReturnType<typeof vi.fn>;
    };

    render(
      <MyoxusUIProvider>
        <ImportDialog close={vi.fn()} />
      </MyoxusUIProvider>,
    );

    const pptxOption = screen.getByTestId("editor-option-menu-import-pptx");
    expect(pptxOption).toBeTruthy();

    const dropzone = document.querySelector(
      '[data-myoxus-ui-role="import-dialog-dropzone"]',
    ) as HTMLElement;
    const pptxFile = new File(["PK\x03\x04"], "roadmap.pptx", {
      type: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    });
    const dropFile = (file: File) =>
      fireEvent.drop(dropzone, {
        dataTransfer: {
          files: [file],
          items: [{ kind: "file", type: file.type, getAsFile: () => file }],
          types: ["Files"],
        },
      });
    dropFile(pptxFile);

    await waitFor(() => expect(docs.importPptx).toHaveBeenCalledTimes(1));
    const [selectPptx] = docs.importPptx.mock.calls[0] as [
      () => Promise<File | undefined>,
    ];
    expect(await selectPptx()).toBe(pptxFile);

    const potxFile = new File(["PK\x03\x04"], "corporate.potx", {
      type: "application/vnd.openxmlformats-officedocument.presentationml.template",
    });
    dropFile(potxFile);

    await waitFor(() => expect(docs.importPptx).toHaveBeenCalledTimes(2));
    const [selectPotx] = docs.importPptx.mock.calls[1] as [
      () => Promise<File | undefined>,
    ];
    expect(await selectPotx()).toBe(potxFile);
  });
});
