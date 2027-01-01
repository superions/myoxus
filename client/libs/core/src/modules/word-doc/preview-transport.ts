// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FetchService } from "../server";
import type { WordDocMarkupViewMode } from "./api";

export type WordDocOrientation = "portrait" | "landscape";

export interface WordDocPageMetrics {
  readonly pageIndex: number;
  readonly pageNumber: number;
  readonly widthPt: number;
  readonly heightPt: number;
  readonly markupWidthPt: number;
  readonly orientation: WordDocOrientation;
}

export interface WordDocOutlineTarget {
  readonly level: number;
  readonly title: string;
  readonly pageIndex: number;
  readonly pageNumber: number;
}

export interface WordDocPreviewMeta {
  readonly title: string;
  readonly pageCount: number;
  readonly pages: readonly WordDocPageMetrics[];
  readonly outline: readonly WordDocOutlineTarget[];
  readonly revisionKey: string;
  readonly markupMode: WordDocMarkupViewMode;
  readonly showComments: boolean;
}

export interface WordDocRenderedPage {
  readonly blob: Blob;
  readonly pageIndex: number;
  readonly revisionKey: string | null;
}

export interface WordDocPreviewMetaRequest {
  readonly markupMode: WordDocMarkupViewMode;
  readonly showComments: boolean;
  readonly signal?: AbortSignal;
}

export interface WordDocPreviewPageRequest {
  readonly pageIndex: number;
  readonly markupMode: WordDocMarkupViewMode;
  readonly showComments: boolean;
  readonly dpi?: number;
  readonly signal?: AbortSignal;
}

export interface WordDocPreviewPdfRequest {
  readonly markupMode: WordDocMarkupViewMode;
  readonly showComments: boolean;
  readonly signal?: AbortSignal;
}

/**
 * Transport boundary separating authenticated workspace previews from anonymous
 * Public Share previews so `WordDocPrintViewer` requires zero `WorkspaceScope`
 * services when rendering public documents.
 */
export interface WordDocPreviewTransport {
  readonly isPublic: boolean;
  fetchMeta(options: WordDocPreviewMetaRequest): Promise<WordDocPreviewMeta>;
  fetchPagePng(
    options: WordDocPreviewPageRequest,
  ): Promise<WordDocRenderedPage>;
  downloadPdf(
    options: WordDocPreviewPdfRequest,
  ): Promise<{ response: Response; blob: Blob }>;
}

export class WordDocPreviewError extends Error {
  constructor(
    readonly status: number,
    readonly code?: string,
    readonly missingRequiredMetadataFields?: readonly string[],
    message = "Word document preview request failed",
  ) {
    super(message);
    this.name = "WordDocPreviewError";
  }
}

const VALID_MARKUP_MODES = new Set<string>([
  "all_markup",
  "simple_markup",
  "no_markup",
  "original",
]);

async function parseErrorResponse(
  response: Response,
): Promise<WordDocPreviewError> {
  let code: string | undefined;
  let message = `Word document preview failed (${response.status})`;
  let missingFields: string[] | undefined;
  if (response.headers?.get("content-type")?.includes("application/json")) {
    try {
      const payload: unknown = await response.json();
      if (payload && typeof payload === "object") {
        const record = payload as Record<string, unknown>;
        if (typeof record.code === "string" && record.code) {
          code = record.code;
        }
        if (typeof record.message === "string" && record.message) {
          message = record.message;
        }
        if (Array.isArray(record.missingRequiredMetadataFields)) {
          missingFields = record.missingRequiredMetadataFields.filter(
            (field): field is string => typeof field === "string",
          );
        }
      }
    } catch {
      // Keep HTTP status when proxy or malformed response has no JSON body.
    }
  }
  return new WordDocPreviewError(response.status, code, missingFields, message);
}

function validatePreviewMeta(
  payload: unknown,
  options: { readonly isPublic: boolean },
): WordDocPreviewMeta {
  if (!payload || typeof payload !== "object") {
    throw new WordDocPreviewError(502, "invalid_preview_meta");
  }
  const raw = payload as Record<string, unknown>;
  if (
    typeof raw.title !== "string" ||
    typeof raw.pageCount !== "number" ||
    !Number.isSafeInteger(raw.pageCount) ||
    raw.pageCount < 0 ||
    !Array.isArray(raw.pages) ||
    !Array.isArray(raw.outline)
  ) {
    throw new WordDocPreviewError(502, "invalid_preview_meta");
  }

  let revisionKey = "";
  let showComments = false;
  let markupMode: WordDocMarkupViewMode = "no_markup";
  if (!options.isPublic) {
    if (
      typeof raw.revisionKey !== "string" ||
      typeof raw.showComments !== "boolean" ||
      typeof raw.markupMode !== "string" ||
      !VALID_MARKUP_MODES.has(raw.markupMode)
    ) {
      throw new WordDocPreviewError(502, "invalid_preview_meta");
    }
    revisionKey = raw.revisionKey;
    showComments = raw.showComments;
    markupMode = raw.markupMode as WordDocMarkupViewMode;
  } else {
    if (typeof raw.revisionKey === "string") {
      revisionKey = raw.revisionKey;
    }
    if (
      typeof raw.markupMode === "string" &&
      VALID_MARKUP_MODES.has(raw.markupMode)
    ) {
      markupMode = raw.markupMode as WordDocMarkupViewMode;
    }
  }

  const pages: WordDocPageMetrics[] = [];
  for (let index = 0; index < raw.pages.length; index += 1) {
    const item = raw.pages[index];
    if (!item || typeof item !== "object") {
      throw new WordDocPreviewError(502, "invalid_preview_meta");
    }
    const page = item as Record<string, unknown>;
    if (
      typeof page.widthPt !== "number" ||
      typeof page.heightPt !== "number" ||
      !Number.isFinite(page.widthPt) ||
      !Number.isFinite(page.heightPt) ||
      page.widthPt <= 0 ||
      page.heightPt <= 0
    ) {
      throw new WordDocPreviewError(502, "invalid_preview_meta");
    }
    const pageIndex =
      typeof page.pageIndex === "number" &&
      Number.isSafeInteger(page.pageIndex) &&
      page.pageIndex >= 0
        ? page.pageIndex
        : options.isPublic && page.pageIndex === undefined
          ? index
          : null;
    const pageNumber =
      typeof page.pageNumber === "number" &&
      Number.isSafeInteger(page.pageNumber) &&
      page.pageNumber >= 1
        ? page.pageNumber
        : options.isPublic && page.pageNumber === undefined
          ? index + 1
          : null;
    const markupWidthPt =
      typeof page.markupWidthPt === "number" &&
      Number.isFinite(page.markupWidthPt) &&
      page.markupWidthPt >= 0
        ? page.markupWidthPt
        : options.isPublic && page.markupWidthPt === undefined
          ? 0
          : null;
    const orientation: WordDocOrientation | null =
      page.orientation === "portrait" || page.orientation === "landscape"
        ? page.orientation
        : options.isPublic && page.orientation === undefined
          ? page.widthPt > page.heightPt
            ? "landscape"
            : "portrait"
          : null;
    if (
      pageIndex === null ||
      pageNumber === null ||
      markupWidthPt === null ||
      orientation === null
    ) {
      throw new WordDocPreviewError(502, "invalid_preview_meta");
    }
    pages.push({
      pageIndex,
      pageNumber,
      widthPt: page.widthPt,
      heightPt: page.heightPt,
      markupWidthPt,
      orientation,
    });
  }

  const outline: WordDocOutlineTarget[] = [];
  for (const item of raw.outline) {
    if (!item || typeof item !== "object") continue;
    const target = item as Record<string, unknown>;
    const pageIndex =
      typeof target.pageIndex === "number" &&
      Number.isSafeInteger(target.pageIndex) &&
      target.pageIndex >= 0
        ? target.pageIndex
        : null;
    const pageNumber =
      typeof target.pageNumber === "number" &&
      Number.isSafeInteger(target.pageNumber) &&
      target.pageNumber >= 1
        ? target.pageNumber
        : options.isPublic &&
            target.pageNumber === undefined &&
            pageIndex !== null
          ? pageIndex + 1
          : null;
    if (
      typeof target.level === "number" &&
      typeof target.title === "string" &&
      pageIndex !== null &&
      pageNumber !== null
    ) {
      outline.push({
        level: target.level,
        title: target.title,
        pageIndex,
        pageNumber,
      });
    }
  }

  return {
    title: raw.title,
    pageCount: raw.pageCount,
    pages,
    outline,
    revisionKey,
    markupMode,
    showComments,
  };
}

function assertPngResponse(response: Response, blob: Blob): void {
  const mime = (blob.type || response.headers.get("content-type") || "")
    .split(";", 1)[0]
    .trim()
    .toLowerCase();
  if (mime !== "image/png") {
    throw new WordDocPreviewError(502, "invalid_preview_image");
  }
}

function normalizeDpi(dpi: number | undefined): number | undefined {
  if (dpi === undefined) return undefined;
  if (!Number.isFinite(dpi)) return undefined;
  return Math.min(300, Math.max(36, Math.round(dpi)));
}

/**
 * Authenticated workspace preview transport targeting `WD-04b`'s
 * `/api/workspaces/{ws}/docs/{guid}/word-preview/*` and `export/word-pdf` routes.
 */
export function createAuthenticatedWordDocPreviewTransport(
  fetchService: Pick<FetchService, "fetch">,
  workspaceId: string,
  docId: string,
): WordDocPreviewTransport {
  const basePath = `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}`;

  return {
    isPublic: false,
    async fetchMeta({ markupMode, showComments, signal }) {
      const params = new URLSearchParams({
        markupMode,
        showComments: showComments ? "true" : "false",
      });
      const response = await fetchService.fetch(
        `${basePath}/word-preview/meta?${params.toString()}`,
        {
          method: "GET",
          credentials: "include",
          throwOnHttpError: false,
          timeout: 65_000,
          ...(signal ? { signal } : {}),
        },
      );
      if (!response.ok) {
        throw await parseErrorResponse(response);
      }
      const payload: unknown = await response.json().catch(() => null);
      return validatePreviewMeta(payload, { isPublic: false });
    },

    async fetchPagePng({ pageIndex, markupMode, showComments, dpi, signal }) {
      if (!Number.isSafeInteger(pageIndex) || pageIndex < 0) {
        throw new WordDocPreviewError(400, "invalid_page_index");
      }
      const params = new URLSearchParams({
        markupMode,
        showComments: showComments ? "true" : "false",
      });
      const clampedDpi = normalizeDpi(dpi);
      if (clampedDpi !== undefined) {
        params.set("dpi", String(clampedDpi));
      }
      const response = await fetchService.fetch(
        `${basePath}/word-preview/pages/${pageIndex}?${params.toString()}`,
        {
          method: "GET",
          credentials: "include",
          throwOnHttpError: false,
          timeout: 65_000,
          ...(signal ? { signal } : {}),
        },
      );
      if (!response.ok) {
        throw await parseErrorResponse(response);
      }
      const blob = await response.blob();
      assertPngResponse(response, blob);
      return {
        blob,
        pageIndex,
        revisionKey: response.headers.get("x-myoxus-word-preview-revision"),
      };
    },

    async downloadPdf({ markupMode, showComments, signal }) {
      const params = new URLSearchParams({
        markupMode,
        showComments: showComments ? "true" : "false",
      });
      const response = await fetchService.fetch(
        `${basePath}/export/word-pdf?${params.toString()}`,
        {
          method: "GET",
          credentials: "include",
          throwOnHttpError: false,
          timeout: 125_000,
          ...(signal ? { signal } : {}),
        },
      );
      if (!response.ok) {
        throw await parseErrorResponse(response);
      }
      return { response, blob: await response.blob() };
    },
  };
}

/**
 * Anonymous Public Share preview transport targeting `WD-04f`'s
 * `/public/{ws}/{doc}/{word-meta,word-pages/{i},export/pdf}` routes.
 *
 * Strictly exposes no `.docx` download, no comments, and no markup-mode override.
 */
export function createPublicWordDocPreviewTransport(
  workspaceId: string,
  docId: string,
  options?: {
    readonly baseUrl?: string;
    readonly fetchImpl?: Pick<FetchService, "fetch">["fetch"] | typeof fetch;
  },
): WordDocPreviewTransport {
  const origin = options?.baseUrl ? options.baseUrl.replace(/\/+$/, "") : "";
  const basePath = `${origin}/public/${encodeURIComponent(workspaceId)}/${encodeURIComponent(docId)}`;
  const doFetch = (url: string, timeoutMs: number, signal?: AbortSignal) => {
    const boundedSignal = signal
      ? AbortSignal.any([signal, AbortSignal.timeout(timeoutMs)])
      : AbortSignal.timeout(timeoutMs);
    if (options?.fetchImpl) {
      const init: Parameters<FetchService["fetch"]>[1] = {
        method: "GET",
        credentials: "omit",
        throwOnHttpError: false,
        timeout: timeoutMs,
        signal: boundedSignal,
      };
      return (options.fetchImpl as FetchService["fetch"])(url, init);
    }
    return globalThis.fetch(url, {
      method: "GET",
      credentials: "omit",
      signal: boundedSignal,
    });
  };

  return {
    isPublic: true,
    async fetchMeta({ signal }) {
      const response = await doFetch(`${basePath}/word-meta`, 65_000, signal);
      if (!response.ok) {
        throw await parseErrorResponse(response);
      }
      const payload: unknown = await response.json().catch(() => null);
      return validatePreviewMeta(payload, { isPublic: true });
    },

    async fetchPagePng({ pageIndex, signal }) {
      if (!Number.isSafeInteger(pageIndex) || pageIndex < 0) {
        throw new WordDocPreviewError(400, "invalid_page_index");
      }
      const response = await doFetch(
        `${basePath}/word-pages/${pageIndex}`,
        65_000,
        signal,
      );
      if (!response.ok) {
        throw await parseErrorResponse(response);
      }
      const blob = await response.blob();
      assertPngResponse(response, blob);
      return {
        blob,
        pageIndex,
        revisionKey: response.headers.get("x-myoxus-word-preview-revision"),
      };
    },

    async downloadPdf({ signal }) {
      const response = await doFetch(`${basePath}/export/pdf`, 125_000, signal);
      if (!response.ok) {
        throw await parseErrorResponse(response);
      }
      return { response, blob: await response.blob() };
    },
  };
}
