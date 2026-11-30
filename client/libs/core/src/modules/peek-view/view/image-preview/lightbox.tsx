// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  downloadResourceWithUrl,
  resourceUrlToBlob,
} from "@myoxus/core/utils/resource";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftSmallIcon,
  ArrowRightSmallIcon,
  CopyIcon,
  DeleteIcon,
  DownloadIcon,
  ExpandFullIcon,
  MinusIcon,
  PlusIcon,
  RotateIcon,
} from "@myoxus/icons/react";
import {
  Box,
  Button,
  Divider,
  IconButton,
  Loading,
  MediaLightboxCloseButton,
  MyoxusText,
  notify,
  Stack,
  ToolbarSurface,
} from "@myoxus/ui-facade";
import type { ImageBlockModel } from "@virgultum/editor/model";
import type { Store } from "@virgultum/editor/store";
import {
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import type { ImagePreviewSlide } from "../../contracts";

const MIN_SCALE = 0.2;
const MAX_SCALE = 5;
const ZOOM_STEP = 0.1;

function clampScale(next: number): number {
  const rounded = Math.round(next * 100) / 100;
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, rounded));
}

export function computeViewportFitScale(
  naturalWidth: number,
  naturalHeight: number,
  rotationDeg = 0,
): number {
  if (naturalWidth <= 0 || naturalHeight <= 0) return 1;
  const normalized = ((rotationDeg % 360) + 360) % 360;
  const isQuarterTurn = normalized === 90 || normalized === 270;
  const effectiveWidth = isQuarterTurn ? naturalHeight : naturalWidth;
  const effectiveHeight = isQuarterTurn ? naturalWidth : naturalHeight;
  const maxWidth = window.innerWidth * 0.8;
  const maxHeight = window.innerHeight * 0.72;
  const ratio = Math.min(
    maxWidth / effectiveWidth,
    maxHeight / effectiveHeight,
  );
  return clampScale(Math.min(2.5, ratio));
}

export interface GenericImagePreviewModalProps {
  readonly image: ImagePreviewSlide;
  readonly total: number;
  readonly onClose: () => void;
}

/**
 * Full-screen image lightbox built on `@myoxus/ui-facade` `ToolbarSurface` and
 * `MediaLightboxCloseButton`, supporting zoom, mouse-wheel zoom, drag-to-pan
 * when zoomed, 100% reset vs fit-to-screen, 90-degree rotation with swapped
 * fit dimensions, localized clipboard feedback, download, keyboard navigation,
 * and optional deletion over a dark translucent modal backdrop.
 */
export function GenericImagePreviewModal({
  image,
  total,
  onClose,
}: GenericImagePreviewModalProps) {
  const t = useI18n();
  const [scale, setScale] = useState(1);
  const [fitScale, setFitScale] = useState(1);
  const [naturalSize, setNaturalSize] = useState<{
    readonly width: number;
    readonly height: number;
  } | null>(null);
  const [rotation, setRotation] = useState(0);
  const [fitMode, setFitMode] = useState(true);
  const [pan, setPan] = useState<{ readonly x: number; readonly y: number }>({
    x: 0,
    y: 0,
  });
  const [isDragging, setIsDragging] = useState(false);
  const dragOriginRef = useRef<{
    startX: number;
    startY: number;
    originX: number;
    originY: number;
  } | null>(null);
  const imageRef = useRef<HTMLImageElement | null>(null);

  useEffect(() => {
    setScale(1);
    setFitScale(1);
    setNaturalSize(null);
    setRotation(0);
    setFitMode(true);
    setPan({ x: 0, y: 0 });
    setIsDragging(false);
    dragOriginRef.current = null;
  }, [image.index, image.url]);

  const handleImageLoad = useCallback(() => {
    const img = imageRef.current;
    if (!img || img.naturalWidth <= 0 || img.naturalHeight <= 0) return;
    setNaturalSize({ width: img.naturalWidth, height: img.naturalHeight });
    const nextFit = computeViewportFitScale(
      img.naturalWidth,
      img.naturalHeight,
      0,
    );
    setFitScale(nextFit);
    setScale(nextFit);
    setFitMode(true);
    setPan({ x: 0, y: 0 });
  }, []);

  const zoomIn = useCallback(() => {
    setFitMode(false);
    setScale((prev) => clampScale(prev + ZOOM_STEP));
  }, []);

  const zoomOut = useCallback(() => {
    setFitMode(false);
    setScale((prev) => {
      const next = clampScale(prev - ZOOM_STEP);
      if (next <= fitScale + 0.001) {
        setPan({ x: 0, y: 0 });
      }
      return next;
    });
  }, [fitScale]);

  const fitToScreen = useCallback(() => {
    const nextFit = naturalSize
      ? computeViewportFitScale(naturalSize.width, naturalSize.height, rotation)
      : fitScale;
    setFitScale(nextFit);
    setFitMode(true);
    setScale(nextFit);
    setPan({ x: 0, y: 0 });
  }, [fitScale, naturalSize, rotation]);

  const resetScale = useCallback(() => {
    setFitMode(false);
    setScale(1);
    setPan({ x: 0, y: 0 });
  }, []);

  const rotateImage = useCallback(() => {
    setRotation((prev) => {
      const next = (prev + 90) % 360;
      if (naturalSize) {
        const nextFit = computeViewportFitScale(
          naturalSize.width,
          naturalSize.height,
          next,
        );
        setFitScale(nextFit);
        if (fitMode) {
          setScale(nextFit);
          setPan({ x: 0, y: 0 });
        }
      }
      return next;
    });
  }, [fitMode, naturalSize]);

  const copyImage = useCallback(async () => {
    try {
      const blob = await resourceUrlToBlob(image.url);
      if (!blob) {
        throw new Error("Image blob unavailable");
      }
      const mime = blob.type || "image/png";
      const ClipboardCtor = globalThis.ClipboardItem;
      if (!ClipboardCtor || !navigator.clipboard?.write) {
        throw new Error("Clipboard API unavailable");
      }
      await navigator.clipboard.write([new ClipboardCtor({ [mime]: blob })]);
      notify.success({ title: t["Copied to clipboard"]() });
    } catch {
      notify.error({
        title: t["com.myoxus.media-lightbox.copy-failed"](),
      });
    }
  }, [image.url, t]);

  const downloadImage = useCallback(() => {
    void Promise.resolve(
      downloadResourceWithUrl(image.url, image.caption || "image"),
    ).catch(console.error);
  }, [image.caption, image.url]);

  useEffect(() => {
    const handleKeyUp = (event: KeyboardEvent) => {
      if (event.key === "ArrowLeft") {
        image.previous?.();
      } else if (event.key === "ArrowRight") {
        image.next?.();
      }
    };
    const handleCopy = (event: ClipboardEvent) => {
      event.preventDefault();
      void copyImage();
    };
    const handleWheel = (event: WheelEvent) => {
      if (event.deltaY === 0) return;
      event.preventDefault();
      if (event.deltaY < 0) {
        zoomIn();
      } else {
        zoomOut();
      }
    };
    const handleResize = () => {
      if (!naturalSize) return;
      const nextFit = computeViewportFitScale(
        naturalSize.width,
        naturalSize.height,
        rotation,
      );
      setFitScale(nextFit);
      if (fitMode) {
        setScale(nextFit);
        setPan({ x: 0, y: 0 });
      }
    };

    document.addEventListener("keyup", handleKeyUp);
    document.addEventListener("copy", handleCopy);
    window.addEventListener("wheel", handleWheel, { passive: false });
    window.addEventListener("resize", handleResize);
    return () => {
      document.removeEventListener("keyup", handleKeyUp);
      document.removeEventListener("copy", handleCopy);
      window.removeEventListener("wheel", handleWheel);
      window.removeEventListener("resize", handleResize);
    };
  }, [copyImage, fitMode, image, naturalSize, rotation, zoomIn, zoomOut]);

  const isZoomedLarger = !fitMode && scale > fitScale + 0.001;

  const handleImageMouseDown = useCallback(
    (event: ReactMouseEvent<HTMLImageElement>) => {
      if (!isZoomedLarger || event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      dragOriginRef.current = {
        startX: event.clientX,
        startY: event.clientY,
        originX: pan.x,
        originY: pan.y,
      };
      setIsDragging(true);
    },
    [isZoomedLarger, pan.x, pan.y],
  );

  useEffect(() => {
    if (!isDragging) return;
    const handleMouseMove = (event: MouseEvent) => {
      const origin = dragOriginRef.current;
      if (!origin) return;
      event.preventDefault();
      setPan({
        x: origin.originX + (event.clientX - origin.startX),
        y: origin.originY + (event.clientY - origin.startY),
      });
    };
    const handleMouseUp = () => {
      dragOriginRef.current = null;
      setIsDragging(false);
    };

    window.addEventListener("mousemove", handleMouseMove);
    window.addEventListener("mouseup", handleMouseUp);
    return () => {
      window.removeEventListener("mousemove", handleMouseMove);
      window.removeEventListener("mouseup", handleMouseUp);
    };
  }, [isDragging]);

  const hasMultiple = total > 1;
  const percentLabel = `${Math.round(scale * 100)}%`;

  const imageStyle = useMemo(() => {
    const style: CSSProperties = {};
    const transforms: string[] = [];
    if (pan.x !== 0 || pan.y !== 0) {
      transforms.push(`translate(${pan.x}px, ${pan.y}px)`);
    }
    if (naturalSize) {
      style.width = Math.round(naturalSize.width * scale);
      style.height = Math.round(naturalSize.height * scale);
    } else if (scale !== 1) {
      transforms.push(`scale(${scale})`);
    }
    if (rotation !== 0) {
      transforms.push(`rotate(${rotation}deg)`);
    }
    if (transforms.length > 0) {
      style.transform = transforms.join(" ");
    }
    if (!isDragging && rotation !== 0) {
      style.transition = "transform 120ms ease";
    }
    if (isDragging) {
      style.cursor = "grabbing";
    } else if (isZoomedLarger) {
      style.cursor = "grab";
    }
    return Object.keys(style).length > 0 ? style : undefined;
  }, [isDragging, isZoomedLarger, naturalSize, pan.x, pan.y, rotation, scale]);

  return (
    <Box data-testid="image-preview-modal" data-myoxus-ui-role="media-lightbox">
      <Box
        data-myoxus-ui-role="media-lightbox-dismiss-layer"
        onClick={onClose}
      />

      <MediaLightboxCloseButton
        data-testid="image-preview-close-button"
        aria-label={t["com.myoxus.peek-view-controls.close"]()}
        tooltip={t["com.myoxus.peek-view-controls.close"]()}
        onClick={onClose}
      />

      <Box data-myoxus-ui-role="media-lightbox-stage">
        <Box
          data-myoxus-ui-role="media-lightbox-zoom-area"
          data-zoom-state={isZoomedLarger ? "larger" : "fit"}
          data-rotation-deg={rotation}
        >
          <Box data-myoxus-ui-role="media-lightbox-center">
            <img
              ref={imageRef}
              src={image.url}
              alt={image.caption ?? ""}
              data-testid="image-content"
              draggable={false}
              onLoad={handleImageLoad}
              onMouseDown={handleImageMouseDown}
              style={imageStyle}
            />
            {!isZoomedLarger && image.caption ? (
              <MyoxusText
                data-testid="image-caption-zoomedout"
                data-myoxus-ui-role="media-lightbox-caption"
                typographySlot="body-small"
              >
                {image.caption}
              </MyoxusText>
            ) : null}
          </Box>
        </Box>
      </Box>

      <Stack
        align="center"
        gap="xs"
        data-myoxus-ui-role="media-lightbox-bottom"
      >
        {isZoomedLarger && image.caption ? (
          <MyoxusText
            data-testid="image-caption-zoomedin"
            data-myoxus-ui-role="media-lightbox-floating-caption"
            typographySlot="body-small"
          >
            {image.caption}
          </MyoxusText>
        ) : null}
        <ToolbarSurface
          compact
          justify="center"
          data-myoxus-ui-role="media-lightbox-toolbar"
        >
          {hasMultiple ? (
            <>
              <IconButton
                variant="plain"
                icon={<ArrowLeftSmallIcon />}
                data-testid="previous-image-button"
                aria-label={t["common.previous"]()}
                tooltip={t["common.previous"]()}
                disabled={!image.previous}
                onClick={image.previous}
              />
              <MyoxusText
                typographySlot="body-small"
                data-myoxus-ui-role="media-lightbox-counter"
              >
                {`${image.index + 1}/${total}`}
              </MyoxusText>
              <IconButton
                variant="plain"
                icon={<ArrowRightSmallIcon />}
                data-testid="next-image-button"
                aria-label={t["common.next"]()}
                tooltip={t["common.next"]()}
                disabled={!image.next}
                onClick={image.next}
              />
              <Divider orientation="vertical" />
            </>
          ) : null}

          <IconButton
            variant="plain"
            icon={<ExpandFullIcon />}
            data-testid="fit-to-screen-button"
            aria-label={t["com.myoxus.editor.zoom.fit-to-screen"]()}
            tooltip={t["com.myoxus.editor.zoom.fit-to-screen"]()}
            onClick={fitToScreen}
          />
          <IconButton
            variant="plain"
            icon={<MinusIcon />}
            data-testid="zoom-out-button"
            aria-label={t["Zoom out"]()}
            tooltip={t["Zoom out"]()}
            disabled={scale <= MIN_SCALE}
            onClick={zoomOut}
          />
          <Button
            variant="plain"
            size="default"
            data-testid="reset-scale-button"
            data-myoxus-ui-role="media-lightbox-scale-button"
            onClick={resetScale}
          >
            {percentLabel}
          </Button>
          <IconButton
            variant="plain"
            icon={<PlusIcon />}
            data-testid="zoom-in-button"
            aria-label={t["Zoom in"]()}
            tooltip={t["Zoom in"]()}
            disabled={scale >= MAX_SCALE}
            onClick={zoomIn}
          />
          <IconButton
            variant="plain"
            icon={<RotateIcon />}
            data-testid="rotate-image-button"
            aria-label={t["com.myoxus.media-lightbox.rotate"]()}
            tooltip={t["com.myoxus.media-lightbox.rotate"]()}
            onClick={rotateImage}
          />

          <Divider orientation="vertical" />

          <IconButton
            variant="plain"
            icon={<DownloadIcon />}
            data-testid="download-button"
            aria-label={t["com.myoxus.attachment.download"]()}
            tooltip={t["com.myoxus.attachment.download"]()}
            onClick={downloadImage}
          />
          <IconButton
            variant="plain"
            icon={<CopyIcon />}
            data-testid="copy-to-clipboard-button"
            aria-label={t["com.myoxus.media-lightbox.copy-to-clipboard"]()}
            tooltip={t["com.myoxus.media-lightbox.copy-to-clipboard"]()}
            onClick={() => void copyImage()}
          />
          {image.onDelete ? (
            <IconButton
              variant="plain"
              icon={<DeleteIcon />}
              data-testid="delete-button"
              aria-label={t["Delete"]()}
              tooltip={t["Delete"]()}
              onClick={image.onDelete}
            />
          ) : null}
        </ToolbarSurface>
      </Stack>
    </Box>
  );
}

export interface ImagePreviewPeekViewProps {
  readonly doc: Store;
  readonly blockId: string;
  readonly onClose: () => void;
}

/**
 * Document image-block gallery lightbox loading blobs directly from the active
 * store without SWR, managing object URLs cleanly across slide transitions and
 * keeping the close affordance visible during loading and error states.
 */
export function ImagePreviewPeekView({
  doc,
  blockId,
  onClose,
}: ImagePreviewPeekViewProps) {
  const t = useI18n();
  const [currentBlockId, setCurrentBlockId] = useState(blockId);
  const [revision, setRevision] = useState(0);
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [loadStatus, setLoadStatus] = useState<"loading" | "ready" | "error">(
    "loading",
  );

  useEffect(() => {
    setCurrentBlockId(blockId);
  }, [blockId]);

  useEffect(() => {
    const sub = doc.slots?.blockUpdated?.subscribe(() =>
      setRevision((count) => count + 1),
    );
    return () => sub?.unsubscribe();
  }, [doc]);

  const imageBlocks = useMemo(() => {
    void revision;
    return doc
      .getBlocksByFlavour("myoxus:image")
      .map((entry) => entry.model as ImageBlockModel)
      .filter((model) => Boolean(model.props.sourceId));
  }, [doc, revision]);

  const currentIndex = Math.max(
    0,
    imageBlocks.findIndex((model) => model.id === currentBlockId),
  );
  const currentBlock = imageBlocks[currentIndex] ?? null;
  const sourceId = currentBlock?.props.sourceId ?? null;

  useEffect(() => {
    if (!sourceId) {
      setBlobUrl(null);
      setLoadStatus("error");
      return;
    }

    let alive = true;
    let allocatedUrl: string | null = null;
    setBlobUrl(null);
    setLoadStatus("loading");

    void doc.blobSync
      .get(sourceId)
      .then((blob) => {
        if (!alive) return;
        if (!blob) {
          setLoadStatus("error");
          return;
        }
        allocatedUrl = URL.createObjectURL(blob);
        setBlobUrl(allocatedUrl);
        setLoadStatus("ready");
      })
      .catch((error) => {
        console.error("Failed to load image blob for lightbox", error);
        if (alive) {
          setBlobUrl(null);
          setLoadStatus("error");
        }
      });

    return () => {
      alive = false;
      if (allocatedUrl) {
        URL.revokeObjectURL(allocatedUrl);
      }
    };
  }, [doc, sourceId]);

  const canDelete = Boolean(currentBlock && !doc.readonly);

  const handleDelete = useCallback(() => {
    if (!currentBlock || doc.readonly) return;
    const nextNeighbor =
      imageBlocks[currentIndex + 1] ?? imageBlocks[currentIndex - 1] ?? null;
    doc.deleteBlock(currentBlock);
    if (nextNeighbor) {
      setCurrentBlockId(nextNeighbor.id);
    } else {
      onClose();
    }
  }, [currentBlock, currentIndex, doc, imageBlocks, onClose]);

  if (!currentBlock || !blobUrl) {
    return (
      <Box
        data-testid="image-preview-modal"
        data-myoxus-ui-role="media-lightbox"
      >
        <Box
          data-myoxus-ui-role="media-lightbox-dismiss-layer"
          onClick={onClose}
        />
        <MediaLightboxCloseButton
          data-testid="image-preview-close-button"
          aria-label={t["com.myoxus.peek-view-controls.close"]()}
          tooltip={t["com.myoxus.peek-view-controls.close"]()}
          onClick={onClose}
        />
        <Box data-myoxus-ui-role="media-lightbox-stage">
          {loadStatus === "loading" ? (
            <Loading size={24} />
          ) : (
            <MyoxusText typographySlot="body-small">
              {t["com.myoxus.common.preview-unavailable"]()}
            </MyoxusText>
          )}
        </Box>
      </Box>
    );
  }

  const slide: ImagePreviewSlide = {
    index: currentIndex,
    url: blobUrl,
    caption: currentBlock.props.caption || undefined,
    previous:
      currentIndex > 0
        ? () => setCurrentBlockId(imageBlocks[currentIndex - 1].id)
        : undefined,
    next:
      currentIndex < imageBlocks.length - 1
        ? () => setCurrentBlockId(imageBlocks[currentIndex + 1].id)
        : undefined,
    onDelete: canDelete ? handleDelete : undefined,
  };

  return (
    <GenericImagePreviewModal
      image={slide}
      total={imageBlocks.length}
      onClose={onClose}
    />
  );
}
