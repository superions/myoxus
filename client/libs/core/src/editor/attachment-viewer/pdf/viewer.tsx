// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type PDF,
  type PDFMeta,
  type PDFPage,
  PDFStatus,
} from "@myoxus/core/modules/pdf";
import { cacheBitmap } from "@myoxus/core/modules/pdf/cache/bitmap-cache";
import type { PageSize } from "@myoxus/core/modules/pdf/renderer/types";
import {
  Item,
  List,
  ListPadding,
  ListWithSmallGap,
  LoadingSvg,
  PDFPageCanvas,
  PDFPageRenderer,
  type PDFVirtuosoContext,
  Scroller,
  ScrollSeekPlaceholder,
} from "@myoxus/core/modules/pdf/views";
import { stopPropagation } from "@myoxus/core/utils";
import {
  ArrowDownSmallIcon,
  ArrowUpSmallIcon,
  AttachmentIcon,
  CenterPeekIcon,
  CloseIcon,
  CollapseIcon,
  ExpandIcon,
  FileSearchIcon,
  InformationIcon,
  MinusIcon,
  PlusIcon,
} from "@myoxus/icons/react";
import { LiveData, useLiveData } from "@myoxus/infra";
import track from "@myoxus/track";
import {
  AttachmentViewerRoot,
  Button,
  IconButton,
  Menu,
  MenuPanel,
  observeIntersection,
  observeResize,
  PDF_PREVIEW_CLASS_NAMES,
  PdfPreviewFooter,
  PdfPreviewFooterItem,
  PdfPreviewMeta,
  PdfPreviewPageCounter,
  PdfPreviewShell,
  PdfPreviewThumbnailRail,
  PdfPreviewToolbar,
  PdfPreviewViewport,
  SearchInput,
} from "@myoxus/ui-facade";
import { debounce } from "lodash-es";
import {
  type KeyboardEvent,
  type MouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  type ScrollSeekConfiguration,
  Virtuoso,
  type VirtuosoHandle,
} from "react-virtuoso";
import type { Subscription } from "rxjs";

import type { AttachmentViewerProps } from "../contracts";
import {
  type PdfFindController,
  type PdfZoomController,
  usePdfDocument,
  usePdfFindState,
  usePdfZoomState,
} from "./controller";
import { fitToPage, scalePageGeometry } from "./geometry";

const DEFAULT_VIEWPORT: PageSize = { width: 800, height: 600 };
const THUMBNAIL_VIEWPORT: PageSize = { width: 120, height: 160 };
const PAGE_RENDER_VIEWPORT_GUTTER_PX = 40;
const PAGE_RENDER_OVERSCAN_MIN_PX = 800;
const SCROLL_SEEK_ENTER_VELOCITY_PX = 1024;
const SCROLL_SEEK_EXIT_VELOCITY_PX = 10;
const PDF_EMBEDDED_INTERSECTION_DEBOUNCE_MS = 377;

const PAGE_LIST_COMPONENTS = {
  Scroller,
  List,
  Item,
  Header: ListPadding,
  Footer: ListPadding,
  ScrollSeekPlaceholder,
};

const THUMBNAIL_LIST_COMPONENTS = {
  ...PAGE_LIST_COMPONENTS,
  List: ListWithSmallGap,
};

/**
 * Returns the device pixel ratio used for PDF canvas backing-store allocation.
 * Zoom scaling is already encoded into page CSS dimensions (`resize`), so DPR
 * must never be replaced by the zoom factor (which blurs Retina at Fit and
 * causes 9x pixel-buffer blowup at 300% zoom).
 */
export function resolvePdfDevicePixelRatio(): number {
  if (
    typeof window !== "undefined" &&
    Number.isFinite(window.devicePixelRatio) &&
    window.devicePixelRatio > 0
  ) {
    return window.devicePixelRatio;
  }
  return 1;
}

interface PdfPageStreamProps {
  readonly virtuosoRef?: React.RefObject<VirtuosoHandle | null>;
  readonly pdf: PDF;
  readonly meta: PDFMeta;
  readonly viewport: PageSize;
  readonly resize: PDFVirtuosoContext["resize"];
  readonly dpr?: number;
  readonly thumbnail?: boolean;
  readonly activePage?: number;
  readonly onSelectPage?: (pageNum: number) => void;
  readonly onVisibleStartChange?: (startIndex: number) => void;
  readonly searchQuery?: string;
  readonly caseSensitive?: boolean;
  readonly activeMatch?: {
    readonly pageNum: number;
    readonly itemIndex: number;
  } | null;
}

function PdfPageStream({
  virtuosoRef,
  pdf,
  meta,
  viewport,
  resize,
  dpr = resolvePdfDevicePixelRatio(),
  thumbnail = false,
  activePage,
  onSelectPage,
  onVisibleStartChange,
  searchQuery,
  caseSensitive,
  activeMatch,
}: PdfPageStreamProps) {
  const baseClassName = thumbnail
    ? PDF_PREVIEW_CLASS_NAMES.thumbnailPage
    : PDF_PREVIEW_CLASS_NAMES.page;

  const listContext = useMemo<PDFVirtuosoContext>(
    () => ({
      viewportInfo: viewport,
      meta,
      resize,
      isThumbnail: thumbnail,
      pageClassName: baseClassName,
      onPageSelect: onSelectPage,
    }),
    [baseClassName, meta, onSelectPage, resize, thumbnail, viewport],
  );

  const overscan = useMemo(() => {
    const maxHeight = meta.maxSize.height || 0;
    return Math.max(Math.ceil(maxHeight * 1.2), PAGE_RENDER_OVERSCAN_MIN_PX);
  }, [meta.maxSize.height]);

  const scrollSeekConfig = useMemo<ScrollSeekConfiguration>(
    () => ({
      enter: (velocity) => Math.abs(velocity) > SCROLL_SEEK_ENTER_VELOCITY_PX,
      exit: (velocity) => Math.abs(velocity) < SCROLL_SEEK_EXIT_VELOCITY_PX,
    }),
    [],
  );

  const renderEntry = useCallback(
    (pageIndex: number) => {
      const actualSize = meta.pageSizes[pageIndex] ?? meta.maxSize;
      const isSelected = thumbnail && pageIndex === activePage;
      const className = isSelected
        ? `${baseClassName} selected`
        : baseClassName;
      const currentMatchItemIndex =
        !thumbnail && activeMatch?.pageNum === pageIndex
          ? activeMatch.itemIndex
          : undefined;

      return (
        <PDFPageRenderer
          key={`${baseClassName}-${pageIndex}`}
          pdf={pdf}
          pageNum={pageIndex}
          actualSize={actualSize}
          maxSize={meta.maxSize}
          viewportInfo={viewport}
          resize={resize}
          scale={thumbnail ? undefined : dpr}
          isThumbnail={thumbnail}
          className={className}
          onSelect={onSelectPage}
          searchQuery={thumbnail ? undefined : searchQuery}
          caseSensitive={thumbnail ? undefined : caseSensitive}
          currentMatchItemIndex={currentMatchItemIndex}
        />
      );
    },
    [
      activeMatch,
      activePage,
      baseClassName,
      caseSensitive,
      dpr,
      meta.maxSize,
      meta.pageSizes,
      onSelectPage,
      pdf,
      resize,
      searchQuery,
      thumbnail,
      viewport,
    ],
  );

  return (
    <Virtuoso
      key={thumbnail ? `${pdf.id}-thumbnail` : pdf.id}
      ref={virtuosoRef}
      className={PDF_PREVIEW_CLASS_NAMES.virtuoso}
      totalCount={meta.pageCount}
      context={listContext}
      itemContent={renderEntry}
      increaseViewportBy={
        thumbnail ? undefined : { top: overscan, bottom: overscan }
      }
      scrollSeekConfiguration={scrollSeekConfig}
      rangeChanged={
        onVisibleStartChange
          ? (range) => onVisibleStartChange(range.startIndex)
          : undefined
      }
      components={thumbnail ? THUMBNAIL_LIST_COMPONENTS : PAGE_LIST_COMPONENTS}
    />
  );
}

function useMeasuredViewport(
  ref: React.RefObject<HTMLDivElement | null>,
): PageSize {
  const [viewport, setViewport] = useState<PageSize>(DEFAULT_VIEWPORT);

  useEffect(() => {
    const node = ref.current;
    if (!node) return;
    return observeResize(node, (entry) => {
      const width = Math.floor(entry.contentRect.width);
      const height = Math.floor(entry.contentRect.height);
      if (width > 0 && height > 0) {
        setViewport((prev) =>
          prev.width === width && prev.height === height
            ? prev
            : { width, height },
        );
      }
    });
  }, [ref]);

  return viewport;
}

interface PdfStatusBannerProps {
  readonly error: unknown;
  readonly onReload: () => void;
}

function PdfStatusBanner({ error, onReload }: PdfStatusBannerProps) {
  const message =
    error instanceof Error
      ? error.message
      : typeof error === "string" && error
        ? error
        : "Failed to render PDF document.";

  const handleReload = useCallback(
    (event: MouseEvent) => {
      event.stopPropagation();
      onReload();
    },
    [onReload],
  );

  return (
    <AttachmentViewerRoot grid scrollable>
      <PdfPreviewViewport variant="attachment">
        <PdfPreviewToolbar
          placement="inline"
          data-myoxus-ui-role="pdf-preview-loading"
        >
          <LoadingSvg />
        </PdfPreviewToolbar>
        <PdfPreviewToolbar
          placement="side-end"
          data-testid="pdf-viewer-status-wrapper"
          data-myoxus-ui-role="pdf-preview-status"
        >
          <Menu
            items={
              <MenuPanel panelWidth="wide" panelPadding="comfortable">
                <PdfPreviewMeta>{message}</PdfPreviewMeta>
                <PdfPreviewToolbar
                  placement="inline"
                  data-myoxus-ui-role="pdf-preview-status-actions"
                >
                  <Button
                    data-testid="pdf-viewer-reload"
                    variant="primary"
                    onClick={handleReload}
                  >
                    Reload
                  </Button>
                </PdfPreviewToolbar>
              </MenuPanel>
            }
            contentOptions={{
              sideOffset: 8,
              panelPadding: "comfortable",
              panelWidth: "wide",
            }}
          >
            <IconButton
              data-testid="pdf-viewer-status"
              aria-label="PDF renderer status"
              icon={<InformationIcon />}
              variant="error"
            />
          </Menu>
        </PdfPreviewToolbar>
      </PdfPreviewViewport>
    </AttachmentViewerRoot>
  );
}

interface PdfFindBarProps {
  readonly find: PdfFindController;
}

function PdfFindBar({ find }: PdfFindBarProps) {
  const handleFindKeyDown = useCallback(
    (event: KeyboardEvent<HTMLInputElement>) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        find.close();
        return;
      }
      if (event.key === "Enter") {
        event.preventDefault();
        if (event.shiftKey) {
          find.previousMatch();
        } else {
          find.nextMatch();
        }
      }
    },
    [find],
  );

  return (
    <PdfPreviewToolbar placement="top-end" data-testid="pdf-find-bar">
      <SearchInput
        aria-label="Find in document"
        autoFocus
        noBorder
        value={find.query}
        onChange={find.setQuery}
        onClear={() => find.setQuery("")}
        onKeyDown={handleFindKeyDown}
      />
      {find.query ? (
        find.isIndexing ? (
          <PdfPreviewMeta data-myoxus-ui-role="pdf-preview-find-counter">
            …
          </PdfPreviewMeta>
        ) : (
          <PdfPreviewPageCounter
            current={find.matches.length === 0 ? 0 : find.activeIndex + 1}
            total={find.matches.length}
          />
        )
      ) : null}
      <IconButton
        aria-label="Previous match"
        tooltip="Previous match"
        tooltipShortcut={["Shift", "Enter"]}
        disabled={find.matches.length === 0}
        icon={<ArrowUpSmallIcon />}
        variant="plain"
        onClick={() => {
          find.previousMatch();
        }}
      />
      <IconButton
        aria-label="Next match"
        tooltip="Next match"
        tooltipShortcut={["Enter"]}
        disabled={find.matches.length === 0}
        icon={<ArrowDownSmallIcon />}
        variant="plain"
        onClick={() => {
          find.nextMatch();
        }}
      />
      <Button
        aria-label="Toggle case sensitive"
        aria-pressed={find.caseSensitive}
        variant={find.caseSensitive ? "secondary" : "plain"}
        onClick={find.toggleCaseSensitive}
      >
        Aa
      </Button>
      <IconButton
        aria-label="Close find"
        icon={<CloseIcon />}
        variant="plain"
        onClick={find.close}
      />
    </PdfPreviewToolbar>
  );
}

interface PdfToolbarProps {
  readonly zoom: PdfZoomController;
  readonly onOpenSearch?: () => void;
  readonly pageCursor?: number;
  readonly pageCount?: number;
  readonly onOpenPeek?: () => void;
  readonly compact?: boolean;
}

/**
 * Shared floating PDF control bar used across full-page and peek PDF
 * attachment views.
 */
export function PdfToolbar({
  zoom,
  onOpenSearch,
  pageCursor,
  pageCount,
  onOpenPeek,
  compact = false,
}: PdfToolbarProps) {
  return (
    <PdfPreviewToolbar placement="bottom-center" data-testid="pdf-zoom-toolbar">
      {compact && pageCount !== undefined && pageCursor !== undefined ? (
        <PdfPreviewPageCounter current={pageCursor + 1} total={pageCount} />
      ) : null}
      <IconButton
        aria-label="Zoom out"
        tooltip="Zoom out"
        tooltipShortcut={["Ctrl/Cmd", "-"]}
        disabled={!zoom.canZoomOut}
        icon={<MinusIcon />}
        variant="plain"
        onClick={zoom.zoomOut}
      />
      <PdfPreviewMeta data-myoxus-ui-role="pdf-preview-zoom-level" truncate>
        {zoom.label}
      </PdfPreviewMeta>
      <IconButton
        aria-label="Zoom in"
        tooltip="Zoom in"
        tooltipShortcut={["Ctrl/Cmd", "+"]}
        disabled={!zoom.canZoomIn}
        icon={<PlusIcon />}
        variant="plain"
        onClick={zoom.zoomIn}
      />
      <Button
        aria-label="Reset zoom"
        title="Reset zoom (Ctrl/Cmd 0)"
        variant="plain"
        onClick={zoom.resetZoom}
      >
        Fit
      </Button>
      {onOpenSearch ? (
        <IconButton
          aria-label="Search document"
          icon={<FileSearchIcon />}
          variant="plain"
          onClick={onOpenSearch}
        />
      ) : null}
      {onOpenPeek ? (
        <IconButton
          aria-label="Open in peek view"
          icon={<ExpandIcon />}
          variant="plain"
          onClick={onOpenPeek}
        />
      ) : null}
    </PdfPreviewToolbar>
  );
}

export interface PDFViewerInnerProps {
  readonly pdf: PDF;
  readonly meta: PDFMeta;
}

/**
 * Interactive multi-page PDF reader with virtualized page rendering,
 * collapsible thumbnail rail, stepped zoom with Ctrl/Cmd shortcuts, adjacent
 * page prefetching, and full-document text search.
 */
export function PDFViewerInner({ pdf, meta }: PDFViewerInnerProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const mainVirtuosoRef = useRef<VirtuosoHandle | null>(null);
  const thumbVirtuosoRef = useRef<VirtuosoHandle | null>(null);
  const prefetchingRef = useRef<Map<string, () => void>>(new Map());

  const viewportInfo = useMeasuredViewport(containerRef);
  const zoom = usePdfZoomState();
  const [cursor, setCursor] = useState(0);
  const [thumbnailsCollapsed, setThumbnailsCollapsed] = useState(true);
  const dpr = resolvePdfDevicePixelRatio();

  const scrollToPage = useCallback(
    (pageNum: number) => {
      const clamped = Math.max(0, Math.min(meta.pageCount - 1, pageNum));
      setCursor(clamped);
      mainVirtuosoRef.current?.scrollToIndex({
        index: clamped,
        align: "start",
        behavior: "auto",
      });
      thumbVirtuosoRef.current?.scrollToIndex({
        index: clamped,
        align: "center",
        behavior: "auto",
      });
    },
    [meta.pageCount],
  );

  const find = usePdfFindState(pdf, meta.pageCount, scrollToPage);

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      const mod = event.ctrlKey || event.metaKey;
      if (mod) {
        if (event.key.toLowerCase() === "f") {
          event.preventDefault();
          find.open();
          return;
        }
        if (event.key === "=" || event.key === "+") {
          event.preventDefault();
          zoom.zoomIn();
          return;
        }
        if (event.key === "-") {
          event.preventDefault();
          zoom.zoomOut();
          return;
        }
        if (event.key === "0") {
          event.preventDefault();
          zoom.resetZoom();
          return;
        }
      }
      if (event.key === "Escape" && find.isOpen) {
        event.preventDefault();
        find.close();
      }
    },
    [find, zoom],
  );

  const resizeMainPage = useCallback(
    (
      vp: PageSize,
      actualSize: PageSize,
      maxSize: PageSize,
      isThumbnail?: boolean,
    ) => scalePageGeometry(vp, actualSize, maxSize, zoom.zoom, isThumbnail),
    [zoom.zoom],
  );

  const resizeThumbnail = useCallback(
    (vp: PageSize, actualSize: PageSize, maxSize: PageSize) =>
      fitToPage(vp, actualSize, maxSize, true),
    [],
  );

  const prefetchPage = useCallback(
    (index: number) => {
      if (index < 0 || index >= meta.pageCount) return;
      const renderViewport = {
        width: viewportInfo.width - PAGE_RENDER_VIEWPORT_GUTTER_PX,
        height: viewportInfo.height - PAGE_RENDER_VIEWPORT_GUTTER_PX,
      };
      if (renderViewport.width <= 0 || renderViewport.height <= 0) return;

      const actualSize = meta.pageSizes[index] ?? meta.maxSize;
      const renderSize = scalePageGeometry(
        renderViewport,
        actualSize,
        meta.maxSize,
        zoom.zoom,
      );
      if (renderSize.width <= 0 || renderSize.height <= 0) return;

      const key = `${index}:${renderSize.width}:${renderSize.height}:${dpr}`;
      if (prefetchingRef.current.has(key)) return;

      const { page, release } = pdf.page(
        index,
        `${renderSize.width}:${renderSize.height}:${dpr}`,
      );
      let stopped = false;
      let subscription: Subscription | undefined;

      const stop = () => {
        if (stopped) return;
        stopped = true;
        prefetchingRef.current.delete(key);
        page.render.unsubscribe();
        release();
        subscription?.unsubscribe();
      };

      subscription = page.bitmap$.subscribe((bitmap) => {
        if (!bitmap) return;
        cacheBitmap(
          {
            blobId: pdf.id,
            pageNum: index,
            width: renderSize.width,
            height: renderSize.height,
            scale: dpr,
          },
          bitmap,
        )
          .catch((error) => console.error("Failed to cache bitmap", error))
          .finally(stop);
      });

      prefetchingRef.current.set(key, stop);
      page.render({
        width: renderSize.width,
        height: renderSize.height,
        scale: dpr,
      });
    },
    [
      dpr,
      meta.maxSize,
      meta.pageCount,
      meta.pageSizes,
      pdf,
      viewportInfo,
      zoom.zoom,
    ],
  );

  useEffect(() => {
    prefetchPage(cursor - 1);
    prefetchPage(cursor + 1);

    const active = prefetchingRef.current;
    return () => {
      active.forEach((stop) => stop());
      active.clear();
    };
  }, [cursor, prefetchPage]);

  return (
    <AttachmentViewerRoot
      ref={containerRef}
      data-testid="pdf-viewer"
      grid
      scrollable
      tabIndex={0}
      onKeyDown={handleKeyDown}
    >
      <PdfPreviewShell variant="attachment" style={{ flex: 1 }}>
        <PdfPreviewViewport variant="attachment">
          <PdfPageStream
            virtuosoRef={mainVirtuosoRef}
            pdf={pdf}
            meta={meta}
            viewport={{
              width: Math.max(
                0,
                viewportInfo.width - PAGE_RENDER_VIEWPORT_GUTTER_PX,
              ),
              height: Math.max(
                0,
                viewportInfo.height - PAGE_RENDER_VIEWPORT_GUTTER_PX,
              ),
            }}
            resize={resizeMainPage}
            dpr={dpr}
            onVisibleStartChange={setCursor}
            searchQuery={find.isOpen ? find.query : undefined}
            caseSensitive={find.caseSensitive}
            activeMatch={find.activeMatch}
          />
        </PdfPreviewViewport>
      </PdfPreviewShell>

      {find.isOpen ? <PdfFindBar find={find} /> : null}

      <PdfToolbar zoom={zoom} onOpenSearch={find.open} />

      <PdfPreviewThumbnailRail
        collapsed={thumbnailsCollapsed}
        footer={
          <>
            <PdfPreviewPageCounter
              current={meta.pageCount > 0 ? cursor + 1 : 0}
              total={meta.pageCount}
            />
            <IconButton
              aria-label={
                thumbnailsCollapsed
                  ? "Expand thumbnails"
                  : "Collapse thumbnails"
              }
              icon={thumbnailsCollapsed ? <CollapseIcon /> : <ExpandIcon />}
              variant="plain"
              onClick={() => setThumbnailsCollapsed((prev) => !prev)}
            />
          </>
        }
      >
        <PdfPageStream
          virtuosoRef={thumbVirtuosoRef}
          pdf={pdf}
          meta={meta}
          viewport={THUMBNAIL_VIEWPORT}
          resize={resizeThumbnail}
          thumbnail
          activePage={cursor}
          onSelectPage={scrollToPage}
        />
      </PdfPreviewThumbnailRail>
    </AttachmentViewerRoot>
  );
}

/**
 * Full-screen and peek-modal PDF viewer resolving document loading and error
 * states through `PDFService`.
 */
export function PDFViewer({ model }: AttachmentViewerProps) {
  const { pdf, state, reload } = usePdfDocument(model);

  useEffect(() => {
    if (state.status === PDFStatus.Error) {
      track.$.attachment.$.openPDFRendererFail();
    }
  }, [state.status]);

  if (state.status === PDFStatus.Error) {
    return <PdfStatusBanner error={state.error} onReload={reload} />;
  }

  if (state.status !== PDFStatus.Opened || !pdf || !state.meta) {
    return (
      <AttachmentViewerRoot grid scrollable>
        <PdfPreviewViewport variant="attachment">
          <PdfPreviewToolbar
            placement="inline"
            data-myoxus-ui-role="pdf-preview-loading"
          >
            <LoadingSvg />
          </PdfPreviewToolbar>
        </PdfPreviewViewport>
      </AttachmentViewerRoot>
    );
  }

  return <PDFViewerInner pdf={pdf} meta={state.meta} />;
}

export interface PDFViewerEmbeddedProps extends AttachmentViewerProps {
  readonly onOpenPeek?: () => void;
}

/**
 * Lazy embedded PDF card viewer using `IntersectionObserver` so offscreen
 * document embeds do not eagerly start PDF workers, with Prev/Next page
 * stepping, Center Peek launch, true DPR canvas rendering, and embed footer.
 */
export function PDFViewerEmbedded({
  model,
  onOpenPeek,
}: PDFViewerEmbeddedProps) {
  const dpr = resolvePdfDevicePixelRatio();
  const viewerRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [visible, setVisible] = useState(false);
  const [cursor, setCursor] = useState(0);
  const [isLoading, setIsLoading] = useState(true);
  const [pageEntity, setPageEntity] = useState<{
    page: PDFPage;
    release: () => void;
  } | null>(null);
  const [pageSize, setPageSize] = useState<PageSize | null>(null);

  const name$ = useMemo(
    () => (model.props.name$ ? LiveData.fromSignal(model.props.name$) : null),
    [model],
  );
  const liveName = useLiveData(name$);
  const name = liveName ?? model.props.name ?? "";

  useEffect(() => {
    const viewer = viewerRef.current;
    if (!viewer) return;
    const debounced = debounce(
      (entry: IntersectionObserverEntry) => {
        setVisible(entry.isIntersecting);
      },
      PDF_EMBEDDED_INTERSECTION_DEBOUNCE_MS,
      { trailing: true },
    );
    const disconnect = observeIntersection(viewer, debounced);
    return () => {
      debounced.cancel();
      disconnect();
    };
  }, []);

  const { pdf, state } = usePdfDocument(model, visible);
  const meta = state.status === PDFStatus.Opened ? state.meta : null;
  const pageCount = meta?.pageCount ?? 0;

  const img = useLiveData(
    useMemo(() => (pageEntity ? pageEntity.page.bitmap$ : null), [pageEntity]),
  );

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !img) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    setIsLoading(false);
    canvas.width = img.width;
    canvas.height = img.height;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(img, 0, 0);
  }, [img]);

  useEffect(() => {
    if (!visible || !pageEntity || !pageSize) return;
    pageEntity.page.render({
      width: pageSize.width,
      height: pageSize.height,
      scale: dpr,
    });
    return () => {
      pageEntity.page.render.unsubscribe();
    };
  }, [dpr, pageEntity, pageSize, visible]);

  useEffect(() => {
    if (!visible || !pdf || !meta) return;
    const size = meta.pageSizes[cursor];
    if (!size) return;

    const acquired = pdf.page(cursor, `${size.width}:${size.height}:${dpr}`);
    setPageEntity(acquired);
    setPageSize(size);
    return () => {
      acquired.release();
      setPageSize(null);
      setPageEntity(null);
    };
  }, [cursor, dpr, meta, pdf, visible]);

  const handlePrev = useCallback((event: MouseEvent) => {
    event.stopPropagation();
    setCursor((prev) => Math.max(0, prev - 1));
  }, []);

  const handleNext = useCallback(
    (event: MouseEvent) => {
      event.stopPropagation();
      setCursor((prev) => Math.min(Math.max(0, pageCount - 1), prev + 1));
    },
    [pageCount],
  );

  const handleOpenPeek = useCallback(
    (event: MouseEvent) => {
      event.stopPropagation();
      onOpenPeek?.();
    },
    [onOpenPeek],
  );

  return (
    <PdfPreviewShell
      ref={viewerRef}
      variant="embedded"
      data-testid="pdf-viewer-embedded"
    >
      <PdfPreviewViewport variant="embedded">
        <div className={PDF_PREVIEW_CLASS_NAMES.page}>
          <PDFPageCanvas ref={canvasRef} />
          <LoadingSvg
            className={[
              PDF_PREVIEW_CLASS_NAMES.loadingOverlay,
              isLoading
                ? PDF_PREVIEW_CLASS_NAMES.loadingOverlayVisible
                : undefined,
            ]
              .filter(Boolean)
              .join(" ")}
          />
        </div>

        <PdfPreviewToolbar placement="side-end" orientation="vertical">
          <IconButton
            icon={<ArrowUpSmallIcon />}
            onDoubleClick={stopPropagation}
            aria-label="Prev"
            tooltip="Previous page"
            disabled={cursor <= 0}
            onClick={handlePrev}
          />
          <IconButton
            icon={<ArrowDownSmallIcon />}
            onDoubleClick={stopPropagation}
            aria-label="Next"
            tooltip="Next page"
            disabled={pageCount === 0 || cursor + 1 >= pageCount}
            onClick={handleNext}
          />
          {onOpenPeek ? (
            <IconButton
              icon={<CenterPeekIcon />}
              onDoubleClick={stopPropagation}
              aria-label="Open preview"
              tooltip="Open preview"
              onClick={handleOpenPeek}
            />
          ) : null}
        </PdfPreviewToolbar>
      </PdfPreviewViewport>

      <PdfPreviewFooter>
        <PdfPreviewFooterItem truncate>
          <AttachmentIcon />
          <PdfPreviewMeta className="pdf-name" truncate>
            {name}
          </PdfPreviewMeta>
        </PdfPreviewFooterItem>
        <PdfPreviewPageCounter
          current={pageCount > 0 ? cursor + 1 : "-"}
          total={pageCount > 0 ? pageCount : "-"}
        />
      </PdfPreviewFooter>
    </PdfPreviewShell>
  );
}
