// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import en from "../../../../../../i18n/src/resources/en.json";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  downloadResourceWithUrl,
  resourceUrlToBlob,
} from "../../../../utils/resource";
import {
  computeViewportFitScale,
  GenericImagePreviewModal,
  ImagePreviewPeekView,
} from "./lightbox";

vi.mock("@myoxus/i18n", async (importActual) => {
  const actual = await importActual<Record<string, unknown>>();
  const catalog = en as Record<string, string>;
  return {
    ...actual,
    useI18n: () =>
      new Proxy(
        {},
        {
          get: (_target, key: string) => () => catalog[key] ?? key,
        },
      ),
  };
});

vi.mock("../../../../utils/resource", () => ({
  downloadResourceWithUrl: vi.fn(),
  resourceUrlToBlob: vi.fn(),
}));

const imageUrl = "data:image/gif;base64,R0lGODlhAQABAAAAACwAAAAAAQABAAA=";

function renderImagePreviewModal() {
  const previous = vi.fn();
  const next = vi.fn();
  const onDelete = vi.fn();
  const onClose = vi.fn();

  render(
    <MyoxusUIProvider>
      <GenericImagePreviewModal
        total={3}
        image={{
          index: 1,
          url: imageUrl,
          caption: "Preview caption",
          previous,
          next,
          onDelete,
        }}
        onClose={onClose}
      />
    </MyoxusUIProvider>,
  );

  return { next, onClose, onDelete, previous };
}

describe("image preview facade lightbox", () => {
  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
    vi.unstubAllGlobals();
  });

  test("renders image chrome through shared facade roles", () => {
    renderImagePreviewModal();

    const modal = screen.getByTestId("image-preview-modal");
    expect(modal.getAttribute("data-myoxus-ui-role")).toBe("media-lightbox");
    expect(
      modal.querySelector('[data-myoxus-ui-role="media-lightbox-toolbar"]'),
    ).toBeTruthy();
    expect(
      modal.querySelector('[data-myoxus-ui-role="media-lightbox-toolbar"]')
        ?.className,
    ).toContain("mantine-Card-root");
    expect(
      modal.querySelector(
        '[data-myoxus-ui-role="media-lightbox-toolbar"] [data-myoxus-ui-role="toolbar-surface-content"]',
      ),
    ).toBeTruthy();
    expect(
      modal.querySelector('[data-myoxus-ui-role="media-lightbox-counter"]')
        ?.textContent,
    ).toBe("2/3");
    expect(
      modal
        .querySelector('[data-myoxus-ui-role="media-lightbox-zoom-area"]')
        ?.getAttribute("data-zoom-state"),
    ).toBe("fit");
    expect(screen.getByRole("img", { name: "Preview caption" })).toBeTruthy();
    expect(
      screen
        .getByTestId("reset-scale-button")
        .getAttribute("data-myoxus-ui-role"),
    ).toBe("media-lightbox-scale-button");
    expect(screen.getByTestId("image-caption-zoomedout").className).toContain(
      "mantine-Text-root",
    );
  });

  test("keeps toolbar actions wired after replacing local buttons", () => {
    const { next, onClose, onDelete, previous } = renderImagePreviewModal();

    fireEvent.click(screen.getByRole("button", { name: "Previous" }));
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    fireEvent.click(
      screen
        .getByTestId("image-preview-modal")
        .querySelector('[data-myoxus-ui-role="media-lightbox-dismiss-layer"]')!,
    );

    expect(previous).toHaveBeenCalledTimes(1);
    expect(next).toHaveBeenCalledTimes(1);
    expect(onDelete).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  test("keeps keyboard navigation and resource actions wired in the modal owner", async () => {
    vi.mocked(resourceUrlToBlob).mockResolvedValue(
      new Blob(["image"], { type: "image/png" }),
    );
    const clipboardWrite = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal(
      "ClipboardItem",
      class ClipboardItem {
        constructor(readonly items: Record<string, Blob>) {}
      },
    );
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { write: clipboardWrite },
    });

    const { next, previous } = renderImagePreviewModal();

    fireEvent.keyUp(document, { key: "ArrowLeft" });
    fireEvent.keyUp(document, { key: "ArrowRight" });
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    fireEvent.click(screen.getByRole("button", { name: "Copy to clipboard" }));
    fireEvent.copy(document.body);

    expect(previous).toHaveBeenCalledTimes(1);
    expect(next).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(downloadResourceWithUrl).toHaveBeenCalledWith(
        imageUrl,
        "Preview caption",
      ),
    );
    await waitFor(() => expect(clipboardWrite).toHaveBeenCalledTimes(2));
  });

  test("keeps zoom button state inside the component instead of browser setup", () => {
    renderImagePreviewModal();

    expect(screen.getByTestId("reset-scale-button").textContent).toBe("100%");

    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }));
    expect(screen.getByTestId("reset-scale-button").textContent).toBe("110%");

    fireEvent.click(screen.getByRole("button", { name: "Zoom out" }));
    expect(screen.getByTestId("reset-scale-button").textContent).toBe("100%");

    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }));
    fireEvent.click(screen.getByTestId("reset-scale-button"));
    expect(screen.getByTestId("reset-scale-button").textContent).toBe("100%");
  });

  test("cycles image rotation through 0, 90, 180, 270 and back to 0 degrees", () => {
    renderImagePreviewModal();

    const zoomArea = screen
      .getByTestId("image-preview-modal")
      .querySelector('[data-myoxus-ui-role="media-lightbox-zoom-area"]')!;
    const rotateButton = screen.getByTestId("rotate-image-button");

    expect(zoomArea.getAttribute("data-rotation-deg")).toBe("0");

    fireEvent.click(rotateButton);
    expect(zoomArea.getAttribute("data-rotation-deg")).toBe("90");

    fireEvent.click(rotateButton);
    expect(zoomArea.getAttribute("data-rotation-deg")).toBe("180");

    fireEvent.click(rotateButton);
    expect(zoomArea.getAttribute("data-rotation-deg")).toBe("270");

    fireEvent.click(rotateButton);
    expect(zoomArea.getAttribute("data-rotation-deg")).toBe("0");
  });

  test("resets scale button to 100% while fit-to-screen restores fitScale and swaps 90-degree fit dimensions", () => {
    const origWidth = window.innerWidth;
    const origHeight = window.innerHeight;
    Object.defineProperty(window, "innerWidth", {
      configurable: true,
      value: 1000,
    });
    Object.defineProperty(window, "innerHeight", {
      configurable: true,
      value: 1000,
    });

    try {
      // Wide 2000x500 image: at 0 deg fit = min(800/2000, 720/500) = 0.4;
      // at 90 deg swapped fit = min(800/500, 720/2000) = 0.36.
      expect(computeViewportFitScale(2000, 500, 0)).toBe(0.4);
      expect(computeViewportFitScale(2000, 500, 90)).toBe(0.36);
      expect(computeViewportFitScale(2000, 500, 270)).toBe(0.36);

      renderImagePreviewModal();
      const modal = screen.getByTestId("image-preview-modal");
      // No opaque light background on the lightbox root (uses dark modal backdrop).
      expect(modal.style.backgroundColor).toBe("");

      const img = screen.getByTestId("image-content") as HTMLImageElement;
      Object.defineProperty(img, "naturalWidth", {
        configurable: true,
        value: 2000,
      });
      Object.defineProperty(img, "naturalHeight", {
        configurable: true,
        value: 500,
      });
      fireEvent.load(img);
      expect(screen.getByTestId("reset-scale-button").textContent).toBe("40%");

      // Rotating 90 deg recomputes swapped fit scale (36%).
      fireEvent.click(screen.getByTestId("rotate-image-button"));
      expect(screen.getByTestId("reset-scale-button").textContent).toBe("36%");

      // Clicking reset-scale-button sets actual 100% (1.0), NOT fitScale.
      fireEvent.click(screen.getByTestId("reset-scale-button"));
      expect(screen.getByTestId("reset-scale-button").textContent).toBe("100%");

      // Mouse-wheel zoom in/out works.
      fireEvent.wheel(window, { deltaY: -120 });
      expect(screen.getByTestId("reset-scale-button").textContent).toBe("110%");

      // Dragging pans the zoomed image.
      fireEvent.mouseDown(img, { button: 0, clientX: 100, clientY: 100 });
      fireEvent.mouseMove(window, { clientX: 145, clientY: 120 });
      fireEvent.mouseUp(window);
      expect(img.style.transform).toContain("translate(45px, 20px)");

      // Fit-to-screen resets back to rotated fitScale (36%) and clears pan.
      fireEvent.click(screen.getByTestId("fit-to-screen-button"));
      expect(screen.getByTestId("reset-scale-button").textContent).toBe("36%");
      expect(img.style.transform).not.toContain("translate(");
    } finally {
      Object.defineProperty(window, "innerWidth", {
        configurable: true,
        value: origWidth,
      });
      Object.defineProperty(window, "innerHeight", {
        configurable: true,
        value: origHeight,
      });
    }
  });

  test("keeps close button visible in ImagePreviewPeekView during loading and error states", () => {
    const onClose = vi.fn();
    const pendingBlob = new Promise<Blob | null>(() => {});
    const fakeDoc = {
      readonly: false,
      slots: { blockUpdated: { subscribe: () => ({ unsubscribe: vi.fn() }) } },
      getBlocksByFlavour: () => [
        {
          model: {
            id: "img-1",
            props: { sourceId: "blob-1", caption: "Loading image" },
          },
        },
      ],
      blobSync: { get: vi.fn(() => pendingBlob) },
      deleteBlock: vi.fn(),
    } as unknown as Parameters<typeof ImagePreviewPeekView>[0]["doc"];

    render(
      <MyoxusUIProvider>
        <ImagePreviewPeekView doc={fakeDoc} blockId="img-1" onClose={onClose} />
      </MyoxusUIProvider>,
    );

    const closeBtn = screen.getByTestId("image-preview-close-button");
    expect(closeBtn).toBeTruthy();
    fireEvent.click(closeBtn);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
