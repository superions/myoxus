// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import {
  FetchService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import type {
  WordDocImportDiagnostics,
  WordDocMarkupViewMode,
  WordDocProtectedFlags,
} from "@myoxus/core/modules/word-doc/api";
import {
  runPublicWordDocPdfExport,
  WordDocExportError,
  WordDocSaveError,
} from "@myoxus/core/modules/word-doc/export";
import {
  createAuthenticatedWordDocPreviewTransport,
  type WordDocPageMetrics,
  WordDocPreviewError,
  type WordDocPreviewMeta,
  type WordDocPreviewTransport,
} from "@myoxus/core/modules/word-doc/preview-transport";
import { useI18n } from "@myoxus/i18n";
import {
  ChevronLeftIcon,
  ChevronRightIcon,
  ExportToPdfIcon,
  MinusIcon,
  PlusIcon,
  SidebarIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Box,
  Button,
  Checkbox,
  Divider,
  EmptyState,
  Group,
  IconButton,
  Input,
  Loading,
  MyoxusText,
  notify,
  Scrollable,
  Select,
  SettingsNotice,
  Skeleton,
  Stack,
  SurfaceListItem,
  useResponsiveElementSize,
} from "@myoxus/ui-facade";
import {
  type MutableRefObject,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

const PT_TO_CSS_RATIO = 96 / 72;
const ZOOM_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;
const THUMBNAIL_DPI = 72;
const MAX_CONCURRENT_PAGE_FETCHES = 2;
const MAX_BUSY_RETRIES = 2;

interface QueuedPageJob {
  readonly cacheKey: string;
  readonly priority: number;
  readonly generation: number;
  readonly run: () => Promise<void>;
}

type ZoomSelection = "fit-width" | "0.5" | "0.75" | "1" | "1.25" | "1.5" | "2";
type PreviewErrorKind = "offline" | "busy" | "load";
type PageErrorKind = "busy" | "render";

export interface WordDocPrintViewerProps {
  readonly workspaceId: string;
  readonly docId: string;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly onToggleShowComments?: (next: boolean) => void;
  readonly revisionKey?: string | number;
  /**
   * Optional anonymous Public Share transport targeting
   * `/public/{ws}/{doc}/{word-meta,word-pages/{i},export/pdf}`.
   * When set, `WordDocPrintViewer` invokes zero `WorkspaceScope` services,
   * forces `showComments` OFF, hides the comments toggle, and exposes only
   * PDF download (never `.docx`).
   */
  readonly publicTransport?: WordDocPreviewTransport;
  readonly protectedFlags?: WordDocProtectedFlags | null;
  readonly importDiagnostics?: WordDocImportDiagnostics | null;
  readonly onMetaLoaded?: (meta: WordDocPreviewMeta) => void;
  readonly onActivePageChange?: (pageIndex: number) => void;
  readonly scrollToPageRef?: MutableRefObject<
    ((pageIndex: number) => void) | null
  >;
  readonly onDownloadPdf?: () => void;
  /** Optional monotonic numeric zoom command driven by the View ribbon. */
  readonly controlledZoomRequest?: {
    readonly scale: number;
    readonly seq: number;
  } | null;
  readonly onZoomSelectionChange?: (selection: number | "fit-width") => void;
  readonly compact?: boolean;
}

function bucketDpi(scale: number): number {
  const dpr =
    typeof window !== "undefined" && Number.isFinite(window.devicePixelRatio)
      ? Math.min(2, Math.max(1, window.devicePixelRatio))
      : 1;
  const target = 96 * scale * dpr;
  if (target <= 108) return 96;
  if (target <= 160) return 144;
  if (target <= 216) return 192;
  return 240;
}

function computePageScale(
  page: WordDocPageMetrics,
  zoom: ZoomSelection,
  viewportWidth: number,
): number {
  if (zoom !== "fit-width") {
    const parsed = Number(zoom);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
  }
  const totalPt = Math.max(1, page.widthPt + page.markupWidthPt);
  const naturalCssWidth = totalPt * PT_TO_CSS_RATIO;
  if (!Number.isFinite(viewportWidth) || viewportWidth <= 0) {
    return 1;
  }
  // Reserve comfortable horizontal breathing room (equivalent to 3rem at default root size).
  const available = Math.max(naturalCssWidth * 0.35, viewportWidth - 48);
  return Math.min(2.2, Math.max(0.35, available / naturalCssWidth));
}

function formatProtectionReasons(
  flags: WordDocProtectedFlags | null | undefined,
  t: ReturnType<typeof useI18n>,
): string | null {
  if (!flags?.isProtected) return null;
  const reasons: string[] = [];
  if (flags.signed) {
    reasons.push(t["com.myoxus.word-doc.print.protected-signed"]());
  }
  if (flags.writeProtected) {
    reasons.push(t["com.myoxus.word-doc.print.protected-write"]());
  }
  if (flags.editRestriction) {
    reasons.push(t["com.myoxus.word-doc.print.protected-edit"]());
  }
  if (flags.protectFormatting) {
    reasons.push(t["com.myoxus.word-doc.print.protected-formatting"]());
  }
  if (reasons.length === 0) {
    reasons.push(t["com.myoxus.sidebar.document-versions.meta.protected"]());
  }
  return reasons.join(", ");
}

interface PageSurfaceProps {
  readonly page: WordDocPageMetrics;
  readonly scale: number;
  readonly url: string | undefined;
  readonly loading: boolean;
  readonly errorKind: PageErrorKind | null;
  readonly pageCount: number;
  readonly onRetry: (pageIndex: number) => void;
  readonly registerNode: (
    pageIndex: number,
    node: HTMLDivElement | null,
  ) => void;
}

function WordDocPageSurface({
  page,
  scale,
  url,
  loading,
  errorKind,
  pageCount,
  onRetry,
  registerNode,
}: PageSurfaceProps) {
  const t = useI18n();
  const handleNodeRef = useCallback(
    (node: HTMLDivElement | null) => registerNode(page.pageIndex, node),
    [page.pageIndex, registerNode],
  );
  const totalWidthPt = page.widthPt + page.markupWidthPt;
  const widthCss = `${(totalWidthPt * scale).toFixed(2)}pt`;
  const heightCss = `${(page.heightPt * scale).toFixed(2)}pt`;
  const pageLabel = t["com.myoxus.word-doc.print.page-of"]({
    page: String(page.pageNumber),
    total: String(pageCount),
  });
  const errorMessage =
    errorKind === "busy"
      ? t["com.myoxus.word-doc.print.busy-error"]()
      : errorKind === "render"
        ? t["com.myoxus.pdf.page.render.error"]()
        : null;

  return (
    <Box
      ref={handleNodeRef}
      data-myoxus-ui-role="word-doc-print-page"
      data-page-index={page.pageIndex}
      data-page-number={page.pageNumber}
      style={{
        width: widthCss,
        height: heightCss,
        flexShrink: 0,
        position: "relative",
        background: url
          ? "var(--myoxus-pure-white)"
          : "var(--myoxus-background-primary-color)",
        boxShadow: "var(--mantine-shadow-md)",
        borderStyle: "solid",
        borderWidth: "thin",
        borderColor: "var(--myoxus-border-color)",
        overflow: "hidden",
      }}
    >
      {url ? (
        <img
          src={url}
          alt={pageLabel}
          draggable={false}
          style={{
            display: "block",
            width: "100%",
            height: "100%",
            objectFit: "contain",
          }}
        />
      ) : errorMessage ? (
        <Stack
          align="center"
          justify="center"
          h="100%"
          p="md"
          gap="sm"
          bg="var(--myoxus-background-primary-color)"
        >
          <SettingsNotice tone="error">{errorMessage}</SettingsNotice>
          <Button
            size="sm"
            variant="secondary"
            onClick={() => onRetry(page.pageIndex)}
          >
            {t["Retry"]()}
          </Button>
        </Stack>
      ) : (
        <Box
          w="100%"
          h="100%"
          p="md"
          aria-busy={loading}
          aria-label={pageLabel}
        >
          <Skeleton h="100%" w="100%" />
        </Box>
      )}
    </Box>
  );
}

/**
 * Reusable paginated WordCraft Print Preview viewer.
 *
 * Works in both authenticated workspace routes (via reactive
 * `WorkspaceServerService.server$` or `FetchService`) and anonymous Public
 * Share routes (`publicTransport` with zero mandatory `WorkspaceScope`
 * services). Zooms using physical CSS `pt` dimensions — never `transform: scale`.
 */
export function WordDocPrintViewer({
  workspaceId,
  docId,
  markupMode = "no_markup",
  showComments,
  onToggleShowComments,
  revisionKey,
  publicTransport,
  protectedFlags,
  importDiagnostics,
  onMetaLoaded,
  onActivePageChange,
  scrollToPageRef,
  onDownloadPdf,
  controlledZoomRequest,
  onZoomSelectionChange,
  compact = false,
}: WordDocPrintViewerProps) {
  const t = useI18n();
  const online = useSystemOnline();
  const workspaceServerService = useServiceOptional(WorkspaceServerService);
  const workspaceServer = useLiveData(workspaceServerService?.server$ ?? null);
  const directFetch = useServiceOptional(FetchService);
  const authFetch = useMemo(() => {
    if (publicTransport) return null;
    if (workspaceServer) return workspaceServer.scope.get(FetchService);
    // When `WorkspaceServerService` is present, wait for its bound server rather
    // than falling back to a potentially different global server in Electron.
    if (workspaceServerService) return null;
    return directFetch ?? null;
  }, [directFetch, publicTransport, workspaceServer, workspaceServerService]);

  const transport = useMemo<WordDocPreviewTransport | null>(() => {
    if (publicTransport) return publicTransport;
    if (!authFetch || !workspaceId || !docId) return null;
    return createAuthenticatedWordDocPreviewTransport(
      authFetch,
      workspaceId,
      docId,
    );
  }, [authFetch, docId, publicTransport, workspaceId]);

  const isPublic = Boolean(publicTransport?.isPublic || publicTransport);
  const [internalShowComments, setInternalShowComments] = useState(false);
  const effectiveShowComments = isPublic
    ? false
    : (showComments ?? internalShowComments);
  const effectiveMarkupMode: WordDocMarkupViewMode = isPublic
    ? "no_markup"
    : markupMode;

  const [zoom, setZoom] = useState<ZoomSelection>("fit-width");
  const [thumbnailsOpen, setThumbnailsOpen] = useState(!compact);
  const [activePageIndex, setActivePageIndex] = useState(0);
  const [pageInputValue, setPageInputValue] = useState("1");
  const [retryCounter, setRetryCounter] = useState(0);
  const [pdfBusy, setPdfBusy] = useState(false);
  const [fitWidthReady, setFitWidthReady] = useState(
    () => typeof ResizeObserver === "undefined",
  );

  // Tag loaded metadata with its owning render identity so downstream effects
  // never observe stale `meta` across docId/mode/revision transitions.
  const [metaState, setMetaState] = useState<{
    readonly identity: string;
    readonly data: WordDocPreviewMeta;
  } | null>(null);
  const [metaLoading, setMetaLoading] = useState(true);
  const [metaErrorKind, setMetaErrorKind] = useState<PreviewErrorKind | null>(
    null,
  );

  const [pageUrls, setPageUrls] = useState<Readonly<Record<number, string>>>(
    {},
  );
  const [pageErrors, setPageErrors] = useState<
    Readonly<Record<number, PageErrorKind>>
  >({});
  const [loadingPages, setLoadingPages] = useState<ReadonlySet<number>>(
    () => new Set(),
  );
  const [thumbUrls, setThumbUrls] = useState<Readonly<Record<number, string>>>(
    {},
  );
  const [visiblePages, setVisiblePages] = useState<ReadonlySet<number>>(
    () => new Set([0]),
  );

  const { ref: viewportMeasureRef, width: viewportWidth } =
    useResponsiveElementSize<HTMLDivElement>();
  const viewportNodeRef = useRef<HTMLDivElement | null>(null);
  const pageNodesRef = useRef<Map<number, HTMLDivElement>>(new Map());
  const objectUrlsRef = useRef<Map<string, string>>(new Map());
  const inFlightPagesRef = useRef<Set<string>>(new Set());
  const inFlightThumbsRef = useRef<Set<string>>(new Set());
  const queuedJobsRef = useRef<QueuedPageJob[]>([]);
  const activeFetchCountRef = useRef(0);
  const queueGenerationRef = useRef(0);
  const retryTimersRef = useRef<Set<number>>(new Set());
  const pageAbortRef = useRef<AbortController | null>(null);
  const activePageIndexRef = useRef(0);
  const onlineRef = useRef(online);
  onlineRef.current = online;
  const prevOnlineRef = useRef(online);
  const compactRef = useRef(compact);
  compactRef.current = compact;
  const initializedThumbDocRef = useRef<string | null>(null);
  const onMetaLoadedRef = useRef(onMetaLoaded);
  onMetaLoadedRef.current = onMetaLoaded;
  const onActivePageChangeRef = useRef(onActivePageChange);
  onActivePageChangeRef.current = onActivePageChange;

  const docIdentity = `${workspaceId}:${docId}`;
  const renderIdentity = `${docIdentity}:${effectiveMarkupMode}:${effectiveShowComments ? "1" : "0"}:${String(revisionKey ?? "")}:${retryCounter}`;
  const activeMeta =
    metaState?.identity === renderIdentity ? metaState.data : null;

  const setViewportRef = useCallback(
    (node: HTMLDivElement | null) => {
      viewportNodeRef.current = node;
      viewportMeasureRef(node);
    },
    [viewportMeasureRef],
  );

  const revokeAllObjectUrls = useCallback(() => {
    for (const url of objectUrlsRef.current.values()) {
      URL.revokeObjectURL(url);
    }
    objectUrlsRef.current.clear();
  }, []);

  const clearRetryTimers = useCallback(() => {
    for (const timer of retryTimersRef.current) {
      window.clearTimeout(timer);
    }
    retryTimersRef.current.clear();
  }, []);

  const drainFetchQueue = useCallback(() => {
    const gen = queueGenerationRef.current;
    while (
      activeFetchCountRef.current < MAX_CONCURRENT_PAGE_FETCHES &&
      queuedJobsRef.current.length > 0
    ) {
      let bestIdx = 0;
      for (let i = 1; i < queuedJobsRef.current.length; i += 1) {
        if (
          queuedJobsRef.current[i]!.priority <
          queuedJobsRef.current[bestIdx]!.priority
        ) {
          bestIdx = i;
        }
      }
      const [job] = queuedJobsRef.current.splice(bestIdx, 1);
      if (!job || job.generation !== gen) continue;
      activeFetchCountRef.current += 1;
      void job.run().finally(() => {
        if (queueGenerationRef.current === gen) {
          activeFetchCountRef.current = Math.max(
            0,
            activeFetchCountRef.current - 1,
          );
          drainFetchQueue();
        }
      });
    }
  }, []);

  useEffect(
    () => () => {
      queueGenerationRef.current += 1;
      queuedJobsRef.current = [];
      clearRetryTimers();
      revokeAllObjectUrls();
    },
    [clearRetryTimers, revokeAllObjectUrls],
  );

  // Allow ResizeObserver one brief tick to report the true viewport width in
  // fit-width mode before triggering initial page PNG fetches (avoids a double
  // fetch at scale=1 followed immediately by the measured scale).
  useEffect(() => {
    if (viewportWidth > 0) {
      setFitWidthReady(true);
      return;
    }
    if (zoom !== "fit-width" || !activeMeta) return;
    const timer = window.setTimeout(() => setFitWidthReady(true), 120);
    return () => window.clearTimeout(timer);
  }, [activeMeta, viewportWidth, zoom]);

  // Auto-retry once when connectivity recovers from an offline error state,
  // without wiping cached pages when going offline.
  useEffect(() => {
    const wasOnline = prevOnlineRef.current;
    prevOnlineRef.current = online;
    if (!wasOnline && online && metaErrorKind !== null) {
      setRetryCounter((count) => count + 1);
    }
  }, [metaErrorKind, online]);

  // Sync external numeric zoom requests from the View ribbon into Print Preview.
  useEffect(() => {
    if (!controlledZoomRequest) return;
    const { scale } = controlledZoomRequest;
    if (!Number.isFinite(scale)) return;
    const matched = ZOOM_STEPS.find((step) => Math.abs(step - scale) < 0.01);
    if (matched !== undefined) {
      setZoom(String(matched) as ZoomSelection);
    }
  }, [controlledZoomRequest]);

  // Reset per-document thumbnail preference only when switching documents.
  useEffect(() => {
    initializedThumbDocRef.current = null;
    setThumbnailsOpen(!compactRef.current);
  }, [docIdentity]);

  // Fetch preview metadata whenever document identity, markup/comment options,
  // revision, transport, or explicit retry changes.
  useEffect(() => {
    pageAbortRef.current?.abort();
    const controller = new AbortController();
    pageAbortRef.current = controller;
    queueGenerationRef.current += 1;
    queuedJobsRef.current = [];
    activeFetchCountRef.current = 0;
    clearRetryTimers();
    inFlightPagesRef.current.clear();
    inFlightThumbsRef.current.clear();
    revokeAllObjectUrls();
    setMetaState(null);
    setPageUrls({});
    setPageErrors({});
    setLoadingPages(new Set());
    setThumbUrls({});
    setVisiblePages(new Set([0]));
    activePageIndexRef.current = 0;
    setActivePageIndex(0);
    setPageInputValue("1");

    if (!transport) {
      // Wait quietly while `WorkspaceServerService.server$` binds on cold load.
      if (workspaceServerService && !publicTransport && onlineRef.current) {
        setMetaLoading(true);
        setMetaErrorKind(null);
      } else {
        setMetaLoading(false);
        setMetaErrorKind(onlineRef.current ? "load" : "offline");
      }
      return () => {
        controller.abort();
      };
    }

    setMetaLoading(true);
    setMetaErrorKind(null);
    let cancelled = false;

    void transport
      .fetchMeta({
        markupMode: effectiveMarkupMode,
        showComments: effectiveShowComments,
        signal: controller.signal,
      })
      .then((loaded) => {
        if (cancelled) return;
        setMetaState({ identity: renderIdentity, data: loaded });
        setMetaLoading(false);
        setMetaErrorKind(null);
        if (initializedThumbDocRef.current !== docIdentity) {
          initializedThumbDocRef.current = docIdentity;
          if (!compactRef.current) {
            setThumbnailsOpen(loaded.pageCount > 1);
          }
        }
        onMetaLoadedRef.current?.(loaded);
      })
      .catch((error: unknown) => {
        if (cancelled || controller.signal.aborted) return;
        setMetaState(null);
        setMetaLoading(false);
        if (!onlineRef.current) {
          setMetaErrorKind("offline");
        } else if (
          error instanceof WordDocPreviewError &&
          (error.status === 429 || error.status === 504)
        ) {
          setMetaErrorKind("busy");
        } else {
          setMetaErrorKind("load");
        }
      });

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [
    clearRetryTimers,
    docIdentity,
    effectiveMarkupMode,
    effectiveShowComments,
    publicTransport,
    renderIdentity,
    revokeAllObjectUrls,
    transport,
    workspaceServerService,
  ]);

  const firstPage = activeMeta?.pages[0];
  const primaryDpi = useMemo(() => {
    if (!firstPage) return 144;
    const scale = computePageScale(firstPage, zoom, viewportWidth);
    return bucketDpi(scale);
  }, [firstPage, viewportWidth, zoom]);

  const primaryDpiRef = useRef(primaryDpi);
  primaryDpiRef.current = primaryDpi;

  const loadSinglePage = useCallback(
    (pageIndex: number, dpi: number, isThumb: boolean) => {
      if (!transport || !activeMeta) return;
      const controller = pageAbortRef.current;
      if (!controller || controller.signal.aborted) return;
      const cacheKey = `${renderIdentity}:${activeMeta.revisionKey}:${isThumb ? "t" : "p"}:${pageIndex}:${dpi}`;
      const existing = objectUrlsRef.current.get(cacheKey);
      if (existing) {
        if (isThumb) {
          setThumbUrls((prev) =>
            prev[pageIndex] === existing
              ? prev
              : { ...prev, [pageIndex]: existing },
          );
        } else if (dpi === primaryDpiRef.current) {
          setPageUrls((prev) =>
            prev[pageIndex] === existing
              ? prev
              : { ...prev, [pageIndex]: existing },
          );
          setPageErrors((prev) => {
            if (!(pageIndex in prev)) return prev;
            const next = { ...prev };
            delete next[pageIndex];
            return next;
          });
        }
        return;
      }

      const inFlight = isThumb
        ? inFlightThumbsRef.current
        : inFlightPagesRef.current;
      if (inFlight.has(cacheKey)) return;
      inFlight.add(cacheKey);

      if (!isThumb && dpi === primaryDpiRef.current) {
        setLoadingPages((prev) => {
          if (prev.has(pageIndex)) return prev;
          const next = new Set(prev);
          next.add(pageIndex);
          return next;
        });
        setPageErrors((prev) => {
          if (!(pageIndex in prev)) return prev;
          const next = { ...prev };
          delete next[pageIndex];
          return next;
        });
      }

      const generation = queueGenerationRef.current;
      const priority = isThumb
        ? 2
        : pageIndex === activePageIndexRef.current
          ? 0
          : 1;

      const enqueueAttempt = (attempt: number) => {
        queuedJobsRef.current.push({
          cacheKey,
          priority,
          generation,
          run: async () => {
            if (
              controller.signal.aborted ||
              queueGenerationRef.current !== generation ||
              (!isThumb && dpi !== primaryDpiRef.current)
            ) {
              inFlight.delete(cacheKey);
              return;
            }
            let scheduledRetry = false;
            try {
              const rendered = await transport.fetchPagePng({
                pageIndex,
                markupMode: effectiveMarkupMode,
                showComments: effectiveShowComments,
                dpi,
                signal: controller.signal,
              });
              if (
                controller.signal.aborted ||
                queueGenerationRef.current !== generation
              ) {
                return;
              }
              const url = URL.createObjectURL(rendered.blob);
              const prev = objectUrlsRef.current.get(cacheKey);
              if (prev) URL.revokeObjectURL(prev);
              objectUrlsRef.current.set(cacheKey, url);
              if (isThumb) {
                setThumbUrls((state) => ({ ...state, [pageIndex]: url }));
              } else if (dpi === primaryDpiRef.current) {
                setPageUrls((state) => ({ ...state, [pageIndex]: url }));
              }
            } catch (error: unknown) {
              if (
                controller.signal.aborted ||
                queueGenerationRef.current !== generation
              ) {
                return;
              }
              const isBusy =
                error instanceof WordDocPreviewError && error.status === 429;
              if (isBusy && attempt < MAX_BUSY_RETRIES) {
                scheduledRetry = true;
                const delayMs = 350 * (attempt + 1);
                const timer = window.setTimeout(() => {
                  retryTimersRef.current.delete(timer);
                  if (
                    controller.signal.aborted ||
                    queueGenerationRef.current !== generation
                  ) {
                    inFlight.delete(cacheKey);
                    return;
                  }
                  enqueueAttempt(attempt + 1);
                }, delayMs);
                retryTimersRef.current.add(timer);
                return;
              }
              if (isThumb || dpi !== primaryDpiRef.current) return;
              const kind: PageErrorKind = isBusy ? "busy" : "render";
              setPageErrors((state) => ({ ...state, [pageIndex]: kind }));
            } finally {
              if (!scheduledRetry) {
                inFlight.delete(cacheKey);
                if (
                  !isThumb &&
                  !controller.signal.aborted &&
                  queueGenerationRef.current === generation &&
                  dpi === primaryDpiRef.current
                ) {
                  setLoadingPages((prev) => {
                    if (!prev.has(pageIndex)) return prev;
                    const next = new Set(prev);
                    next.delete(pageIndex);
                    return next;
                  });
                }
              }
            }
          },
        });
        drainFetchQueue();
      };

      enqueueAttempt(0);
    },
    [
      activeMeta,
      drainFetchQueue,
      effectiveMarkupMode,
      effectiveShowComments,
      renderIdentity,
      transport,
    ],
  );

  // Two dedicated IntersectionObservers:
  // 1) Prefetch observer (`rootMargin: "80% 0%"`) shrinks and grows `visiblePages`
  //    purely so zooming never triggers a full-document 429 burst.
  // 2) Active-page observer (`rootMargin: "0%"`) tracks the actual most-visible
  //    page inside the viewport without 80%-margin ratio ties.
  useEffect(() => {
    if (!activeMeta || activeMeta.pages.length === 0) return;
    const root = viewportNodeRef.current;
    if (typeof IntersectionObserver === "undefined" || !root) {
      setVisiblePages(new Set(activeMeta.pages.map((p) => p.pageIndex)));
      return;
    }

    const prefetchObserver = new IntersectionObserver(
      (entries) => {
        setVisiblePages((prev) => {
          let changed = false;
          const next = new Set(prev);
          for (const entry of entries) {
            const raw = (entry.target as HTMLElement).dataset.pageIndex;
            const idx = raw !== undefined ? Number(raw) : NaN;
            if (!Number.isSafeInteger(idx)) continue;
            if (entry.isIntersecting) {
              if (!next.has(idx)) {
                next.add(idx);
                changed = true;
              }
            } else if (next.has(idx)) {
              next.delete(idx);
              changed = true;
            }
          }
          return changed ? next : prev;
        });
      },
      {
        root,
        rootMargin: "80% 0%",
        threshold: [0.01],
      },
    );

    const activeRatios = new Map<number, number>();
    const activeObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const raw = (entry.target as HTMLElement).dataset.pageIndex;
          const idx = raw !== undefined ? Number(raw) : NaN;
          if (!Number.isSafeInteger(idx)) continue;
          if (entry.isIntersecting && entry.intersectionRatio > 0) {
            activeRatios.set(idx, entry.intersectionRatio);
          } else {
            activeRatios.delete(idx);
          }
        }

        let bestIdx: number | null = null;
        let bestRatio = 0;
        for (const [idx, ratio] of activeRatios.entries()) {
          if (ratio > bestRatio) {
            bestRatio = ratio;
            bestIdx = idx;
          }
        }
        if (bestIdx !== null && bestIdx !== activePageIndexRef.current) {
          activePageIndexRef.current = bestIdx;
          setActivePageIndex(bestIdx);
          setPageInputValue(String(bestIdx + 1));
          onActivePageChangeRef.current?.(bestIdx);
        }
      },
      {
        root,
        rootMargin: "0%",
        threshold: [0.05, 0.25, 0.5, 0.75, 0.95],
      },
    );

    for (const page of activeMeta.pages) {
      const node = pageNodesRef.current.get(page.pageIndex);
      if (node) {
        prefetchObserver.observe(node);
        activeObserver.observe(node);
      }
    }
    return () => {
      prefetchObserver.disconnect();
      activeObserver.disconnect();
    };
  }, [activeMeta]);

  // Fetch visible pages plus immediate neighbors at bucketed DPI once fit-width
  // has measured its viewport.
  useEffect(() => {
    if (!activeMeta || activeMeta.pages.length === 0) return;
    if (zoom === "fit-width" && !fitWidthReady && viewportWidth <= 0) return;
    const targets = new Set<number>([activePageIndexRef.current]);
    if (visiblePages.size === 0) {
      targets.add(0);
    }
    for (const idx of visiblePages) {
      if (idx < 0 || idx >= activeMeta.pages.length) continue;
      targets.add(idx);
      if (idx > 0) targets.add(idx - 1);
      if (idx + 1 < activeMeta.pages.length) targets.add(idx + 1);
    }
    for (const idx of targets) {
      loadSinglePage(idx, primaryDpi, false);
    }
  }, [
    activeMeta,
    fitWidthReady,
    loadSinglePage,
    primaryDpi,
    viewportWidth,
    visiblePages,
    zoom,
  ]);

  // Fetch thumbnails lazily for pages near the active window when rail is open.
  useEffect(() => {
    if (!activeMeta || !thumbnailsOpen || activeMeta.pages.length === 0) return;
    const start = Math.max(0, activePageIndex - 6);
    const end = Math.min(activeMeta.pages.length - 1, activePageIndex + 10);
    for (let idx = start; idx <= end; idx += 1) {
      loadSinglePage(idx, THUMBNAIL_DPI, true);
    }
  }, [activeMeta, activePageIndex, loadSinglePage, thumbnailsOpen]);

  const registerPageNode = useCallback(
    (pageIndex: number, node: HTMLDivElement | null) => {
      if (node) {
        pageNodesRef.current.set(pageIndex, node);
      } else {
        pageNodesRef.current.delete(pageIndex);
      }
    },
    [],
  );

  const scrollToPage = useCallback(
    (targetIndex: number) => {
      if (!activeMeta || activeMeta.pages.length === 0) return;
      const clamped = Math.max(
        0,
        Math.min(activeMeta.pages.length - 1, Math.floor(targetIndex)),
      );
      activePageIndexRef.current = clamped;
      setActivePageIndex(clamped);
      setPageInputValue(String(clamped + 1));
      onActivePageChangeRef.current?.(clamped);
      setVisiblePages((prev) => {
        if (prev.has(clamped)) return prev;
        const next = new Set(prev);
        next.add(clamped);
        return next;
      });
      const node = pageNodesRef.current.get(clamped);
      node?.scrollIntoView({ behavior: "smooth", block: "start" });
    },
    [activeMeta],
  );

  useEffect(() => {
    if (!scrollToPageRef) return;
    scrollToPageRef.current = scrollToPage;
    return () => {
      if (scrollToPageRef.current === scrollToPage) {
        scrollToPageRef.current = null;
      }
    };
  }, [scrollToPage, scrollToPageRef]);

  const stepZoom = useCallback(
    (direction: -1 | 1) => {
      const currentScale =
        zoom === "fit-width" && firstPage
          ? computePageScale(firstPage, "fit-width", viewportWidth)
          : Number(zoom) || 1;
      if (direction > 0) {
        const next =
          ZOOM_STEPS.find((step) => step > currentScale + 0.04) ??
          ZOOM_STEPS[ZOOM_STEPS.length - 1];
        setZoom(String(next) as ZoomSelection);
        onZoomSelectionChange?.(next);
      } else {
        const lower =
          [...ZOOM_STEPS]
            .reverse()
            .find((step) => step < currentScale - 0.04) ?? ZOOM_STEPS[0];
        setZoom(String(lower) as ZoomSelection);
        onZoomSelectionChange?.(lower);
      }
    },
    [firstPage, onZoomSelectionChange, viewportWidth, zoom],
  );

  const commitPageInput = useCallback(
    (raw: string) => {
      if (!activeMeta || activeMeta.pageCount <= 0) return;
      const parsed = Number.parseInt(raw.trim(), 10);
      if (!Number.isFinite(parsed)) {
        setPageInputValue(String(activePageIndexRef.current + 1));
        return;
      }
      scrollToPage(parsed - 1);
    },
    [activeMeta, scrollToPage],
  );

  const handleCommentsToggle = useCallback(
    (checked: boolean) => {
      if (isPublic) return;
      if (onToggleShowComments) {
        onToggleShowComments(checked);
      } else {
        setInternalShowComments(checked);
      }
    },
    [isPublic, onToggleShowComments],
  );

  const handlePublicPdfDownload = useCallback(async () => {
    if (onDownloadPdf) {
      onDownloadPdf();
      return;
    }
    if (!publicTransport || pdfBusy) return;
    setPdfBusy(true);
    try {
      const result = await runPublicWordDocPdfExport(
        publicTransport,
        activeMeta?.title,
      );
      if (result.outcome !== "cancelled") {
        notify.success({
          title: t["com.myoxus.export.pdf.success"](),
          message: result.filename,
        });
      }
    } catch (error) {
      const status =
        error instanceof WordDocExportError ||
        error instanceof WordDocPreviewError
          ? error.status
          : undefined;
      const message =
        error instanceof WordDocSaveError
          ? t["com.myoxus.export.word.save-failed"]()
          : status === 403
            ? t["com.myoxus.export.pdf.error.permission"]()
            : status === 429 || status === 504
              ? t["com.myoxus.word-doc.print.busy-error"]()
              : t["com.myoxus.export.pdf.error.generic"]();
      notify.error({
        title: t["com.myoxus.export.pdf.error.generic"](),
        message,
      });
    } finally {
      setPdfBusy(false);
    }
  }, [activeMeta?.title, onDownloadPdf, pdfBusy, publicTransport, t]);

  const zoomOptions = useMemo(
    () => [
      { value: "fit-width", label: t["com.myoxus.word-doc.print.fit-width"]() },
      { value: "0.5", label: "50%" },
      { value: "0.75", label: "75%" },
      { value: "1", label: "100%" },
      { value: "1.25", label: "125%" },
      { value: "1.5", label: "150%" },
      { value: "2", label: "200%" },
    ],
    [t],
  );

  const metaErrorMessage =
    metaErrorKind === "offline"
      ? t["com.myoxus.word-doc.print.offline-notice"]()
      : metaErrorKind === "busy"
        ? t["com.myoxus.word-doc.print.busy-error"]()
        : metaErrorKind === "load"
          ? t["com.myoxus.word-doc.print.load-error"]()
          : null;

  const protectionReasons = formatProtectionReasons(protectedFlags, t);
  const pageCount = activeMeta?.pageCount ?? 0;

  return (
    <Stack
      gap={0}
      flex="1 1 0"
      h="100%"
      mih={0}
      miw={0}
      bg="var(--myoxus-background-secondary-color)"
      data-myoxus-ui-role="word-doc-print-viewer"
      data-testid="word-doc-print-viewer"
    >
      <Group
        align="center"
        justify="space-between"
        gap="sm"
        px="sm"
        py="xs"
        wrap="wrap"
        bg="var(--myoxus-background-primary-color)"
        data-myoxus-ui-role="word-doc-print-toolbar"
      >
        <Group align="center" gap="xs" wrap="nowrap">
          <IconButton
            variant={thumbnailsOpen ? "secondary" : "plain"}
            aria-label={t["com.myoxus.word-doc.print.thumbnails"]()}
            aria-pressed={thumbnailsOpen}
            tooltip={t["com.myoxus.word-doc.print.thumbnails"]()}
            disabled={pageCount === 0}
            data-testid="word-doc-thumbnails-toggle"
            onClick={() => setThumbnailsOpen((open) => !open)}
          >
            <SidebarIcon />
          </IconButton>
          <IconButton
            variant="plain"
            aria-label={t["common.previous-page"]()}
            tooltip={t["common.previous-page"]()}
            disabled={pageCount <= 1 || activePageIndex <= 0}
            data-testid="word-doc-prev-page"
            onClick={() => scrollToPage(activePageIndex - 1)}
          >
            <ChevronLeftIcon />
          </IconButton>
          <Group align="center" gap="2xs" wrap="nowrap">
            <Input
              aria-label={t["com.myoxus.word-doc.print.jump-to-page"]()}
              data-testid="word-doc-page-jump"
              disabled={pageCount === 0}
              value={pageInputValue}
              w="3.75rem"
              inputMode="numeric"
              onChange={(value) => setPageInputValue(value)}
              onEnter={(value) => commitPageInput(value)}
              onBlur={(event) => commitPageInput(event.currentTarget.value)}
            />
            <MyoxusText
              tone="secondary"
              typographySlot="body-small"
              data-testid="word-doc-page-count"
            >
              / {pageCount}
            </MyoxusText>
          </Group>
          <IconButton
            variant="plain"
            aria-label={t["common.next-page"]()}
            tooltip={t["common.next-page"]()}
            disabled={pageCount <= 1 || activePageIndex >= pageCount - 1}
            data-testid="word-doc-next-page"
            onClick={() => scrollToPage(activePageIndex + 1)}
          >
            <ChevronRightIcon />
          </IconButton>
        </Group>

        <Group align="center" gap="xs" wrap="nowrap">
          <IconButton
            variant="plain"
            aria-label={t["Zoom out"]()}
            tooltip={t["Zoom out"]()}
            disabled={pageCount === 0}
            data-testid="word-doc-zoom-out"
            onClick={() => stepZoom(-1)}
          >
            <MinusIcon />
          </IconButton>
          <Box w="8.5rem">
            <Select
              aria-label={t["com.myoxus.word-doc.print.zoom-label"]()}
              data-testid="word-doc-zoom-select"
              data={zoomOptions}
              disabled={pageCount === 0}
              value={zoom}
              allowDeselect={false}
              onChange={(next) => {
                if (!next) return;
                setZoom(next as ZoomSelection);
                if (next === "fit-width") {
                  onZoomSelectionChange?.("fit-width");
                } else {
                  const parsed = Number(next);
                  if (Number.isFinite(parsed) && parsed > 0) {
                    onZoomSelectionChange?.(parsed);
                  }
                }
              }}
            />
          </Box>
          <IconButton
            variant="plain"
            aria-label={t["Zoom in"]()}
            tooltip={t["Zoom in"]()}
            disabled={pageCount === 0}
            data-testid="word-doc-zoom-in"
            onClick={() => stepZoom(1)}
          >
            <PlusIcon />
          </IconButton>
        </Group>

        <Group align="center" gap="sm" wrap="nowrap">
          {!compact && !isPublic ? (
            <Checkbox
              checked={effectiveShowComments}
              data-testid="word-doc-show-comments-toggle"
              label={t["com.myoxus.word-doc.print.show-comments"]()}
              onChange={(event) =>
                handleCommentsToggle(event.currentTarget.checked)
              }
            />
          ) : null}
          {isPublic || onDownloadPdf ? (
            <Button
              size="sm"
              variant="secondary"
              disabled={pdfBusy || !online || !activeMeta}
              aria-busy={pdfBusy}
              prefix={<ExportToPdfIcon />}
              data-testid="word-doc-public-pdf-download"
              onClick={() => void handlePublicPdfDownload()}
            >
              {t["com.myoxus.word-doc.download.pdf"]()}
            </Button>
          ) : null}
        </Group>
      </Group>

      <Divider />

      {!online ||
      protectionReasons ||
      importDiagnostics?.convertedFromFormat ? (
        <Stack gap="xs" p="xs" bg="var(--myoxus-background-primary-color)">
          {!online ? (
            <SettingsNotice
              tone="warning"
              data-testid="word-doc-offline-notice"
            >
              {t["com.myoxus.word-doc.print.offline-notice"]()}
            </SettingsNotice>
          ) : null}
          {protectionReasons ? (
            <SettingsNotice
              tone="info"
              data-testid="word-doc-protection-notice"
            >
              {t["com.myoxus.word-doc.print.protected-notice"]({
                reasons: protectionReasons,
              })}
            </SettingsNotice>
          ) : null}
          {importDiagnostics?.convertedFromFormat ? (
            <SettingsNotice tone="info">
              {t["com.myoxus.word-doc.print.diagnostics-converted"]({
                format: importDiagnostics.convertedFromFormat.toUpperCase(),
              })}
            </SettingsNotice>
          ) : null}
        </Stack>
      ) : null}

      {metaLoading ? (
        <Stack
          flex="1 1 0"
          mih={0}
          align="center"
          justify="center"
          p="lg"
          data-testid="word-doc-print-loading"
        >
          <Loading />
        </Stack>
      ) : metaErrorMessage ? (
        <Stack
          flex="1 1 0"
          mih={0}
          align="center"
          justify="center"
          p="lg"
          gap="sm"
          data-testid="word-doc-print-error"
        >
          <SettingsNotice tone="error">{metaErrorMessage}</SettingsNotice>
          <Button
            variant="secondary"
            onClick={() => setRetryCounter((count) => count + 1)}
          >
            {t["Retry"]()}
          </Button>
        </Stack>
      ) : !activeMeta || activeMeta.pages.length === 0 ? (
        <Stack flex="1 1 0" mih={0} align="center" justify="center" p="lg">
          <EmptyState title={t["com.myoxus.word-doc.print.empty"]()} />
        </Stack>
      ) : (
        <Group
          align="stretch"
          gap={0}
          flex="1 1 0"
          mih={0}
          miw={0}
          wrap="nowrap"
        >
          {thumbnailsOpen ? (
            <>
              <Box
                w="10.5rem"
                mih={0}
                flex="0 0 auto"
                bg="var(--myoxus-background-primary-color)"
                data-myoxus-ui-role="word-doc-thumbnail-rail"
                data-testid="word-doc-thumbnail-rail"
              >
                <Scrollable.Root h="100%">
                  <Scrollable.Viewport fill scrollbars="y">
                    <Stack gap="sm" p="sm">
                      {activeMeta.pages.map((page) => {
                        const selected = page.pageIndex === activePageIndex;
                        const thumbUrl = thumbUrls[page.pageIndex];
                        const pageLabel = t[
                          "com.myoxus.word-doc.print.page-of"
                        ]({
                          page: String(page.pageNumber),
                          total: String(pageCount),
                        });
                        return (
                          <SurfaceListItem
                            key={page.pageIndex}
                            component="button"
                            appearance="card"
                            density="compact"
                            layout="column"
                            alignItems="center"
                            fullWidth
                            interactive
                            selected={selected}
                            aria-label={pageLabel}
                            aria-current={selected ? "page" : undefined}
                            data-testid={`word-doc-thumbnail-${page.pageIndex}`}
                            onClick={() => scrollToPage(page.pageIndex)}
                          >
                            <Stack gap="2xs" align="center" w="100%">
                              <Box
                                w="100%"
                                bg={
                                  thumbUrl
                                    ? "var(--myoxus-pure-white)"
                                    : "var(--myoxus-background-primary-color)"
                                }
                                style={{
                                  aspectRatio: `${page.widthPt + page.markupWidthPt} / ${page.heightPt}`,
                                  overflow: "hidden",
                                  borderRadius: "var(--mantine-radius-xs)",
                                  borderStyle: "solid",
                                  borderWidth: "thin",
                                  borderColor: "var(--myoxus-border-color)",
                                }}
                              >
                                {thumbUrl ? (
                                  <img
                                    src={thumbUrl}
                                    alt=""
                                    draggable={false}
                                    style={{
                                      display: "block",
                                      width: "100%",
                                      height: "100%",
                                      objectFit: "contain",
                                    }}
                                  />
                                ) : (
                                  <Skeleton w="100%" h="100%" />
                                )}
                              </Box>
                              <MyoxusText
                                tone={selected ? "primary" : "secondary"}
                                typographySlot="body-small"
                              >
                                {page.pageNumber}
                              </MyoxusText>
                            </Stack>
                          </SurfaceListItem>
                        );
                      })}
                    </Stack>
                  </Scrollable.Viewport>
                  <Scrollable.Scrollbar />
                </Scrollable.Root>
              </Box>
              <Divider orientation="vertical" />
            </>
          ) : null}

          <Box flex="1 1 0" mih={0} miw={0} h="100%">
            <Scrollable.Root h="100%">
              <Scrollable.Viewport
                fill
                scrollbars="xy"
                ref={setViewportRef}
                data-myoxus-ui-role="word-doc-print-viewport"
              >
                <Stack
                  align="center"
                  gap="lg"
                  p="lg"
                  pb={
                    isPublic && !BUILD_CONFIG.isElectron
                      ? "calc(var(--mantine-spacing-2xl) * 2)"
                      : "lg"
                  }
                  miw="fit-content"
                  w="100%"
                >
                  {activeMeta.pages.map((page) => {
                    const scale = computePageScale(page, zoom, viewportWidth);
                    return (
                      <WordDocPageSurface
                        key={`${renderIdentity}:${page.pageIndex}`}
                        page={page}
                        scale={scale}
                        url={pageUrls[page.pageIndex]}
                        loading={loadingPages.has(page.pageIndex)}
                        errorKind={pageErrors[page.pageIndex] ?? null}
                        pageCount={pageCount}
                        onRetry={(idx) =>
                          loadSinglePage(idx, primaryDpi, false)
                        }
                        registerNode={registerPageNode}
                      />
                    );
                  })}
                </Stack>
              </Scrollable.Viewport>
              <Scrollable.Scrollbar orientation="vertical" />
              <Scrollable.Scrollbar orientation="horizontal" />
            </Scrollable.Root>
          </Box>
        </Group>
      )}
    </Stack>
  );
}
