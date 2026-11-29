// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { type PDF, type PDFMeta, PDFStatus } from "@myoxus/core/modules/pdf";
import {
  Item,
  List,
  ListPadding,
  ListWithSmallGap,
  LoadingSvg,
  PDFPageRenderer,
  type PDFVirtuosoContext,
  Scroller,
  ScrollSeekPlaceholder,
} from "@myoxus/core/modules/pdf/views";
import {
  ArrowDownSmallIcon,
  ArrowUpSmallIcon,
  CloseIcon,
  CollapseIcon,
  ExpandIcon,
  FileSearchIcon,
  InformationIcon,
  MinusIcon,
  PlusIcon,
} from "@myoxus/icons/react";
import track from "@myoxus/track";
import {
  AttachmentViewerRoot,
  Button,
  IconButton,
  Menu,
  MenuPanel,
  observeResize,
  PDF_PREVIEW_CLASS_NAMES,
  PdfPreviewMeta,
  PdfPreviewPageCounter,
  PdfPreviewShell,
  PdfPreviewThumbnailRail,
  PdfPreviewToolbar,
  PdfPreviewViewport,
  SearchInput,
} from "@myoxus/ui-facade";
import type { PageSize } from "@myoxus/core/modules/pdf/renderer/types";
import {
  type KeyboardEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Virtuoso, type VirtuosoHandle } from "react-virtuoso";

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

interface PdfPageStreamProps {
  readonly virtuosoRef?: React.RefObject<VirtuosoHandle | null>;
  readonly pdf: PDF;
  readonly meta: PDFMeta;
  readonly viewport: PageSize;
  readonly resize: PDFVirtuosoContext["resize"];
  readonly scale?: number;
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
  scale = 1,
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
          pdf={pdf}
          pageNum={pageIndex}
          actualSize={actualSize}
          maxSize={meta.maxSize}
          viewportInfo={viewport}
          resize={resize}
          scale={thumbnail ? undefined : scale}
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
      meta.maxSize,
      meta.pageSizes,
      onSelectPage,
      pdf,
      resize,
      scale,
      searchQuery,
      thumbnail,
      viewport,
    ],
  );

  return (
    <Virtuoso
      ref={virtuosoRef}
      className={PDF_PREVIEW_CLASS_NAMES.virtuoso}
      totalCount={meta.pageCount}
      context={listContext}
      itemContent={renderEntry}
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

  return (
    <AttachmentViewerRoot data-testid="pdf-viewer-status-wrapper">
      <PdfPreviewToolbar data-myoxus-ui-role="pdf-preview-loading">
        <Menu
          items={
            <MenuPanel>
              <PdfPreviewMeta>{message}</PdfPreviewMeta>
              <PdfPreviewToolbar data-myoxus-ui-role="pdf-preview-status-actions">
                <Button
                  data-testid="pdf-viewer-reload"
                  variant="primary"
                  onClick={onReload}
                >
                  Reload
                </Button>
              </PdfPreviewToolbar>
            </MenuPanel>
          }
        >
          <IconButton
            aria-label="PDF renderer status"
            icon={<InformationIcon />}
            variant="plain"
          />
        </Menu>
      </PdfPreviewToolbar>
    </AttachmentViewerRoot>
  );
}

interface PdfFindBarProps {
  readonly find: PdfFindController;
}

function PdfFindBar({ find }: PdfFindBarProps) {
  const matchLabel =
    find.matches.length > 0
      ? `${find.activeIndex + 1}/${find.matches.length}`
      : find.query
        ? "0/0"
        : "";

  return (
    <PdfPreviewToolbar placement="top-end" data-testid="pdf-find-bar">
      <SearchInput
        aria-label="Find in document"
        autoFocus
        noBorder
        value={find.query}
        onChange={find.setQuery}
        onClear={() => find.setQuery("")}
        onEnter={() => {
          find.nextMatch();
        }}
      />
      {matchLabel ? <PdfPreviewMeta>{matchLabel}</PdfPreviewMeta> : null}
      <IconButton
        aria-label="Previous match"
        disabled={find.matches.length === 0}
        icon={<ArrowUpSmallIcon />}
        variant="plain"
        onClick={() => {
          find.previousMatch();
        }}
      />
      <IconButton
        aria-label="Next match"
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
        variant={find.caseSensitive ? "primary" : "plain"}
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
 * Shared floating PDF control bar used across full-page, peek, and embedded
 * PDF attachment views.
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
    <PdfPreviewToolbar placement="bottom-center">
      {compact && pageCount !== undefined && pageCursor !== undefined ? (
        <PdfPreviewPageCounter current={pageCursor + 1} total={pageCount} />
      ) : null}
      <IconButton
        aria-label="Zoom out"
        disabled={!zoom.canZoomOut}
        icon={<MinusIcon />}
        variant="plain"
        onClick={zoom.zoomOut}
      />
      <PdfPreviewMeta>{zoom.label}</PdfPreviewMeta>
      <IconButton
        aria-label="Zoom in"
        disabled={!zoom.canZoomIn}
        icon={<PlusIcon />}
        variant="plain"
        onClick={zoom.zoomIn}
      />
      <Button aria-label="Reset zoom" variant="plain" onClick={zoom.resetZoom}>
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
 * collapsible thumbnail rail, stepped zoom, and full-document text search.
 */
export function PDFViewerInner({ pdf, meta }: PDFViewerInnerProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const mainVirtuosoRef = useRef<VirtuosoHandle | null>(null);
  const thumbVirtuosoRef = useRef<VirtuosoHandle | null>(null);

  const viewportInfo = useMeasuredViewport(containerRef);
  const zoom = usePdfZoomState();
  const [cursor, setCursor] = useState(0);
  const [thumbnailsCollapsed, setThumbnailsCollapsed] = useState(true);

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
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "f") {
        event.preventDefault();
        find.open();
        return;
      }
      if (event.key === "Escape" && find.isOpen) {
        event.preventDefault();
        find.close();
      }
    },
    [find],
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

  return (
    <AttachmentViewerRoot
      ref={containerRef}
      data-testid="pdf-viewer"
      grid
      tabIndex={0}
      onKeyDown={handleKeyDown}
    >
      <PdfPreviewShell variant="attachment" style={{ flex: 1 }}>
        <PdfPreviewViewport variant="attachment">
          <PdfPageStream
            virtuosoRef={mainVirtuosoRef}
            pdf={pdf}
            meta={meta}
            viewport={viewportInfo}
            resize={resizeMainPage}
            scale={zoom.zoom ?? 1}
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
              current={cursor + 1}
              total={meta.pageCount}
            />
            <IconButton
              aria-label="Toggle thumbnails"
              icon={thumbnailsCollapsed ? <ExpandIcon /> : <CollapseIcon />}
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
      <AttachmentViewerRoot>
        <PdfPreviewToolbar data-myoxus-ui-role="pdf-preview-loading">
          <LoadingSvg />
        </PdfPreviewToolbar>
      </AttachmentViewerRoot>
    );
  }

  return <PDFViewerInner pdf={pdf} meta={state.meta} />;
}

export interface PDFViewerEmbeddedProps extends AttachmentViewerProps {
  readonly onOpenPeek?: () => void;
}

/**
 * Compact embedded PDF card viewer sharing the unified `PdfViewerController`
 * and `PdfToolbar` with the full-screen reader.
 */
export function PDFViewerEmbedded({
  model,
  onOpenPeek,
}: PDFViewerEmbeddedProps) {
  const { pdf, state, reload } = usePdfDocument(model);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const viewportInfo = useMeasuredViewport(containerRef);
  const zoom = usePdfZoomState();
  const [cursor, setCursor] = useState(0);

  const resizeEmbedded = useCallback(
    (
      vp: PageSize,
      actualSize: PageSize,
      maxSize: PageSize,
      isThumbnail?: boolean,
    ) => scalePageGeometry(vp, actualSize, maxSize, zoom.zoom, isThumbnail),
    [zoom.zoom],
  );

  if (state.status === PDFStatus.Error) {
    return <PdfStatusBanner error={state.error} onReload={reload} />;
  }

  if (state.status !== PDFStatus.Opened || !pdf || !state.meta) {
    return (
      <PdfPreviewShell variant="embedded" data-testid="pdf-viewer-embedded">
        <PdfPreviewToolbar data-myoxus-ui-role="pdf-preview-loading">
          <LoadingSvg />
        </PdfPreviewToolbar>
      </PdfPreviewShell>
    );
  }

  const meta = state.meta;

  return (
    <PdfPreviewShell
      ref={containerRef}
      variant="embedded"
      data-testid="pdf-viewer-embedded"
    >
      <PdfPreviewViewport variant="embedded">
        <PdfPageStream
          pdf={pdf}
          meta={meta}
          viewport={viewportInfo}
          resize={resizeEmbedded}
          scale={zoom.zoom ?? 1}
          onVisibleStartChange={setCursor}
        />
      </PdfPreviewViewport>
      <PdfToolbar
        compact
        zoom={zoom}
        pageCursor={cursor}
        pageCount={meta.pageCount}
        onOpenPeek={onOpenPeek}
      />
    </PdfPreviewShell>
  );
}
