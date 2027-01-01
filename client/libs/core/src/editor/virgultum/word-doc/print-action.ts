// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { WordDocMarkupViewMode } from "@myoxus/core/modules/word-doc/api";
import {
  type WordDocPageMetrics,
  WordDocPreviewError,
  type WordDocPreviewTransport,
} from "@myoxus/core/modules/word-doc/preview-transport";

export const WORD_DOC_PRINT_CONTAINER_CLASS = "word-doc-print-pages";
export const WORD_DOC_PRINTING_ATTR = "data-word-doc-printing";
export const DEFAULT_WORD_PRINT_DPI = 192;

const MAX_CONCURRENT_PRINT_FETCHES = 2;
const MAX_PRINT_BUSY_RETRIES = 2;
const AFTERPRINT_FALLBACK_TIMEOUT_MS = 120_000;

export interface PrintWordDocumentOptions {
  readonly transport: WordDocPreviewTransport;
  readonly markupMode: WordDocMarkupViewMode;
  readonly showComments: boolean;
  readonly dpi?: number;
  readonly beforeFetch?: (signal?: AbortSignal) => Promise<void>;
  readonly signal?: AbortSignal;
  /** Injectable print trigger for unit/headless testing (defaults to `window.print`). */
  readonly printFn?: () => void;
}

export interface PrintWordDocumentResult {
  readonly printed: boolean;
  readonly pageCount: number;
  readonly reason?: "empty" | "aborted" | "busy";
}

interface MountedPrintArtifacts {
  readonly container: HTMLDivElement;
  readonly objectUrls: readonly string[];
  armPostPrintFallback: () => void;
  cleanup: () => void;
}

let activeCleanup: (() => void) | null = null;
let printInFlight = false;

/** Clean up any active print-only DOM container and revoke all blob URLs. */
export function cleanupWordDocPrintContainer(): void {
  const fn = activeCleanup;
  activeCleanup = null;
  fn?.();
}

function isAbortError(error: unknown): boolean {
  return (
    (error instanceof DOMException && error.name === "AbortError") ||
    (error instanceof Error && error.name === "AbortError")
  );
}

async function waitForImageDecode(
  img: HTMLImageElement,
  signal?: AbortSignal,
): Promise<void> {
  if (signal?.aborted) {
    throw new DOMException("Aborted", "AbortError");
  }
  if (!img.complete) {
    await new Promise<void>((resolve, reject) => {
      const cleanup = () => {
        img.removeEventListener("load", onLoad);
        img.removeEventListener("error", onError);
        signal?.removeEventListener("abort", onAbort);
      };
      const onLoad = () => {
        cleanup();
        resolve();
      };
      const onError = () => {
        cleanup();
        reject(new Error("Failed to load rendered print page image"));
      };
      const onAbort = () => {
        cleanup();
        reject(new DOMException("Aborted", "AbortError"));
      };
      img.addEventListener("load", onLoad, { once: true });
      img.addEventListener("error", onError, { once: true });
      signal?.addEventListener("abort", onAbort, { once: true });
    });
  }
  if (signal?.aborted) {
    throw new DOMException("Aborted", "AbortError");
  }
  if (typeof img.decode === "function") {
    try {
      await img.decode();
    } catch {
      if (signal?.aborted) {
        throw new DOMException("Aborted", "AbortError");
      }
      // Some environments reject `decode()` on already-painted blob PNGs;
      // verify natural dimensions before proceeding.
      if (img.naturalWidth === 0) {
        throw new Error("Rendered print page image failed to decode");
      }
    }
  }
}

async function abortableDelay(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) {
    throw new DOMException("Aborted", "AbortError");
  }
  await new Promise<void>((resolve, reject) => {
    const onAbort = () => {
      clearTimeout(timer);
      reject(new DOMException("Aborted", "AbortError"));
    };
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

async function runWithAbortRace<T>(
  task: Promise<T>,
  signal?: AbortSignal,
): Promise<T> {
  if (!signal) return task;
  if (signal.aborted) {
    throw new DOMException("Aborted", "AbortError");
  }
  return await new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(new DOMException("Aborted", "AbortError"));
    signal.addEventListener("abort", onAbort, { once: true });
    void task.then(
      (value) => {
        signal.removeEventListener("abort", onAbort);
        resolve(value);
      },
      (error) => {
        signal.removeEventListener("abort", onAbort);
        reject(error);
      },
    );
  });
}

async function fetchSinglePrintPageWithRetry(
  transport: WordDocPreviewTransport,
  pageIndex: number,
  markupMode: WordDocMarkupViewMode,
  showComments: boolean,
  dpi: number,
  signal: AbortSignal,
): Promise<Blob> {
  for (let attempt = 0; attempt <= MAX_PRINT_BUSY_RETRIES; attempt += 1) {
    if (signal.aborted) {
      throw new DOMException("Aborted", "AbortError");
    }
    try {
      const rendered = await transport.fetchPagePng({
        pageIndex,
        markupMode,
        showComments,
        dpi,
        signal,
      });
      return rendered.blob;
    } catch (error) {
      const isBusy =
        error instanceof WordDocPreviewError && error.status === 429;
      if (!isBusy || attempt >= MAX_PRINT_BUSY_RETRIES || signal.aborted) {
        throw error;
      }
      await abortableDelay(350 * (attempt + 1), signal);
    }
  }
  throw new Error("Exhausted print page retries");
}

async function fetchAllPrintPageBlobs(
  transport: WordDocPreviewTransport,
  pages: readonly WordDocPageMetrics[],
  markupMode: WordDocMarkupViewMode,
  showComments: boolean,
  dpi: number,
  signal?: AbortSignal,
): Promise<Blob[]> {
  const childController = new AbortController();
  const onParentAbort = () => childController.abort();
  signal?.addEventListener("abort", onParentAbort, { once: true });
  if (signal?.aborted) {
    childController.abort();
  }

  const results: Array<Blob | undefined> = Array.from({
    length: pages.length,
  });
  let nextIndex = 0;

  const worker = async () => {
    while (nextIndex < pages.length) {
      if (childController.signal.aborted) {
        throw new DOMException("Aborted", "AbortError");
      }
      const idx = nextIndex;
      nextIndex += 1;
      const page = pages[idx]!;
      try {
        results[idx] = await fetchSinglePrintPageWithRetry(
          transport,
          page.pageIndex,
          markupMode,
          showComments,
          dpi,
          childController.signal,
        );
      } catch (error) {
        childController.abort();
        throw error;
      }
    }
  };

  try {
    const workers = Array.from(
      { length: Math.min(MAX_CONCURRENT_PRINT_FETCHES, pages.length) },
      () => worker(),
    );
    await Promise.all(workers);
    return results as Blob[];
  } finally {
    signal?.removeEventListener("abort", onParentAbort);
  }
}

function mountPrintPagesDom(
  pages: readonly WordDocPageMetrics[],
  blobs: readonly Blob[],
): {
  readonly artifacts: MountedPrintArtifacts;
  readonly images: readonly HTMLImageElement[];
} {
  const container = document.createElement("div");
  container.className = WORD_DOC_PRINT_CONTAINER_CLASS;
  container.setAttribute("data-testid", WORD_DOC_PRINT_CONTAINER_CLASS);
  container.setAttribute("aria-hidden", "true");

  const objectUrls: string[] = [];
  const images: HTMLImageElement[] = [];

  for (let i = 0; i < pages.length; i += 1) {
    const page = pages[i]!;
    const blob = blobs[i]!;
    const url = URL.createObjectURL(blob);
    objectUrls.push(url);

    const sheet = document.createElement("div");
    sheet.className = "word-doc-print-sheet";
    sheet.setAttribute("data-page-index", String(page.pageIndex));
    sheet.setAttribute(
      "data-orientation",
      page.orientation === "landscape" ? "landscape" : "portrait",
    );

    const img = document.createElement("img");
    img.className = "word-doc-print-page-img";
    img.alt = "";
    img.decoding = "sync";
    img.src = url;
    images.push(img);

    sheet.append(img);
    container.append(sheet);
  }

  let disposed = false;
  let fallbackTimer: ReturnType<typeof setTimeout> | null = null;
  const onAfterPrint = () => cleanup();

  const cleanup = () => {
    if (disposed) return;
    disposed = true;
    if (fallbackTimer !== null) {
      clearTimeout(fallbackTimer);
      fallbackTimer = null;
    }
    window.removeEventListener("afterprint", onAfterPrint);
    document.documentElement.removeAttribute(WORD_DOC_PRINTING_ATTR);
    container.remove();
    for (const url of objectUrls) {
      URL.revokeObjectURL(url);
    }
    if (activeCleanup === cleanup) {
      activeCleanup = null;
    }
  };

  const armPostPrintFallback = () => {
    if (disposed || fallbackTimer !== null) return;
    fallbackTimer = setTimeout(cleanup, AFTERPRINT_FALLBACK_TIMEOUT_MS);
  };

  document.body.append(container);
  document.documentElement.setAttribute(WORD_DOC_PRINTING_ATTR, "true");
  window.addEventListener("afterprint", onAfterPrint, { once: true });
  activeCleanup = cleanup;

  return {
    artifacts: { container, objectUrls, armPostPrintFallback, cleanup },
    images,
  };
}

/**
 * WordCraft Studio `Ctrl/Cmd+P` & View Ribbon Print action (`WD-12`).
 *
 * Fetches exact high-DPI `wordcraft-layout` PNG pages from
 * `/word-preview/pages/{pageIndex}` (honoring active `markupMode` and
 * `showComments`), mounts them inside a print-only DOM container
 * (`.word-doc-print-pages`, hidden on screen and revealed under `@media print`
 * + `@page`), awaits full image decode, and triggers `window.print()`.
 *
 * Uses strictly `blob:` `<img>` URLs with zero iframes, zero `<object>` embeds,
 * and zero new IPC — 100% compliant with Electron `INV-CSP-03` (`frame-src 'none'`,
 * `object-src 'none'`, `img-src 'self' data: blob: https:`).
 */
export async function printWordDocument({
  transport,
  markupMode,
  showComments,
  dpi = DEFAULT_WORD_PRINT_DPI,
  beforeFetch,
  signal,
  printFn,
}: PrintWordDocumentOptions): Promise<PrintWordDocumentResult> {
  if (typeof document === "undefined" || typeof window === "undefined") {
    return { printed: false, pageCount: 0, reason: "empty" };
  }
  if (printInFlight) {
    return { printed: false, pageCount: 0, reason: "busy" };
  }

  printInFlight = true;
  let mounted: MountedPrintArtifacts | null = null;

  try {
    if (signal?.aborted) {
      return { printed: false, pageCount: 0, reason: "aborted" };
    }

    cleanupWordDocPrintContainer();
    if (beforeFetch) {
      await runWithAbortRace(beforeFetch(signal), signal);
    }
    if (signal?.aborted) {
      return { printed: false, pageCount: 0, reason: "aborted" };
    }

    const meta = await transport.fetchMeta({
      markupMode,
      showComments,
      signal,
    });
    if (signal?.aborted) {
      return { printed: false, pageCount: 0, reason: "aborted" };
    }
    if (meta.pages.length === 0) {
      return { printed: false, pageCount: 0, reason: "empty" };
    }

    const blobs = await fetchAllPrintPageBlobs(
      transport,
      meta.pages,
      markupMode,
      showComments,
      dpi,
      signal,
    );
    if (signal?.aborted) {
      return { printed: false, pageCount: 0, reason: "aborted" };
    }

    const { artifacts, images } = mountPrintPagesDom(meta.pages, blobs);
    mounted = artifacts;

    await Promise.all(images.map((img) => waitForImageDecode(img, signal)));
    if (signal?.aborted) {
      mounted.cleanup();
      return { printed: false, pageCount: 0, reason: "aborted" };
    }

    // Wait one animation frame so layout paints the decoded `<img>` elements
    // before invoking the native print dialog.
    await new Promise<void>((resolve) => {
      if (typeof window.requestAnimationFrame === "function") {
        window.requestAnimationFrame(() => resolve());
      } else {
        resolve();
      }
    });
    if (signal?.aborted) {
      mounted.cleanup();
      return { printed: false, pageCount: 0, reason: "aborted" };
    }

    const trigger = printFn ?? (() => window.print());
    trigger();
    mounted.armPostPrintFallback();
    return { printed: true, pageCount: meta.pages.length };
  } catch (error) {
    mounted?.cleanup();
    if (isAbortError(error) || signal?.aborted) {
      return { printed: false, pageCount: 0, reason: "aborted" };
    }
    throw error;
  } finally {
    printInFlight = false;
  }
}
