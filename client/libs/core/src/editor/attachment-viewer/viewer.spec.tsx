// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { NavigateContext } from "@myoxus/core/components/hooks/use-navigate-helper";
import { DocsService } from "@myoxus/core/modules/doc/services/docs";
import { PDFService, PDFStatus } from "@myoxus/core/modules/pdf";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { FetchService } from "@myoxus/core/modules/server/services/fetch";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { FrameworkRoot, LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { signal } from "@preact/signals-core";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
  waitFor,
} from "@testing-library/react";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import { of } from "rxjs";
import { afterEach, describe, expect, test, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  download: vi.fn().mockResolvedValue(undefined),
  intersectionCallbacks: [] as Array<
    (entry: IntersectionObserverEntry) => void
  >,
  renderedScales: [] as Array<number | undefined>,
}));

vi.mock("@myoxus/i18n", () => {
  const overrides: Record<string, () => string> = {
    "com.myoxus.attachment.download": () => "Herunterladen",
    "com.myoxus.common.open-menu": () => "Menü öffnen",
    "com.myoxus.attachment.preview.error.title": () => "Preview failed",
    "com.myoxus.office.preview.edit-as-page": () => "Edit as Myoxus page",
    "com.myoxus.office.preview.open": () => "Open preview",
    "com.myoxus.office.preview.unlock": () => "Unlock preview",
    "com.myoxus.office.password.placeholder": () => "Document password",
  };
  const i18nProxy = new Proxy(overrides, {
    get(target, prop: string) {
      if (prop === "language") return "en";
      if (prop === "t") return (key: string) => key;
      if (prop in target) return target[prop];
      return () => prop;
    },
  });
  return { useI18n: () => i18nProxy as any };
});

vi.mock("./attachment-actions", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./attachment-actions")>();
  return { ...actual, download: mocks.download };
});

vi.mock("@myoxus/ui-facade", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/ui-facade")>();
  return {
    ...actual,
    observeIntersection: (
      _el: Element,
      cb: (entry: IntersectionObserverEntry) => void,
    ) => {
      mocks.intersectionCallbacks.push(cb);
      return () => {
        const idx = mocks.intersectionCallbacks.indexOf(cb);
        if (idx >= 0) mocks.intersectionCallbacks.splice(idx, 1);
      };
    },
  };
});

vi.mock("@myoxus/core/modules/pdf/views", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@myoxus/core/modules/pdf/views")>();
  return {
    ...actual,
    PDFPageRenderer: ({
      pageNum,
      scale,
    }: {
      pageNum: number;
      scale?: number;
    }) => {
      mocks.renderedScales.push(scale);
      return <div data-testid={`pdf-page-${pageNum}`} data-scale={scale} />;
    },
  };
});

import { classifyAttachment, isSupportedEmailFile } from "./attachment-actions";
import { AttachmentEmbedPreview } from "./embed-preview";
import {
  OfficeAttachmentPreview,
  type OfficePreviewDocument,
} from "./office/office-preview";
import {
  PDFViewerEmbedded,
  PDFViewerInner,
  resolvePdfDevicePixelRatio,
} from "./pdf/viewer";
import { AttachmentViewer, AttachmentWorkbenchHeader, Titlebar } from "./shell";
import { AttachmentPreviewErrorBoundary } from "./unsupported-preview";

const model = {} as AttachmentBlockModel;

function renderWithProvider(node: React.ReactNode) {
  return render(<MyoxusUIProvider>{node}</MyoxusUIProvider>);
}

afterEach(() => {
  cleanup();
  mocks.download.mockClear();
  mocks.intersectionCallbacks.length = 0;
  mocks.renderedScales.length = 0;
  vi.useRealTimers();
});

describe("attachment viewer header actions", () => {
  test("Workbench uses the shared burger and both localized download paths", async () => {
    renderWithProvider(
      <AttachmentWorkbenchHeader
        model={model}
        name="report"
        ext="pdf"
        size="1 MB"
      />,
    );

    const directDownload = screen.getByRole("button", {
      name: "Herunterladen",
    });
    const burger = screen.getByRole("button", { name: "Menü öffnen" });
    expect(burger.dataset.myoxusUiRole).toBe("workbench-header-menu");

    fireEvent.click(directDownload);
    await waitFor(() => expect(mocks.download).toHaveBeenCalledWith(model));

    fireEvent.click(burger);
    fireEvent.click(
      await screen.findByRole("menuitem", { name: "Herunterladen" }),
    );
    await waitFor(() => expect(mocks.download).toHaveBeenCalledTimes(2));
  });

  test("Peek keeps its contextual overflow without adopting the Workbench role", async () => {
    renderWithProvider(
      <Titlebar model={model} name="report" ext="pdf" size="1 MB" />,
    );

    const overflow = screen.getByRole("button", { name: "Menü öffnen" });
    expect(overflow.dataset.myoxusUiRole).not.toBe("workbench-header-menu");
    screen.getByRole("button", { name: "Herunterladen" });

    fireEvent.click(overflow);
    fireEvent.click(
      await screen.findByRole("menuitem", { name: "Herunterladen" }),
    );
    await waitFor(() => expect(mocks.download).toHaveBeenCalledWith(model));
  });
});

describe("attachment classification, PDF viewer parity & error boundary (FIX-B3)", () => {
  test("classifyAttachment falls back to audio extensions when MIME type is empty or generic", () => {
    for (const filename of [
      "voice.mp3",
      "meeting.m4a",
      "clip.WAV",
      "note.ogg",
      "lossless.flac",
      "stream.aac",
      "podcast.opus",
    ]) {
      expect(
        classifyAttachment({
          props: { name: filename, type: "application/octet-stream" },
        } as unknown as AttachmentBlockModel),
      ).toBe("audio");
    }
    expect(
      classifyAttachment({
        props: { name: "spec.pdf", type: "" },
      } as unknown as AttachmentBlockModel),
    ).toBe("pdf");
  });

  test("PDF DPR helper returns true devicePixelRatio independent of zoom", () => {
    const origDpr = window.devicePixelRatio;
    Object.defineProperty(window, "devicePixelRatio", {
      configurable: true,
      value: 2,
    });
    try {
      expect(resolvePdfDevicePixelRatio()).toBe(2);
    } finally {
      Object.defineProperty(window, "devicePixelRatio", {
        configurable: true,
        value: origDpr,
      });
    }
  });

  test("PDFViewerInner supports Ctrl/Cmd +/-/0 zoom shortcuts and Shift+Enter find-previous", async () => {
    const fakePdf = {
      id: "pdf-1",
      renderer: {
        ob$: (_op: string, { pageNum }: { pageNum: number }) =>
          of(pageNum === 0 ? ["alpha first"] : ["alpha second"]),
      },
      page: () => ({
        page: {
          bitmap$: new LiveData(null),
          render: Object.assign(vi.fn(), { unsubscribe: vi.fn() }),
        },
        release: vi.fn(),
      }),
    } as unknown as Parameters<typeof PDFViewerInner>[0]["pdf"];

    const meta = {
      pageCount: 2,
      maxSize: { width: 600, height: 800 },
      pageSizes: [
        { width: 600, height: 800 },
        { width: 600, height: 800 },
      ],
    };

    renderWithProvider(<PDFViewerInner pdf={fakePdf} meta={meta} />);

    const viewer = screen.getByTestId("pdf-viewer");
    const zoomLabel = () =>
      viewer.querySelector('[data-myoxus-ui-role="pdf-preview-zoom-level"]')
        ?.textContent;

    expect(zoomLabel()).toBe("Fit");

    // Ctrl/Cmd + zooms in, - zooms out, 0 resets to Fit
    fireEvent.keyDown(viewer, { key: "+", ctrlKey: true });
    expect(zoomLabel()).toBe("125%");
    fireEvent.keyDown(viewer, { key: "-", ctrlKey: true });
    expect(zoomLabel()).toBe("Fit");
    fireEvent.keyDown(viewer, { key: "+", metaKey: true });
    expect(zoomLabel()).toBe("125%");
    fireEvent.keyDown(viewer, { key: "0", ctrlKey: true });
    expect(zoomLabel()).toBe("Fit");

    // Ctrl+F opens find bar; Shift+Enter cycles backward
    fireEvent.keyDown(viewer, { key: "f", ctrlKey: true });
    const searchInput = await screen.findByLabelText("Find in document");
    fireEvent.change(searchInput, { target: { value: "alpha" } });

    const findBar = screen.getByTestId("pdf-find-bar");
    await waitFor(() => expect(findBar.textContent).toContain("1/2"));

    fireEvent.keyDown(searchInput, { key: "Enter" });
    await waitFor(() => expect(findBar.textContent).toContain("2/2"));

    fireEvent.keyDown(searchInput, { key: "Enter", shiftKey: true });
    await waitFor(() => expect(findBar.textContent).toContain("1/2"));
  });

  test("PDFViewerEmbedded defers PDF worker acquisition until intersecting and renders footer + page controls", async () => {
    const getPdf = vi.fn(() => ({
      pdf: {
        id: "pdf-lazy",
        state$: new LiveData({
          status: PDFStatus.Opened,
          meta: {
            pageCount: 3,
            maxSize: { width: 600, height: 800 },
            pageSizes: [
              { width: 600, height: 800 },
              { width: 600, height: 800 },
              { width: 600, height: 800 },
            ],
          },
        }),
        page: () => ({
          page: {
            bitmap$: new LiveData(null),
            render: Object.assign(vi.fn(), { unsubscribe: vi.fn() }),
          },
          release: vi.fn(),
        }),
      },
      release: vi.fn(),
    }));

    const provider = {
      get: (service: unknown) => {
        if (service === PDFService) return { get: getPdf };
        throw new Error("Unexpected service");
      },
      getOptional: () => undefined,
    };

    const embedModel = {
      id: "att-1",
      props: {
        name: "handbook.pdf",
        name$: signal("handbook.pdf"),
        sourceId$: signal("blob-pdf-1"),
      },
    } as unknown as AttachmentBlockModel;

    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <PDFViewerEmbedded model={embedModel} onOpenPeek={vi.fn()} />
      </FrameworkRoot>,
    );

    // Must NOT eagerly acquire PDF worker while offscreen!
    expect(getPdf).not.toHaveBeenCalled();
    screen.getByText("handbook.pdf");

    // Trigger IntersectionObserver entry -> debounced acquire fires (~377ms).
    act(() => {
      for (const cb of mocks.intersectionCallbacks) {
        cb({ isIntersecting: true } as IntersectionObserverEntry);
      }
    });

    await waitFor(() => expect(getPdf).toHaveBeenCalledWith("blob-pdf-1"), {
      timeout: 2000,
    });
    expect(
      screen.getByRole("button", { name: "Prev" }).hasAttribute("disabled"),
    ).toBe(true);
    expect(
      screen.getByRole("button", { name: "Next" }).hasAttribute("disabled"),
    ).toBe(false);
  });

  test("AttachmentPreviewErrorBoundary isolates child render errors without crashing host", () => {
    const consoleErrorSpy = vi
      .spyOn(console, "error")
      .mockImplementation(() => {});
    function BrokenViewer(): React.ReactElement {
      throw new Error("Corrupted attachment payload");
    }

    try {
      renderWithProvider(
        <div data-testid="host-shell">
          <AttachmentPreviewErrorBoundary>
            <BrokenViewer />
          </AttachmentPreviewErrorBoundary>
        </div>,
      );
      const host = within(screen.getByTestId("host-shell"));
      const error = host.getByTestId("attachment-viewer-error");
      expect(error.textContent).toContain("Corrupted attachment payload");
    } finally {
      consoleErrorSpy.mockRestore();
    }
  });
});

function createOfficeFramework({
  flavour = "myoxus-cloud",
  fetchMock,
  canCreateDoc = true,
  convertBlobToDoc = vi.fn().mockResolvedValue({
    attemptId: "att-1",
    workspaceId: "ws-1",
    workspaceName: "Workspace",
    origin: "/",
    filename: "report.docx",
    status: "complete",
    id: "new-doc-1",
    title: "Report",
    warnings: [],
    ready: true,
  }),
  convertPptxBlobToDoc = vi.fn().mockResolvedValue(null),
  importEmailFromBlob = vi.fn().mockResolvedValue({
    status: "complete",
    workspaceId: "ws-1",
    id: "email-doc-1",
    title: "Q1 Review",
    warnings: [],
    attachmentsImported: 1,
    attachmentsSkipped: 0,
    skippedAttachments: [],
    remoteImagesBlocked: true,
    remoteImagesBlockedCount: 1,
    ready: true,
  }),
  peekClose = vi.fn(),
  peekOpen = vi.fn().mockResolvedValue(undefined),
}: {
  flavour?: string;
  fetchMock?: ReturnType<typeof vi.fn>;
  canCreateDoc?: boolean;
  convertBlobToDoc?: ReturnType<typeof vi.fn>;
  convertPptxBlobToDoc?: ReturnType<typeof vi.fn>;
  importEmailFromBlob?: ReturnType<typeof vi.fn>;
  peekClose?: ReturnType<typeof vi.fn>;
  peekOpen?: ReturnType<typeof vi.fn>;
}) {
  const server =
    flavour === "local"
      ? undefined
      : {
          scope: {
            get: (service: unknown) => {
              if (service === FetchService) {
                return { fetch: fetchMock ?? vi.fn() };
              }
              throw new Error(`Unexpected server service: ${String(service)}`);
            },
          },
        };
  const services = new Map<unknown, unknown>([
    [
      WorkspaceService,
      { workspace: { id: "ws-1", flavour, name$: new LiveData("Workspace") } },
    ],
    [WorkspaceServerService, { server$: new LiveData(server), server }],
    [
      GuardService,
      {
        can$: (action: string) =>
          new LiveData(action === "Workspace_CreateDoc" ? canCreateDoc : false),
      },
    ],
    [
      DocsService,
      {
        convertBlobToDoc,
        convertPptxBlobToDoc,
        importEmailFromBlob,
        previewEmailAttachment: (
          args: Parameters<DocsService["previewEmailAttachment"]>[0],
        ) =>
          DocsService.prototype.previewEmailAttachment.call(
            { framework: provider } as unknown as DocsService,
            args,
          ),
        docxImport$: new LiveData(null),
        pptxImport$: new LiveData(null),
      },
    ],
    [PeekViewService, { peekView: { close: peekClose, open: peekOpen } }],
    [
      WorkbenchService,
      {
        workbench: {
          location$: new LiveData({ pathname: "/doc-1" }),
          open: vi.fn(),
        },
      },
    ],
  ]);

  const provider = {
    get: (service: unknown) => {
      if (services.has(service)) return services.get(service);
      throw new Error(`Unexpected service: ${String(service)}`);
    },
    getOptional: (service: unknown) => services.get(service),
  };

  return provider;
}

function createOfficeAttachmentModel(
  overrides?: Partial<{
    id: string;
    name: string;
    type: string;
    sourceId: string | undefined;
    size: number;
  }>,
): AttachmentBlockModel {
  const name = overrides?.name ?? "report.docx";
  const type =
    overrides?.type ??
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
  const sourceId =
    overrides && "sourceId" in overrides ? overrides.sourceId : "blob-office-1";
  return {
    id: overrides?.id ?? "att-office-1",
    props: {
      name,
      name$: signal(name),
      type,
      sourceId,
      sourceId$: signal(sourceId),
      size: overrides?.size ?? 4096,
    },
  } as unknown as AttachmentBlockModel;
}

describe("Office attachment preview & one-click editing (OFF-09)", () => {
  test("classifyAttachment recognizes .docx, .doc, .odt, .fodt, and .rtf by MIME or extension", () => {
    const cases: Array<[string, string]> = [
      [
        "spec.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      ],
      ["legacy.doc", "application/msword"],
      ["notes.odt", "application/vnd.oasis.opendocument.text"],
      ["flat.fodt", "application/octet-stream"],
      ["memo.rtf", "application/rtf"],
      ["plain-ext.ODT", ""],
    ];
    for (const [name, type] of cases) {
      expect(
        classifyAttachment({
          props: { name, type },
        } as unknown as AttachmentBlockModel),
      ).toBe("office");
    }
    const emailCases: Array<[string, string]> = [
      ["invoice.eml", "message/rfc822"],
      ["outlook.MSG", "application/octet-stream"],
      ["rfc822-no-ext", "message/rfc822; charset=utf-8"],
      ["outlook-no-ext", "application/vnd.ms-outlook"],
    ];
    for (const [name, type] of emailCases) {
      expect(
        classifyAttachment({
          props: { name, type },
        } as unknown as AttachmentBlockModel),
      ).toBe("email");
    }
    expect(
      isSupportedEmailFile({ name: "evil.js", type: "message/rfc822" }),
    ).toBe(false);
    expect(
      classifyAttachment({
        props: { name: "evil.js", type: "message/rfc822" },
      } as unknown as AttachmentBlockModel),
    ).toBe("unsupported");
    expect(
      isSupportedEmailFile({ name: "invoice.pdf", type: "message/rfc822" }),
    ).toBe(false);
    expect(
      classifyAttachment({
        props: { name: "invoice.pdf", type: "message/rfc822" },
      } as unknown as AttachmentBlockModel),
    ).toBe("pdf");
    for (const dotfile of [".eml", ".msg"]) {
      expect(
        classifyAttachment({
          props: { name: dotfile, type: "" },
        } as unknown as AttachmentBlockModel),
      ).toBe("unsupported");
    }
    expect(
      classifyAttachment({
        props: {},
      } as unknown as AttachmentBlockModel),
    ).toBe("unsupported");
  });

  test("renders structured preview with sanitized SVG img, safe links, tables, footnotes, and truncation notice", async () => {
    const svgUri = `data:image/svg+xml;base64,${btoa('<svg xmlns="http://www.w3.org/2000/svg"></svg>')}`;
    const previewDoc: OfficePreviewDocument = {
      title: "Quarterly Architecture",
      format: "docx",
      truncated: true,
      bestEffort: true,
      warnings: [{ code: "metafile_vector_converted", count: 1 }],
      blocks: [
        { kind: "heading", level: 2, text: [{ text: "Overview" }] },
        {
          kind: "paragraph",
          text: [
            { text: "Read " },
            { text: "docs", link: "https://example.org/docs", bold: true },
            { text: " " },
            { text: "italicized", italic: true },
            { text: " " },
            { text: "removed", strike: true },
            { text: " and " },
            { text: "ignored-script", link: "javascript:alert(1)" },
            { text: " " },
            {
              text: "phish-creds",
              link: "https://user:pass@evil.example/login",
            },
            { text: " " },
            { text: "contact", link: "mailto:team@example.org" },
          ],
        },
        {
          kind: "list",
          listKind: "bulleted",
          items: [{ text: [{ text: "Vector bullet item" }] }],
        },
        {
          kind: "list",
          listKind: "numbered",
          items: [{ text: [{ text: "Ordered step one" }] }],
        },
        {
          kind: "table",
          headerRows: 1,
          rows: [
            [[{ text: "Metric" }], [{ text: "Status" }]],
            [[{ text: "Vector" }], [{ text: "Preserved" }]],
          ],
        },
        {
          kind: "image",
          dataUri: svgUri,
          mime: "image/svg+xml",
          alt: "Architecture diagram",
        },
        {
          kind: "image",
          dataUri: "javascript:alert(1)",
          mime: "image/svg+xml",
          alt: "Blocked image fallback",
        },
      ],
      footnotes: [
        {
          label: "1",
          blocks: [{ kind: "paragraph", text: [{ text: "Footnote detail" }] }],
        },
      ],
    };

    const fetchMock = vi.fn().mockResolvedValue(
      new Response(JSON.stringify(previewDoc), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    const provider = createOfficeFramework({ fetchMock });
    const officeModel = createOfficeAttachmentModel();

    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <OfficeAttachmentPreview model={officeModel} />
      </FrameworkRoot>,
    );

    await screen.findByTestId("office-preview-content");
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/workspaces/ws-1/docs/office-preview",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({
          blobKey: "blob-office-1",
          filename: "report.docx",
        }),
      }),
    );

    const preview = within(screen.getByTestId("office-preview-content"));
    preview.getByRole("heading", { name: "Quarterly Architecture", level: 1 });
    preview.getByRole("heading", { name: "Overview", level: 2 });
    preview.getByRole("columnheader", { name: "Metric" });
    preview.getByRole("cell", { name: "Preserved" });
    preview.getByText("Footnote detail");
    preview.getByTestId("office-preview-truncated");
    preview.getByTestId("office-preview-warnings");

    const safeLink = screen.getByRole("link", { name: "docs" });
    expect(safeLink.getAttribute("href")).toBe("https://example.org/docs");
    const mailtoLink = screen.getByRole("link", { name: "contact" });
    expect(mailtoLink.getAttribute("href")).toBe("mailto:team@example.org");
    // Unsafe javascript: and credential-bearing phishing links must be rendered as inert text, never <a>.
    expect(screen.queryByRole("link", { name: "ignored-script" })).toBeNull();
    expect(preview.getByText(/ignored-script/).closest("a")).toBeNull();
    expect(screen.queryByRole("link", { name: "phish-creds" })).toBeNull();
    expect(preview.getByText(/phish-creds/).closest("a")).toBeNull();

    // Vector SVG renders strictly via browser-isolated <img> with data:image/svg+xml
    // and never stretches small figures to full column width.
    const diagramImg = screen.getByRole("img", {
      name: "Architecture diagram",
    });
    expect(diagramImg.getAttribute("src")).toBe(svgUri);
    expect(diagramImg.style.width).toBe("auto");
    expect(diagramImg.style.maxWidth).toBe("100%");
    expect(diagramImg.parentElement?.className).not.toContain(
      "mantine-Stack-root",
    );
    // Inline italic & strikethrough survive global CSS resets via explicit Mantine Text props.
    const emEl = screen.getByText("italicized");
    expect(emEl.tagName.toLowerCase()).toBe("em");
    expect(emEl.style.fontStyle).toBe("italic");
    const delEl = screen.getByText("removed");
    expect(delEl.tagName.toLowerCase()).toBe("del");
    expect(delEl.style.textDecoration).toBe("line-through");
    // Bulleted and numbered lists render via Mantine List with explicit list markers.
    const bulletLi = screen.getByText("Vector bullet item").closest("li");
    const orderedLi = screen.getByText("Ordered step one").closest("li");
    expect(bulletLi?.closest("ul")?.style.listStyleType).toBe("disc");
    expect(orderedLi?.closest("ol")?.style.listStyleType).toBe("decimal");
    // Unsafe image URI falls back to plain alt text rather than mounting <img src="javascript:...">
    expect(
      screen.queryByRole("img", { name: "Blocked image fallback" }),
    ).toBeNull();
    preview.getByText("Blocked image fallback");
  });

  test("unlocks password-protected preview and forwards ephemeral password on one-click conversion", async () => {
    const previewDoc: OfficePreviewDocument = {
      title: "Secret Plan",
      format: "docx",
      truncated: false,
      bestEffort: true,
      warnings: [],
      blocks: [
        { kind: "paragraph", text: [{ text: "Unlocked content body" }] },
      ],
      footnotes: [],
    };
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ code: "password_required" }), {
          status: 422,
          headers: { "content-type": "application/json" },
        }),
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ code: "invalid_password" }), {
          status: 422,
          headers: { "content-type": "application/json" },
        }),
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify(previewDoc), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      );
    const convertBlobToDoc = vi.fn().mockResolvedValue({
      attemptId: "att-1",
      workspaceId: "ws-1",
      workspaceName: "Workspace",
      origin: "/doc-1",
      filename: "secret.docx",
      status: "complete",
      id: "doc-unlocked-1",
      title: "Secret Plan",
      warnings: [],
      ready: true,
    });
    const peekClose = vi.fn();
    const navigate = vi.fn();
    const provider = createOfficeFramework({
      fetchMock,
      convertBlobToDoc,
      peekClose,
    });
    const officeModel = createOfficeAttachmentModel({ name: "secret.docx" });

    renderWithProvider(
      <NavigateContext.Provider value={navigate}>
        <FrameworkRoot framework={provider as never}>
          <AttachmentViewer model={officeModel} />
        </FrameworkRoot>
      </NavigateContext.Provider>,
    );

    const passwordInput = await screen.findByTestId(
      "office-preview-password-input",
    );
    fireEvent.change(passwordInput, { target: { value: "wrong-pass" } });
    fireEvent.click(screen.getByTestId("office-preview-password-submit"));

    // After invalid_password, prompt remains visible for retry.
    const retryInput = await screen.findByTestId(
      "office-preview-password-input",
    );
    fireEvent.change(retryInput, { target: { value: "correct-pass" } });
    fireEvent.click(screen.getByTestId("office-preview-password-submit"));

    await screen.findByText("Unlocked content body");

    // Click sibling header CTA -> promotes to native Textdokument in one click with ephemeral password and closes Peek.
    const editBtn = screen.getByTestId("office-attachment-edit-as-page");
    fireEvent.click(editBtn);

    await waitFor(() =>
      expect(convertBlobToDoc).toHaveBeenCalledWith({
        blobKey: "blob-office-1",
        filename: "secret.docx",
        origin: "/doc-1",
        mode: "text_doc",
        declaredMime:
          "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        password: "correct-pass",
      }),
    );
    await waitFor(() => expect(peekClose).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(navigate).toHaveBeenCalledWith("/workspace/ws-1/doc-unlocked-1"),
    );
  });

  test("handles uploading and offline/local workspace fallback without server fetches", () => {
    const fetchMock = vi.fn();
    const uploadingProvider = createOfficeFramework({ fetchMock });
    const uploadingModel = createOfficeAttachmentModel({ sourceId: undefined });

    const { unmount } = renderWithProvider(
      <FrameworkRoot framework={uploadingProvider as never}>
        <OfficeAttachmentPreview model={uploadingModel} />
      </FrameworkRoot>,
    );
    screen.getByTestId("office-preview-loading");
    expect(fetchMock).not.toHaveBeenCalled();
    unmount();

    const localProvider = createOfficeFramework({
      flavour: "local",
      fetchMock,
    });
    const localModel = createOfficeAttachmentModel({ name: "notes.odt" });
    renderWithProvider(
      <FrameworkRoot framework={localProvider as never}>
        <OfficeAttachmentPreview model={localModel} />
      </FrameworkRoot>,
    );
    const offline = within(screen.getByTestId("office-preview-offline"));
    offline.getByText("Preview failed");
    offline.getByRole("button", { name: "Herunterladen" });
    expect(fetchMock).not.toHaveBeenCalled();
  });

  test("gates Edit as Myoxus page by Workspace_CreateDoc permission and shows format badge", () => {
    const officeModel = createOfficeAttachmentModel({
      name: "handbook.odt",
      type: "application/vnd.oasis.opendocument.text",
    });

    const readonlyProvider = createOfficeFramework({ canCreateDoc: false });
    const { unmount } = renderWithProvider(
      <FrameworkRoot framework={readonlyProvider as never}>
        <AttachmentWorkbenchHeader
          model={officeModel}
          name="handbook"
          ext="odt"
          size="12 KB"
        />
      </FrameworkRoot>,
    );
    const readonlyBtn = screen.getByTestId(
      "office-attachment-edit-as-page",
    ) as HTMLButtonElement;
    expect(readonlyBtn.disabled).toBe(true);
    expect(
      screen.getByTestId("office-attachment-format-badge").textContent,
    ).toBe("ODT");
    unmount();

    const writableProvider = createOfficeFramework({ canCreateDoc: true });
    renderWithProvider(
      <FrameworkRoot framework={writableProvider as never}>
        <Titlebar model={officeModel} name="handbook" ext="odt" size="12 KB" />
      </FrameworkRoot>,
    );
    const writableBtn = screen.getByTestId(
      "office-attachment-edit-as-page",
    ) as HTMLButtonElement;
    expect(writableBtn.disabled).toBe(false);
    cleanup();

    // `.dotx`/`.docm`/`.dotm` skip `/docs/office-preview`, hide secondary Page conversion,
    // and retain the primary native Text document CTA.
    const dotxFetch = vi.fn();
    const dotxConvert = vi.fn().mockResolvedValue(null);
    const dotxProvider = createOfficeFramework({
      fetchMock: dotxFetch,
      convertBlobToDoc: dotxConvert,
    });
    const dotxModel = createOfficeAttachmentModel({
      name: "letterhead.dotx",
      type: "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
      sourceId: "blob-dotx-1",
    });
    renderWithProvider(
      <FrameworkRoot framework={dotxProvider as never}>
        <AttachmentViewer model={dotxModel} />
      </FrameworkRoot>,
    );
    expect(dotxFetch).not.toHaveBeenCalled();
    expect(
      screen.getByTestId("office-attachment-format-badge").textContent,
    ).toBe("DOTX");
    fireEvent.click(screen.getByRole("button", { name: "Menü öffnen" }));
    expect(
      screen.queryByTestId("office-attachment-convert-to-page"),
    ).toBeNull();
    fireEvent.click(screen.getByTestId("office-attachment-edit-as-page"));
    expect(dotxConvert).toHaveBeenCalledWith({
      blobKey: "blob-dotx-1",
      filename: "letterhead.dotx",
      origin: "/doc-1",
      mode: "text_doc",
      declaredMime:
        "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    });
  });

  test("AttachmentEmbedPreview dispatches Office files to OfficeAttachmentEmbedded with Peek action", async () => {
    const previewDoc: OfficePreviewDocument = {
      title: "Embedded Memo",
      format: "rtf",
      truncated: false,
      bestEffort: true,
      warnings: [],
      blocks: [{ kind: "paragraph", text: [{ text: "Inline memo text" }] }],
      footnotes: [],
    };
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(JSON.stringify(previewDoc), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    const peekOpen = vi.fn().mockResolvedValue(undefined);
    const provider = createOfficeFramework({ fetchMock, peekOpen });
    const rtfModel = createOfficeAttachmentModel({
      name: "memo.rtf",
      type: "application/rtf",
    });

    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <AttachmentEmbedPreview model={rtfModel} />
      </FrameworkRoot>,
    );

    const embed = within(screen.getByTestId("office-attachment-embedded"));
    await embed.findByText("Inline memo text");

    fireEvent.click(screen.getByRole("button", { name: "Open preview" }));
    expect(peekOpen).toHaveBeenCalledWith({ element: rtfModel });
  });

  test("clears ephemeral unlocked password when attachment sourceId changes before conversion", async () => {
    const previewDoc: OfficePreviewDocument = {
      title: "Unlocked A",
      format: "docx",
      truncated: false,
      bestEffort: true,
      warnings: [],
      blocks: [{ kind: "paragraph", text: [{ text: "Doc A body" }] }],
      footnotes: [],
    };
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ code: "password_required" }), {
          status: 422,
        }),
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify(previewDoc), { status: 200 }),
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ ...previewDoc, title: "Replaced B" }), {
          status: 200,
        }),
      );
    const convertBlobToDoc = vi.fn().mockResolvedValue({
      attemptId: "att-2",
      workspaceId: "ws-1",
      workspaceName: "Workspace",
      origin: "/doc-1",
      filename: "secret.docx",
      status: "complete",
      id: "doc-b",
      title: "Replaced B",
      warnings: [],
      ready: true,
    });
    const provider = createOfficeFramework({ fetchMock, convertBlobToDoc });
    const officeModel = createOfficeAttachmentModel({
      name: "secret.docx",
      sourceId: "blob-a",
    });

    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <AttachmentViewer model={officeModel} />
      </FrameworkRoot>,
    );

    const passwordInput = await screen.findByTestId(
      "office-preview-password-input",
    );
    fireEvent.change(passwordInput, { target: { value: "secret-a" } });
    fireEvent.click(screen.getByTestId("office-preview-password-submit"));
    await screen.findByText("Doc A body");

    // Mutate attachment sourceId in place (e.g. "Replace attachment" action).
    (officeModel.props as { sourceId: string }).sourceId = "blob-b";
    officeModel.props.sourceId$.value = "blob-b";
    await screen.findByText("Replaced B");

    fireEvent.click(screen.getByTestId("office-attachment-edit-as-page"));
    await waitFor(() => expect(convertBlobToDoc).toHaveBeenCalledTimes(1));
    expect(convertBlobToDoc).toHaveBeenCalledWith({
      blobKey: "blob-b",
      filename: "secret.docx",
      origin: "/doc-1",
      mode: "text_doc",
      declaredMime:
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    });
  });

  test("preserves uploading state when a finite blobState$ completes after emitting needUpload", () => {
    const fetchMock = vi.fn();
    const provider = createOfficeFramework({ fetchMock, canCreateDoc: true });
    const finiteUploadingModel = {
      ...createOfficeAttachmentModel({ name: "syncing.docx" }),
      store: {
        blobSync: {
          blobState$: () => ({
            subscribe: (observer: {
              next?: (value: {
                needUpload: boolean;
                uploading: boolean;
              }) => void;
              complete?: () => void;
            }) => {
              observer.next?.({ needUpload: true, uploading: true });
              observer.complete?.();
              return { unsubscribe: vi.fn() };
            },
          }),
        },
      },
    } as unknown as AttachmentBlockModel;

    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <AttachmentViewer model={finiteUploadingModel} />
      </FrameworkRoot>,
    );

    screen.getByTestId("office-preview-loading");
    expect(
      (
        screen.getByTestId(
          "office-attachment-edit-as-page",
        ) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  test("classifies, previews, embeds, and converts PowerPoint (.ppt/.pptx) attachments", async () => {
    for (const [name, type] of [
      [
        "roadmap.pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
      ],
      ["template.potx", ""],
      ["kiosk.ppsx", ""],
      ["legacy.ppt", "application/vnd.ms-powerpoint"],
      ["old.pot", ""],
      ["talk.pps", ""],
    ]) {
      expect(
        classifyAttachment({
          props: { name, type },
        } as unknown as AttachmentBlockModel),
      ).toBe("presentation");
    }

    const thumbUri = `data:image/webp;base64,${btoa("RIFF0000WEBP")}`;
    const previewDoc = {
      title: "Board Update",
      format: "PPT",
      slideCount: 2,
      truncated: false,
      bestEffort: true,
      warnings: [],
      slides: [
        {
          index: 1,
          title: "Q4 Highlights",
          hidden: false,
          thumbnailDataUri: thumbUri,
          notes: "Mention EMEA expansion.",
          textExcerpt: ["Revenue up 18%"],
        },
        {
          index: 2,
          title: "Appendix",
          hidden: true,
          thumbnailDataUri: thumbUri,
          textExcerpt: [],
        },
      ],
    };
    const fetchMock = vi.fn().mockImplementation(() =>
      Promise.resolve(
        new Response(JSON.stringify(previewDoc), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      ),
    );
    const convertPptxBlobToDoc = vi.fn().mockResolvedValue({
      attemptId: "ppt-att-1",
      workspaceId: "ws-1",
      workspaceName: "Workspace",
      origin: "/doc-1",
      filename: "legacy.ppt",
      status: "complete",
      id: "deck-new-1",
      title: "Board Update",
      slideCount: 2,
      warnings: [],
      bestEffort: true,
      ready: true,
      detached: false,
    });
    const peekOpen = vi.fn().mockResolvedValue(undefined);
    const provider = createOfficeFramework({
      fetchMock,
      convertPptxBlobToDoc,
      peekOpen,
    });
    const pptModel = createOfficeAttachmentModel({
      id: "att-ppt-1",
      name: "legacy.ppt",
      type: "application/vnd.ms-powerpoint",
      sourceId: "blob-ppt-1",
    });

    // 1. Peek / full-page viewer renders slides, notes, PPT badge, and 1-click conversion.
    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <AttachmentViewer model={pptModel} />
      </FrameworkRoot>,
    );

    expect(
      screen.getByTestId("office-attachment-format-badge").textContent,
    ).toBe("PPT");
    await screen.findByText("Q4 Highlights");
    expect(screen.getByText("Revenue up 18%").textContent).toBe(
      "Revenue up 18%",
    );
    expect(screen.getByText("Mention EMEA expansion.").textContent).toBe(
      "Mention EMEA expansion.",
    );
    expect(screen.getAllByTestId("presentation-preview-slide")).toHaveLength(2);

    fireEvent.click(screen.getByTestId("office-attachment-edit-as-page"));
    await waitFor(() => expect(convertPptxBlobToDoc).toHaveBeenCalledTimes(1));
    expect(convertPptxBlobToDoc).toHaveBeenCalledWith({
      blobKey: "blob-ppt-1",
      filename: "legacy.ppt",
      origin: "/doc-1",
    });

    // 2. Inline embed dispatches to PresentationAttachmentEmbedded with Peek action.
    cleanup();
    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <AttachmentEmbedPreview model={pptModel} />
      </FrameworkRoot>,
    );
    expect(
      screen.getByTestId("presentation-attachment-embedded"),
    ).toBeInstanceOf(HTMLElement);
    await screen.findByText("Q4 Highlights");
    fireEvent.click(screen.getByRole("button", { name: "Open preview" }));
    expect(peekOpen).toHaveBeenCalledWith({ element: pptModel });

    // 3. Modern .pptx attachments (Git Sync default ConvertDocumentsOnly / AttachmentPage) convert via DocsService.
    cleanup();
    convertPptxBlobToDoc.mockClear();
    const pptxModel = createOfficeAttachmentModel({
      id: "att-pptx-1",
      name: "Roadmap.pptx",
      type: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
      sourceId: "blob-pptx-1",
    });
    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <AttachmentViewer model={pptxModel} />
      </FrameworkRoot>,
    );
    expect(
      screen.getByTestId("office-attachment-format-badge").textContent,
    ).toBe("PPTX");
    fireEvent.click(screen.getByTestId("office-attachment-edit-as-page"));
    await waitFor(() => expect(convertPptxBlobToDoc).toHaveBeenCalledTimes(1));
    expect(convertPptxBlobToDoc).toHaveBeenCalledWith({
      blobKey: "blob-pptx-1",
      filename: "Roadmap.pptx",
      origin: "/doc-1",
    });
  });

  test("e-mail attachments render header card, privacy notice, body, attachments, and convert CTA in Peek and embedded views", async () => {
    const emailPreview = {
      subject: "Q1 Freigabe",
      format: "eml",
      from: [{ name: "Jürgen Müller", address: "juergen@example.de" }],
      to: [{ name: "Team", address: "team@example.de" }],
      cc: [{ address: "audit@example.de" }],
      date: "2027-01-04T08:30:00Z",
      blocks: [
        {
          kind: "paragraph",
          text: [{ text: "Bitte den Prüfbericht freigeben." }],
        },
      ],
      attachments: [
        {
          filename: "bericht.pdf",
          mime: "application/pdf",
          size: 4096,
        },
      ],
      remoteImagesBlocked: true,
      remoteImagesBlockedCount: 1,
      warnings: [],
      truncated: false,
    };
    const fetchMock = vi.fn().mockImplementation(() =>
      Promise.resolve(
        new Response(JSON.stringify(emailPreview), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      ),
    );
    const importEmailFromBlob = vi.fn().mockResolvedValue({
      status: "complete",
      workspaceId: "ws-1",
      id: "email-page-1",
      title: "Q1 Freigabe",
      warnings: [],
      attachmentsImported: 1,
      attachmentsSkipped: 0,
      skippedAttachments: [],
      remoteImagesBlocked: true,
      remoteImagesBlockedCount: 1,
      ready: true,
    });
    const peekOpen = vi.fn().mockResolvedValue(undefined);
    const peekClose = vi.fn();
    const provider = createOfficeFramework({
      fetchMock,
      importEmailFromBlob,
      peekOpen,
      peekClose,
    });
    const emlModel = createOfficeAttachmentModel({
      id: "att-eml-1",
      name: "freigabe.eml",
      type: "message/rfc822",
      sourceId: "blob-eml-1",
    });

    // 1. Peek view renders header metadata, privacy notice, body, attachments, and Convert CTA.
    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <AttachmentViewer model={emlModel} />
      </FrameworkRoot>,
    );
    expect(
      screen.getByTestId("office-attachment-format-badge").textContent,
    ).toBe("EML");
    await screen.findByTestId("email-preview-content");
    expect(screen.getByText("Q1 Freigabe")).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByText("Jürgen Müller <juergen@example.de>"),
    ).toBeInstanceOf(HTMLElement);
    expect(screen.getByText(/2027/)).toBeInstanceOf(HTMLElement);
    expect(
      screen.getByTestId("email-preview-remote-images-blocked"),
    ).toBeInstanceOf(HTMLElement);
    expect(screen.getByText("Bitte den Prüfbericht freigeben.")).toBeInstanceOf(
      HTMLElement,
    );
    expect(screen.getByText("bericht.pdf")).toBeInstanceOf(HTMLElement);

    fireEvent.click(screen.getByTestId("office-attachment-edit-as-page"));
    await waitFor(() => expect(importEmailFromBlob).toHaveBeenCalledTimes(1));
    expect(importEmailFromBlob).toHaveBeenCalledWith({
      blobKey: "blob-eml-1",
      filename: "freigabe.eml",
    });
    expect(peekClose).toHaveBeenCalledTimes(1);

    // 2. Embedded block dispatches to EmailAttachmentEmbedded with Peek + Convert actions.
    cleanup();
    importEmailFromBlob.mockClear();
    peekClose.mockClear();
    renderWithProvider(
      <FrameworkRoot framework={provider as never}>
        <AttachmentEmbedPreview model={emlModel} />
      </FrameworkRoot>,
    );
    expect(screen.getByTestId("email-attachment-embedded")).toBeInstanceOf(
      HTMLElement,
    );
    await screen.findByTestId("email-preview-content");
    expect(screen.queryByTestId("email-preview-format-badge")).toBeNull();
    fireEvent.click(screen.getByTestId("email-embedded-open-peek"));
    expect(peekOpen).toHaveBeenCalledWith({ element: emlModel });
    fireEvent.click(screen.getByTestId("email-embedded-convert-to-page"));
    await waitFor(() => expect(importEmailFromBlob).toHaveBeenCalledTimes(1));
    expect(peekClose).toHaveBeenCalledTimes(1);
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/workspaces/ws-1/docs/email-preview",
      expect.objectContaining({ method: "POST" }),
    );
  });
});
