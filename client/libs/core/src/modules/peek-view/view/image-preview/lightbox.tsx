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

export interface GenericImagePreviewModalProps {
  readonly image: ImagePreviewSlide;
  readonly total: number;
  readonly onClose: () => void;
}

/**
 * Full-screen image lightbox built on `@myoxus/ui-facade` `ToolbarSurface` and
 * `MediaLightboxCloseButton`, supporting zoom, 90-degree rotation, localized
 * clipboard feedback, download, keyboard navigation, and optional deletion.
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
  const imageRef = useRef<HTMLImageElement | null>(null);

  useEffect(() => {
    setScale(1);
    setFitScale(1);
    setNaturalSize(null);
    setRotation(0);
    setFitMode(true);
  }, [image.index, image.url]);

  const computeViewportFitScale = useCallback(
    (naturalWidth: number, naturalHeight: number) => {
      if (naturalWidth <= 0 || naturalHeight <= 0) return 1;
      const maxWidth = window.innerWidth * 0.8;
      const maxHeight = window.innerHeight * 0.72;
      const ratio = Math.min(
        maxWidth / naturalWidth,
        maxHeight / naturalHeight,
      );
      return clampScale(Math.min(2.5, ratio));
    },
    [],
  );

  const handleImageLoad = useCallback(() => {
    const img = imageRef.current;
    if (!img || img.naturalWidth <= 0 || img.naturalHeight <= 0) return;
    setNaturalSize({ width: img.naturalWidth, height: img.naturalHeight });
    const nextFit = computeViewportFitScale(
      img.naturalWidth,
      img.naturalHeight,
    );
    setFitScale(nextFit);
    setScale(nextFit);
    setFitMode(true);
  }, [computeViewportFitScale]);

  const zoomIn = useCallback(() => {
    setFitMode(false);
    setScale((prev) => clampScale(prev + ZOOM_STEP));
  }, []);

  const zoomOut = useCallback(() => {
    setFitMode(false);
    setScale((prev) => clampScale(prev - ZOOM_STEP));
  }, []);

  const resetScale = useCallback(() => {
    setFitMode(true);
    setScale(fitScale);
  }, [fitScale]);

  const rotateImage = useCallback(() => {
    setRotation((prev) => (prev + 90) % 360);
  }, []);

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

    document.addEventListener("keyup", handleKeyUp);
    document.addEventListener("copy", handleCopy);
    return () => {
      document.removeEventListener("keyup", handleKeyUp);
      document.removeEventListener("copy", handleCopy);
    };
  }, [copyImage, image]);

  const isZoomedLarger = !fitMode && scale > fitScale;
  const hasMultiple = total > 1;
  const percentLabel = `${Math.round(scale * 100)}%`;

  const imageStyle = useMemo(() => {
    const style: CSSProperties = {};
    if (naturalSize) {
      style.width = Math.round(naturalSize.width * scale);
      style.height = Math.round(naturalSize.height * scale);
    } else if (scale !== 1) {
      style.transform = `scale(${scale})`;
    }
    if (rotation !== 0) {
      style.transform = style.transform
        ? `${style.transform} rotate(${rotation}deg)`
        : `rotate(${rotation}deg)`;
      style.transition = "transform 120ms ease";
    }
    return Object.keys(style).length > 0 ? style : undefined;
  }, [naturalSize, rotation, scale]);

  return (
    <Box
      bg="var(--myoxus-background-primary-color)"
      data-testid="image-preview-modal"
      data-myoxus-ui-role="media-lightbox"
    >
      <Box
        data-myoxus-ui-role="media-lightbox-dismiss-layer"
        onClick={onClose}
      />

      <MediaLightboxCloseButton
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
              draggable={false}
              onLoad={handleImageLoad}
              style={imageStyle}
            />
            {image.caption ? (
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

      <Stack align="center" data-myoxus-ui-role="media-lightbox-bottom">
        <ToolbarSurface
          compact
          justify="center"
          placement="bottom-overlay"
          data-myoxus-ui-role="media-lightbox-toolbar"
        >
          {hasMultiple ? (
            <>
              <IconButton
                variant="plain"
                icon={<ArrowLeftSmallIcon />}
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
            aria-label={t["com.myoxus.editor.zoom.fit-to-screen"]()}
            tooltip={t["com.myoxus.editor.zoom.fit-to-screen"]()}
            onClick={resetScale}
          />
          <IconButton
            variant="plain"
            icon={<MinusIcon />}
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
            aria-label={t["com.myoxus.attachment.download"]()}
            tooltip={t["com.myoxus.attachment.download"]()}
            onClick={downloadImage}
          />
          <IconButton
            variant="plain"
            icon={<CopyIcon />}
            aria-label={t["com.myoxus.media-lightbox.copy-to-clipboard"]()}
            tooltip={t["com.myoxus.media-lightbox.copy-to-clipboard"]()}
            onClick={() => void copyImage()}
          />
          {image.onDelete ? (
            <IconButton
              variant="plain"
              icon={<DeleteIcon />}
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
 * store without SWR, managing object URLs cleanly across slide transitions.
 */
export function ImagePreviewPeekView({
  doc,
  blockId,
  onClose,
}: ImagePreviewPeekViewProps) {
  const [currentBlockId, setCurrentBlockId] = useState(blockId);
  const [revision, setRevision] = useState(0);
  const [blobUrl, setBlobUrl] = useState<string | null>(null);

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
      return;
    }

    let alive = true;
    let allocatedUrl: string | null = null;

    void doc.blobSync
      .get(sourceId)
      .then((blob) => {
        if (!alive || !blob) return;
        allocatedUrl = URL.createObjectURL(blob);
        setBlobUrl(allocatedUrl);
      })
      .catch((error) => {
        console.error("Failed to load image blob for lightbox", error);
        if (alive) setBlobUrl(null);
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
    return null;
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
