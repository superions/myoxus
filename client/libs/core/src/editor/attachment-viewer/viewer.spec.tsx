// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { PDFService, PDFStatus } from "@myoxus/core/modules/pdf";
import { FrameworkRoot, LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { signal } from "@preact/signals-core";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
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

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    ({
      "com.myoxus.attachment.download": () => "Herunterladen",
      "com.myoxus.common.open-menu": () => "Menü öffnen",
      "com.myoxus.attachment.preview.error.title": () => "Preview failed",
    }) as any,
}));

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

import { classifyAttachment } from "./attachment-actions";
import {
  PDFViewerEmbedded,
  PDFViewerInner,
  resolvePdfDevicePixelRatio,
} from "./pdf/viewer";
import { AttachmentWorkbenchHeader, Titlebar } from "./shell";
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
    expect(screen.getByRole("button", { name: "Herunterladen" })).toBeTruthy();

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
    expect(screen.getByText("handbook.pdf")).toBeTruthy();

    // Trigger IntersectionObserver entry -> debounced acquire fires (~377ms).
    act(() => {
      for (const cb of mocks.intersectionCallbacks) {
        cb({ isIntersecting: true } as IntersectionObserverEntry);
      }
    });

    await waitFor(() => expect(getPdf).toHaveBeenCalledWith("blob-pdf-1"), {
      timeout: 2000,
    });
    expect(screen.getByRole("button", { name: "Prev" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Next" })).toBeTruthy();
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
      expect(screen.getByTestId("host-shell")).toBeTruthy();
      expect(screen.getByTestId("attachment-viewer-error")).toBeTruthy();
      expect(screen.getByText("Corrupted attachment payload")).toBeTruthy();
    } finally {
      consoleErrorSpy.mockRestore();
    }
  });
});
