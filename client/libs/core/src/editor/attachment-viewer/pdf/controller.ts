// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type PDF,
  type PDFRendererState,
  PDFService,
  PDFStatus,
} from "@myoxus/core/modules/pdf";
import { LiveData, useLiveData, useService } from "@myoxus/infra";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import { nanoid } from "nanoid";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { firstValueFrom } from "rxjs";

import type { PdfTextMatch } from "../contracts";

export const PDF_ZOOM_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3] as const;

/**
 * Builds an ordered list of text-item matches across all pages of a PDF
 * document, respecting case sensitivity.
 */
export function buildPdfMatchList(
  textStrings: ReadonlyMap<number, readonly string[]>,
  query: string,
  caseSensitive: boolean,
  pageCount: number,
): PdfTextMatch[] {
  if (!query) return [];
  const needle = caseSensitive ? query : query.toLowerCase();
  const matches: PdfTextMatch[] = [];

  for (let pageNum = 0; pageNum < pageCount; pageNum += 1) {
    const pageItems = textStrings.get(pageNum) ?? [];
    for (let itemIndex = 0; itemIndex < pageItems.length; itemIndex += 1) {
      const candidate = caseSensitive
        ? pageItems[itemIndex]
        : pageItems[itemIndex].toLowerCase();
      if (candidate.includes(needle)) {
        matches.push({ pageNum, itemIndex });
      }
    }
  }

  return matches;
}

/**
 * Wraps a match cursor around `[0, total - 1]` for cyclic next/previous find
 * navigation.
 */
export function wrapPdfMatchIndex(nextIndex: number, total: number): number {
  if (total <= 0) return 0;
  return ((nextIndex % total) + total) % total;
}

export interface PdfDocumentHandle {
  readonly pdf: PDF | null;
  readonly state: PDFRendererState;
  readonly reload: () => void;
}

/**
 * Acquires and retains a `PDF` entity for an attachment block's `sourceId`,
 * supporting deterministic reload recovery without leaking renderer references.
 */
export function usePdfDocument(
  model: AttachmentBlockModel,
  enabled = true,
): PdfDocumentHandle {
  const pdfService = useService(PDFService);
  const sourceId$ = useMemo(
    () => LiveData.fromSignal(model.props.sourceId$),
    [model],
  );
  const blobId = useLiveData(sourceId$);
  const [reloadToken, setReloadToken] = useState<string>(() => nanoid());
  const [pdf, setPdf] = useState<PDF | null>(null);

  useEffect(() => {
    if (!enabled || !blobId) {
      setPdf(null);
      return;
    }
    const { pdf: acquired, release } = pdfService.get(blobId);
    setPdf(acquired);
    return () => {
      release();
      setPdf(null);
    };
  }, [blobId, enabled, pdfService, reloadToken]);

  const liveState = useLiveData(pdf ? pdf.state$ : null);
  const state: PDFRendererState = liveState ?? {
    status: enabled ? PDFStatus.Opening : PDFStatus.IDLE,
  };

  const reload = useCallback(() => {
    setReloadToken(nanoid());
  }, []);

  return { pdf, state, reload };
}

export interface PdfZoomController {
  readonly zoom: number | null;
  readonly label: string;
  readonly isFit: boolean;
  readonly canZoomIn: boolean;
  readonly canZoomOut: boolean;
  readonly zoomIn: () => void;
  readonly zoomOut: () => void;
  readonly resetZoom: () => void;
}

/**
 * Manages stepped PDF zoom levels with `"Fit"` (`zoom === null`) as the default
 * viewport-fitted baseline.
 */
export function usePdfZoomState(): PdfZoomController {
  const [zoom, setZoom] = useState<number | null>(null);

  const effectiveZoom = zoom ?? 1;

  const zoomIn = useCallback(() => {
    setZoom((current) => {
      const base = current ?? 1;
      const nextStep = PDF_ZOOM_STEPS.find((step) => step > base + 0.001);
      return nextStep ?? PDF_ZOOM_STEPS[PDF_ZOOM_STEPS.length - 1];
    });
  }, []);

  const zoomOut = useCallback(() => {
    setZoom((current) => {
      const base = current ?? 1;
      const smallerSteps = PDF_ZOOM_STEPS.filter((step) => step < base - 0.001);
      if (smallerSteps.length === 0) {
        return PDF_ZOOM_STEPS[0];
      }
      const nextStep = smallerSteps[smallerSteps.length - 1];
      return nextStep === 1 ? null : nextStep;
    });
  }, []);

  const resetZoom = useCallback(() => {
    setZoom(null);
  }, []);

  const label = zoom === null ? "Fit" : `${Math.round(zoom * 100)}%`;

  return {
    zoom,
    label,
    isFit: zoom === null,
    canZoomIn: effectiveZoom < PDF_ZOOM_STEPS[PDF_ZOOM_STEPS.length - 1],
    canZoomOut: effectiveZoom > PDF_ZOOM_STEPS[0],
    zoomIn,
    zoomOut,
    resetZoom,
  };
}

export interface PdfFindController {
  readonly isOpen: boolean;
  readonly isIndexing: boolean;
  readonly query: string;
  readonly caseSensitive: boolean;
  readonly matches: readonly PdfTextMatch[];
  readonly activeIndex: number;
  readonly activeMatch: PdfTextMatch | null;
  readonly open: () => void;
  readonly close: () => void;
  readonly setQuery: (next: string) => void;
  readonly toggleCaseSensitive: () => void;
  readonly nextMatch: () => PdfTextMatch | null;
  readonly previousMatch: () => PdfTextMatch | null;
}

/**
 * Lazily extracts per-page text strings from the active `PDFRenderer` and
 * coordinates match indexing, auto-scrolling to the first match, and cyclic
 * navigation.
 */
export function usePdfFindState(
  pdf: PDF,
  pageCount: number,
  onNavigateToPage: (pageNum: number) => void,
): PdfFindController {
  const [isOpen, setIsOpen] = useState(false);
  const [isIndexing, setIsIndexing] = useState(false);
  const [query, setQueryState] = useState("");
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const [textIndex, setTextIndex] = useState<Map<number, string[]>>(
    () => new Map(),
  );
  const indexedPdfIdRef = useRef<string | null>(null);

  useEffect(() => {
    if (!isOpen || pageCount <= 0) {
      setIsIndexing(false);
      return;
    }
    if (indexedPdfIdRef.current === pdf.id && textIndex.size >= pageCount) {
      setIsIndexing(false);
      return;
    }

    let cancelled = false;
    indexedPdfIdRef.current = pdf.id;
    setIsIndexing(true);

    void (async () => {
      const nextMap = new Map<number, string[]>();
      for (let pageNum = 0; pageNum < pageCount; pageNum += 1) {
        if (cancelled) return;
        try {
          const strings = await firstValueFrom(
            pdf.renderer.ob$("getTextStrings", { pageNum }),
          );
          nextMap.set(pageNum, Array.isArray(strings) ? [...strings] : []);
        } catch {
          nextMap.set(pageNum, []);
        }
      }
      if (!cancelled) {
        setTextIndex(nextMap);
        setIsIndexing(false);
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [isOpen, pageCount, pdf, textIndex.size]);

  const matches = useMemo(
    () => buildPdfMatchList(textIndex, query, caseSensitive, pageCount),
    [caseSensitive, pageCount, query, textIndex],
  );

  useEffect(() => {
    setActiveIndex(0);
    if (query && matches.length > 0) {
      onNavigateToPage(matches[0].pageNum);
    }
  }, [caseSensitive, matches, onNavigateToPage, query]);

  const clampedIndex =
    matches.length > 0 ? Math.min(activeIndex, matches.length - 1) : 0;
  const activeMatch = matches[clampedIndex] ?? null;

  const open = useCallback(() => {
    setIsOpen(true);
  }, []);

  const close = useCallback(() => {
    setIsOpen(false);
    setQueryState("");
    setCaseSensitive(false);
    setActiveIndex(0);
  }, []);

  const setQuery = useCallback((next: string) => {
    setQueryState(next);
  }, []);

  const toggleCaseSensitive = useCallback(() => {
    setCaseSensitive((prev) => !prev);
  }, []);

  const jumpBy = useCallback(
    (delta: number): PdfTextMatch | null => {
      if (matches.length === 0) return null;
      const next = wrapPdfMatchIndex(clampedIndex + delta, matches.length);
      setActiveIndex(next);
      const target = matches[next];
      if (target) {
        onNavigateToPage(target.pageNum);
      }
      return target ?? null;
    },
    [clampedIndex, matches, onNavigateToPage],
  );

  const nextMatch = useCallback(() => jumpBy(1), [jumpBy]);
  const previousMatch = useCallback(() => jumpBy(-1), [jumpBy]);

  return {
    isOpen,
    isIndexing,
    query,
    caseSensitive,
    matches,
    activeIndex: clampedIndex,
    activeMatch,
    open,
    close,
    setQuery,
    toggleCaseSensitive,
    nextMatch,
    previousMatch,
  };
}
