// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { BrokenImageIcon, LinkIcon } from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import { Badge, MyoxusText } from "@myoxus/ui-facade";
import {
  getParagraphDelta,
  getParagraphYText,
  sanitizeWordUrl,
  type WordDocTextDeltaOp,
} from "@virgultum/content/word-doc";
import {
  deleteWordImage,
  getWordImage,
  updateWordImage,
  WORD_DOC_MAX_DRAWING_PT,
  WORD_DOC_MIN_DRAWING_PT,
  type WordDocImageObject,
} from "@virgultum/content/word-doc/image-ops";
import {
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type * as Y from "yjs";

import {
  sniffSafeImageBytes,
  validateSafeSvgBytes,
} from "../insert-groups/image";
import type { WordDocInlineObjectViewProps } from "./index";

type CssVarsStyle = CSSProperties & Record<`--${string}`, string | number>;
type ResizeHandleCorner = "nw" | "ne" | "sw" | "se" | "e" | "s";

const PX_TO_PT = 72 / 96;
const KEYBOARD_RESIZE_STEP_PT = 6;

function escapeAttrValue(raw: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(raw);
  }
  return raw.replace(/["\\]/g, "\\$&");
}

function clampDimPt(value: number): number {
  if (!Number.isFinite(value)) return WORD_DOC_MIN_DRAWING_PT;
  return Math.max(
    WORD_DOC_MIN_DRAWING_PT,
    Math.min(WORD_DOC_MAX_DRAWING_PT, value),
  );
}

/**
 * Validate and encode a single- or multi-segment workspace blob key per path
 * segment (rejecting empty, `.`, or `..` segments).
 */
export function encodeBlobPathSegments(rawKey: string): string | null {
  const trimmed = rawKey.trim();
  if (!trimmed || trimmed.startsWith("/") || trimmed.endsWith("/")) {
    return null;
  }
  const segments = trimmed.split("/");
  const encoded: string[] = [];
  for (const seg of segments) {
    if (!seg || seg === "." || seg === "..") return null;
    encoded.push(encodeURIComponent(seg));
  }
  return encoded.join("/");
}

/**
 * Resolve the live UTF-16 offset of an inline object embed in `para.text`,
 * guarding against stale prop offsets after concurrent remote edits.
 */
export function findLiveEmbedOffset(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  objId: string,
  fallbackOffset: number,
): {
  readonly offset: number;
  readonly textLength: number;
  readonly found: boolean;
} {
  const ytext = getParagraphYText(ydoc, storyId, blockId);
  if (!ytext) return { offset: 0, textLength: 0, found: false };
  let cursor = 0;
  for (const op of ytext.toDelta() as WordDocTextDeltaOp[]) {
    if (typeof op.insert === "string") {
      cursor += op.insert.length;
    } else if (
      op.insert &&
      typeof op.insert === "object" &&
      "objId" in op.insert &&
      op.insert.objId === objId
    ) {
      return { offset: cursor, textLength: ytext.length, found: true };
    } else {
      cursor += 1;
    }
  }
  return {
    offset: Math.max(0, Math.min(ytext.length, fallbackOffset)),
    textLength: ytext.length,
    found: false,
  };
}

/**
 * Read the sanitized hyperlink and tooltip attached to an inline object embed.
 */
export function readObjectEmbedLink(
  delta: readonly WordDocTextDeltaOp[],
  objId: string,
): { readonly link: string | null; readonly tooltip: string | null } {
  for (const op of delta) {
    if (
      op.insert &&
      typeof op.insert === "object" &&
      "objId" in op.insert &&
      op.insert.objId === objId
    ) {
      const rawLink =
        typeof op.attributes?.link === "string" ? op.attributes.link : null;
      const checked = rawLink ? sanitizeWordUrl(rawLink) : null;
      return {
        link: checked?.ok ? checked.href : null,
        tooltip:
          typeof op.attributes?.linkTooltip === "string"
            ? op.attributes.linkTooltip
            : null,
      };
    }
  }
  return { link: null, tooltip: null };
}

/**
 * Open a sanitized drawing hyperlink safely: `#bookmark` lookups stay strictly
 * scoped to the active Word canvas (never host chrome), `mailto:` uses a
 * detached anchor click (no blank popup tab), and `http(s):` opens with
 * `noopener,noreferrer`.
 */
export function openSafeWordDrawingLink(
  link: string,
  sourceEl: HTMLElement | null,
): void {
  const checked = sanitizeWordUrl(link);
  if (!checked.ok) return;
  const href = checked.href;
  if (href.startsWith("#")) {
    const bookmarkName = href.slice(1);
    if (!bookmarkName) return;
    const canvas =
      sourceEl?.closest<HTMLElement>(
        '[data-testid="word-doc-canvas-scroll"]',
      ) ??
      document.querySelector<HTMLElement>(
        '[data-testid="word-doc-canvas-scroll"]',
      );
    if (!canvas) return;
    const needle = bookmarkName.toLowerCase();
    const escaped = escapeAttrValue(bookmarkName);
    let target: HTMLElement | null = null;
    for (const candidate of canvas.querySelectorAll<HTMLElement>(
      "[data-word-bookmark]",
    )) {
      if (candidate.dataset.wordBookmark?.toLowerCase() === needle) {
        target = candidate;
        break;
      }
    }
    if (!target) {
      target = canvas.querySelector<HTMLElement>(`[id="${escaped}"]`);
    }
    target?.scrollIntoView({ behavior: "smooth", block: "center" });
    return;
  }
  if (href.toLowerCase().startsWith("mailto:")) {
    const anchor = document.createElement("a");
    anchor.href = href;
    anchor.rel = "noopener noreferrer";
    anchor.click();
    return;
  }
  window.open(href, "_blank", "noopener,noreferrer");
}

async function fetchAuthenticatedMediaBlob(
  url: string,
  signal: AbortSignal,
  requireSafeSvg = true,
): Promise<Blob | null> {
  const response = await fetch(url, {
    method: "GET",
    credentials: "include",
    signal,
  });
  if (!response.ok) return null;
  const buf = await response.arrayBuffer();
  signal.throwIfAborted();
  const bytes = new Uint8Array(buf);
  const sniffed = sniffSafeImageBytes(bytes);
  if (!sniffed) return null;
  if (sniffed.kind === "svg" && requireSafeSvg) {
    const validated = validateSafeSvgBytes(bytes);
    if (!validated) return null;
    const copy = new Uint8Array(validated.svgBytes.byteLength);
    copy.set(validated.svgBytes);
    return new Blob([copy], { type: "image/svg+xml" });
  }
  return new Blob([bytes], { type: sniffed.mime });
}

interface BlobReaderEngine {
  readonly engine: {
    readonly blob: {
      get(
        key: string,
      ): Promise<{ readonly data: Uint8Array; readonly mime?: string } | null>;
    };
  };
}

/**
 * Resolve a safe browser `blob:` object URL for a Word image (workspace blob,
 * sanitized server SVG/raster package media, or server-rendered OLE preview).
 * Never injects inline `<svg>` or external URLs into the DOM.
 */
async function resolveWordImageBlob(
  image: WordDocImageObject,
  workspace: BlobReaderEngine | undefined,
  workspaceId: string | undefined,
  docId: string | undefined,
  signal: AbortSignal,
): Promise<Blob | null> {
  const ws = workspaceId ? encodeURIComponent(workspaceId) : null;
  const doc = docId ? encodeURIComponent(docId) : null;

  // 1. Embedded OLE preview (e.g. WMF/EMF metafile) uses the server preview
  //    route which renders metafiles to PNG and streams safe rasters/SVGs.
  if (image.oleRef && ws && doc) {
    const oleBlob = await fetchAuthenticatedMediaBlob(
      `/api/workspaces/${ws}/docs/${doc}/word-graphics/${encodeURIComponent(image.oleRef)}/preview`,
      signal,
    ).catch(() => null);
    if (signal.aborted) return null;
    if (oleBlob) return oleBlob;
  }

  // 2. Imported `.docx` SVG pair -> server-sanitized SVG with `CSP: sandbox`.
  if (image.packageSvgMediaKey && ws && doc) {
    const pkgSvg = await fetchAuthenticatedMediaBlob(
      `/api/workspaces/${ws}/docs/${doc}/word-media/${encodeURIComponent(image.packageSvgMediaKey)}`,
      signal,
    ).catch(() => null);
    if (signal.aborted) return null;
    if (pkgSvg) return pkgSvg;
  }

  // 3. Workspace-uploaded SVG pair -> validated & rendered strictly via `<img src="blob:...">`.
  if (image.svgBlobKey) {
    const localSvg = workspace
      ? await workspace.engine.blob.get(image.svgBlobKey).catch(() => null)
      : null;
    if (signal.aborted) return null;
    if (localSvg?.data && localSvg.data.byteLength > 0) {
      const validated = validateSafeSvgBytes(localSvg.data);
      if (validated) {
        const copy = new Uint8Array(validated.svgBytes.byteLength);
        copy.set(validated.svgBytes);
        return new Blob([copy], { type: "image/svg+xml" });
      }
    }
    const encodedSvgKey = encodeBlobPathSegments(image.svgBlobKey);
    if (ws && encodedSvgKey) {
      const remoteSvg = await fetchAuthenticatedMediaBlob(
        `/api/workspaces/${ws}/blobs/${encodedSvgKey}`,
        signal,
      ).catch(() => null);
      if (signal.aborted) return null;
      if (remoteSvg) return remoteSvg;
    }
  }

  // 4. Workspace raster blob (`blobKey`).
  if (image.blobKey) {
    const localRaster = workspace
      ? await workspace.engine.blob.get(image.blobKey).catch(() => null)
      : null;
    if (signal.aborted) return null;
    if (localRaster?.data && localRaster.data.byteLength > 0) {
      const sniffed = sniffSafeImageBytes(localRaster.data);
      if (sniffed && sniffed.kind === "raster") {
        const copy = new Uint8Array(localRaster.data.byteLength);
        copy.set(localRaster.data);
        return new Blob([copy], { type: sniffed.mime });
      }
      if (sniffed?.kind === "svg") {
        const validated = validateSafeSvgBytes(localRaster.data);
        if (validated) {
          const copy = new Uint8Array(validated.svgBytes.byteLength);
          copy.set(validated.svgBytes);
          return new Blob([copy], { type: "image/svg+xml" });
        }
      }
    }
    const encodedKey = encodeBlobPathSegments(image.blobKey);
    if (ws && encodedKey) {
      const remoteRaster = await fetchAuthenticatedMediaBlob(
        `/api/workspaces/${ws}/blobs/${encodedKey}`,
        signal,
      ).catch(() => null);
      if (signal.aborted) return null;
      if (remoteRaster) return remoteRaster;
    }
  }

  // 5. Imported `.docx` package raster/SVG media (`packageMediaKey`).
  if (image.packageMediaKey && ws && doc) {
    const pkgMedia = await fetchAuthenticatedMediaBlob(
      `/api/workspaces/${ws}/docs/${doc}/word-media/${encodeURIComponent(image.packageMediaKey)}`,
      signal,
    ).catch(() => null);
    if (signal.aborted) return null;
    if (pkgMedia) return pkgMedia;
  }

  return null;
}

/**
 * Compute aspect-locked `(w, h)` within `[WORD_DOC_MIN_DRAWING_PT, WORD_DOC_MAX_DRAWING_PT]`
 * so secondary-axis clamping never distorts the image's aspect ratio.
 */
function computeAspectLockedSize(
  primaryAxis: "w" | "h",
  desiredPrimary: number,
  aspect: number,
): { readonly w: number; readonly h: number } {
  const safeAspect = Number.isFinite(aspect) && aspect > 0 ? aspect : 1;
  if (primaryAxis === "w") {
    const minW = Math.max(
      WORD_DOC_MIN_DRAWING_PT,
      WORD_DOC_MIN_DRAWING_PT * safeAspect,
    );
    const maxW = Math.min(
      WORD_DOC_MAX_DRAWING_PT,
      WORD_DOC_MAX_DRAWING_PT * safeAspect,
    );
    const w =
      Math.round(Math.max(minW, Math.min(maxW, desiredPrimary)) * 2) / 2;
    const h = Math.round(clampDimPt(w / safeAspect) * 2) / 2;
    return { w: clampDimPt(w), h };
  }
  const minH = Math.max(
    WORD_DOC_MIN_DRAWING_PT,
    WORD_DOC_MIN_DRAWING_PT / safeAspect,
  );
  const maxH = Math.min(
    WORD_DOC_MAX_DRAWING_PT,
    WORD_DOC_MAX_DRAWING_PT / safeAspect,
  );
  const h = Math.round(Math.max(minH, Math.min(maxH, desiredPrimary)) * 2) / 2;
  const w = Math.round(clampDimPt(h * safeAspect) * 2) / 2;
  return { w, h: clampDimPt(h) };
}

/**
 * Interactive inline & floating WordCraft Image renderer (`WD-08b-2`).
 *
 * Streams workspace blobs, server-sanitized package media/SVGs, and OLE
 * previews strictly through `blob:` object URLs inside `<img>` (never inline
 * `<svg>`), supports aspect-locked pointer/keyboard resize, non-destructive
 * OOXML crop (`a:srcRect`), quarter-turn-aware rotation/flip transforms,
 * floating wrap layout, drawing hyperlinks, and keyboard deletion with SVG
 * pointer pruning.
 */
export function WordDocImageView({
  session,
  storyId,
  blockId,
  offset,
  objId,
  readonly,
  selected,
  workspaceId,
  docId,
  onSelectObject,
}: WordDocInlineObjectViewProps) {
  const t = useI18n();
  const workspaceService = useServiceOptional(WorkspaceService);
  const workspaceInstance = workspaceService?.workspace as
    BlobReaderEngine | undefined;
  const figureRef = useRef<HTMLSpanElement>(null);
  const resizeCleanupRef = useRef<(() => void) | null>(null);
  const justResizedRef = useRef(false);
  const justResizedTimerRef = useRef<number | null>(null);

  const [sessionTick, setSessionTick] = useState(0);
  const [objectUrl, setObjectUrl] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadFailed, setLoadFailed] = useState(false);
  const [liveSize, setLiveSize] = useState<{
    readonly w: number;
    readonly h: number;
  } | null>(null);

  const isReadonly = readonly || session.readonly;

  useEffect(() => {
    return session.subscribe(() => {
      setSessionTick((v) => v + 1);
    });
  }, [session]);

  useEffect(() => {
    return () => {
      resizeCleanupRef.current?.();
      resizeCleanupRef.current = null;
      if (justResizedTimerRef.current !== null) {
        window.clearTimeout(justResizedTimerRef.current);
        justResizedTimerRef.current = null;
      }
    };
  }, []);

  const image = useMemo(() => {
    void sessionTick;
    return getWordImage(session.ydoc, objId);
  }, [objId, session.ydoc, sessionTick]);

  const { link, tooltip: linkTooltip } = useMemo(() => {
    void sessionTick;
    const delta = getParagraphDelta(session.ydoc, storyId, blockId);
    return readObjectEmbedLink(delta, objId);
  }, [blockId, objId, session.ydoc, sessionTick, storyId]);

  const sourceFingerprint = image
    ? [
        image.oleRef ?? "",
        image.packageSvgMediaKey ?? "",
        image.svgBlobKey ?? "",
        image.blobKey ?? "",
        image.packageMediaKey ?? "",
        workspaceId ?? "",
        docId ?? "",
      ].join("|")
    : "";

  useEffect(() => {
    if (!image) {
      setObjectUrl(null);
      setLoading(false);
      setLoadFailed(false);
      return;
    }
    const controller = new AbortController();
    let allocatedUrl: string | null = null;
    setObjectUrl(null);
    setLoading(true);
    setLoadFailed(false);

    void resolveWordImageBlob(
      image,
      workspaceInstance,
      workspaceId,
      docId,
      controller.signal,
    )
      .then((blob) => {
        if (controller.signal.aborted) return;
        if (!blob) {
          setObjectUrl(null);
          setLoading(false);
          setLoadFailed(true);
          return;
        }
        allocatedUrl = URL.createObjectURL(blob);
        setObjectUrl(allocatedUrl);
        setLoading(false);
        setLoadFailed(false);
      })
      .catch(() => {
        if (controller.signal.aborted) return;
        setObjectUrl(null);
        setLoading(false);
        setLoadFailed(true);
      });

    return () => {
      controller.abort();
      if (allocatedUrl) {
        URL.revokeObjectURL(allocatedUrl);
      }
    };
    // Depend on stable media-source fingerprint and workspace instance so
    // geometry/crop edits never refetch or flicker the loaded image blob.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sourceFingerprint, workspaceInstance]);

  const selectThisImage = useCallback(
    (preserveHandleFocus = false) => {
      if (
        !preserveHandleFocus &&
        figureRef.current &&
        typeof document !== "undefined" &&
        document.activeElement !== figureRef.current
      ) {
        figureRef.current.focus({ preventScroll: true });
      }
      window.getSelection()?.removeAllRanges();
      onSelectObject?.(objId);
    },
    [objId, onSelectObject],
  );

  const handleClick = (event: ReactMouseEvent<HTMLSpanElement>) => {
    event.stopPropagation();
    if (justResizedRef.current) {
      justResizedRef.current = false;
      return;
    }
    if (link && (event.ctrlKey || event.metaKey || isReadonly)) {
      event.preventDefault();
      openSafeWordDrawingLink(link, figureRef.current);
      return;
    }
    selectThisImage();
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLSpanElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      const live = findLiveEmbedOffset(
        session.ydoc,
        storyId,
        blockId,
        objId,
        offset,
      );
      const afterOffset = Math.min(live.textLength, live.offset + 1);
      const storyRoot = figureRef.current?.closest<HTMLElement>(
        "[data-word-story-root]",
      );
      storyRoot?.focus({ preventScroll: true });
      session.commitSelection({
        kind: "text",
        storyId,
        anchor: { blockId, offset: afterOffset },
        focus: { blockId, offset: afterOffset },
      });
      return;
    }

    if (!isReadonly && (event.key === "Delete" || event.key === "Backspace")) {
      event.preventDefault();
      event.stopPropagation();
      const live = findLiveEmbedOffset(
        session.ydoc,
        storyId,
        blockId,
        objId,
        offset,
      );
      const removed = deleteWordImage(
        session.ydoc,
        storyId,
        blockId,
        objId,
        session.localOrigin,
      );
      if (removed) {
        const afterLen =
          getParagraphYText(session.ydoc, storyId, blockId)?.length ?? 0;
        const targetOffset = Math.max(0, Math.min(afterLen, live.offset));
        const storyRoot = figureRef.current?.closest<HTMLElement>(
          "[data-word-story-root]",
        );
        storyRoot?.focus({ preventScroll: true });
        session.commitSelection({
          kind: "text",
          storyId,
          anchor: { blockId, offset: targetOffset },
          focus: { blockId, offset: targetOffset },
        });
      }
    }
  };

  const startResize = (
    corner: ResizeHandleCorner,
    event: ReactPointerEvent<HTMLSpanElement>,
  ) => {
    if (isReadonly || !image || event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    selectThisImage(true);
    resizeCleanupRef.current?.();

    const startX = event.clientX;
    const startY = event.clientY;
    const rawZoom =
      typeof window !== "undefined"
        ? Number.parseFloat(
            window
              .getComputedStyle(event.currentTarget)
              .getPropertyValue("--word-zoom")
              .trim(),
          )
        : 1;
    const zoom =
      Number.isFinite(rawZoom) && rawZoom >= 0.25 && rawZoom <= 4 ? rawZoom : 1;
    const initW = image.w;
    const initH = image.h;
    const aspect = initH > 0 ? initW / initH : 1;
    const quarterTurn = image.float.rot === 90 || image.float.rot === 270;
    let latestW = initW;
    let latestH = initH;
    let moved = false;

    setLiveSize({ w: initW, h: initH });

    const onMove = (moveEvent: PointerEvent) => {
      const dxPt = ((moveEvent.clientX - startX) * PX_TO_PT) / zoom;
      const dyPt = ((moveEvent.clientY - startY) * PX_TO_PT) / zoom;
      if (Math.abs(dxPt) >= 0.5 || Math.abs(dyPt) >= 0.5) {
        moved = true;
      }
      const signX = corner === "nw" || corner === "sw" ? -1 : 1;
      const signY = corner === "nw" || corner === "ne" ? -1 : 1;
      // Map screen drag axes back to unrotated `(w, h)` when rotated 90°/270°.
      const deltaW = quarterTurn ? signY * dyPt : signX * dxPt;
      const deltaH = quarterTurn ? signX * dxPt : signY * dyPt;

      if (corner === "e") {
        if (quarterTurn) {
          latestW = initW;
          latestH = Math.round(clampDimPt(initH + dxPt) * 2) / 2;
        } else {
          latestW = Math.round(clampDimPt(initW + dxPt) * 2) / 2;
          latestH = initH;
        }
      } else if (corner === "s") {
        if (quarterTurn) {
          latestW = Math.round(clampDimPt(initW + dyPt) * 2) / 2;
          latestH = initH;
        } else {
          latestW = initW;
          latestH = Math.round(clampDimPt(initH + dyPt) * 2) / 2;
        }
      } else {
        const rawW = clampDimPt(initW + deltaW);
        const rawH = clampDimPt(initH + deltaH);
        const lockAspect = !moveEvent.shiftKey;
        if (lockAspect && aspect > 0) {
          const wDeltaRatio = Math.abs(rawW - initW) / Math.max(initW, 1);
          const hDeltaRatio = Math.abs(rawH - initH) / Math.max(initH, 1);
          const next =
            wDeltaRatio >= hDeltaRatio
              ? computeAspectLockedSize("w", rawW, aspect)
              : computeAspectLockedSize("h", rawH, aspect);
          latestW = next.w;
          latestH = next.h;
        } else {
          latestW = Math.round(rawW * 2) / 2;
          latestH = Math.round(rawH * 2) / 2;
        }
      }

      setLiveSize({ w: latestW, h: latestH });
    };

    const finish = (commit: boolean) => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      resizeCleanupRef.current = null;
      setLiveSize(null);
      if (moved) {
        justResizedRef.current = true;
        if (justResizedTimerRef.current !== null) {
          window.clearTimeout(justResizedTimerRef.current);
        }
        // Clear in a macrotask so the post-`pointerup` `click` event sees
        // `justResizedRef.current === true` and never follows a drawing link.
        justResizedTimerRef.current = window.setTimeout(() => {
          justResizedTimerRef.current = null;
          justResizedRef.current = false;
        }, 0);
      }
      if (
        commit &&
        (Math.abs(latestW - initW) >= 0.5 || Math.abs(latestH - initH) >= 0.5)
      ) {
        updateWordImage(session.ydoc, objId, {
          widthPt: latestW,
          heightPt: latestH,
          lockAspectRatio: false,
          origin: session.localOrigin,
        });
      }
    };

    const onUp = () => finish(true);
    const onCancel = () => finish(false);

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    resizeCleanupRef.current = () => finish(false);
  };

  const handleKeyboardResize = (event: ReactKeyboardEvent<HTMLSpanElement>) => {
    if (isReadonly || !image) return;
    const step = KEYBOARD_RESIZE_STEP_PT;
    const aspect = image.h > 0 ? image.w / image.h : 1;
    if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
      event.preventDefault();
      event.stopPropagation();
      const delta = event.key === "ArrowRight" ? step : -step;
      const desiredW = clampDimPt(Math.round((image.w + delta) * 2) / 2);
      if (!event.shiftKey) {
        const next = computeAspectLockedSize("w", desiredW, aspect);
        updateWordImage(session.ydoc, objId, {
          widthPt: next.w,
          heightPt: next.h,
          lockAspectRatio: false,
          origin: session.localOrigin,
        });
      } else {
        updateWordImage(session.ydoc, objId, {
          widthPt: desiredW,
          lockAspectRatio: false,
          origin: session.localOrigin,
        });
      }
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      event.stopPropagation();
      const delta = event.key === "ArrowDown" ? step : -step;
      const desiredH = clampDimPt(Math.round((image.h + delta) * 2) / 2);
      if (!event.shiftKey) {
        const next = computeAspectLockedSize("h", desiredH, aspect);
        updateWordImage(session.ydoc, objId, {
          widthPt: next.w,
          heightPt: next.h,
          lockAspectRatio: false,
          origin: session.localOrigin,
        });
      } else {
        updateWordImage(session.ydoc, objId, {
          heightPt: desiredH,
          lockAspectRatio: false,
          origin: session.localOrigin,
        });
      }
    }
  };

  if (!image) return null;

  const displayW = liveSize?.w ?? image.w;
  const displayH = liveSize?.h ?? image.h;
  const rot = image.float.rot ?? 0;
  const isQuarterTurn = rot === 90 || rot === 270;
  const boxW = isQuarterTurn ? displayH : displayW;
  const boxH = isQuarterTurn ? displayW : displayH;

  const [cropL, cropT, cropR, cropB] = image.crop;
  const visW = Math.max(0.05, 1 - cropL - cropR);
  const visH = Math.max(0.05, 1 - cropT - cropB);

  const transforms: string[] = [];
  if (isQuarterTurn) transforms.push("translate(-50%, -50%)");
  if (rot) transforms.push(`rotate(${rot}deg)`);
  if (image.float.flipH) transforms.push("scaleX(-1)");
  if (image.float.flipV) transforms.push("scaleY(-1)");

  const wrapMode = image.float.wrap;
  const floatAlign =
    image.float.hAlign === "end"
      ? "end"
      : image.float.hAlign === "center"
        ? "center"
        : "start";

  const figureStyle: CssVarsStyle = {
    "--word-img-w": `${boxW}pt`,
    "--word-img-aspect": `${boxW} / ${boxH}`,
    "--word-img-dist-x": `${Math.max(0, image.float.dist || 6)}pt`,
    "--word-img-dist-t": `${Math.max(0, image.float.distTop || 4)}pt`,
    "--word-img-dist-b": `${Math.max(0, image.float.distBottom || 4)}pt`,
  };

  const viewportStyle: CSSProperties = isQuarterTurn
    ? {
        top: "50%",
        left: "50%",
        right: "auto",
        bottom: "auto",
        width: `${(displayW / Math.max(boxW, 1)) * 100}%`,
        height: `${(displayH / Math.max(boxH, 1)) * 100}%`,
        transform: transforms.join(" "),
      }
    : {
        inset: 0,
        ...(transforms.length > 0 ? { transform: transforms.join(" ") } : {}),
      };

  // Use `position: relative; left / top` (not `marginTop`) because CSS
  // percentage `top` resolves against containing block height whereas
  // `margin-top` always resolves against width.
  const imgStyle: CSSProperties = {
    width: `${(1 / visW) * 100}%`,
    height: `${(1 / visH) * 100}%`,
    left: `${-(cropL / visW) * 100}%`,
    top: `${-(cropT / visH) * 100}%`,
  };

  const isDecorative = Boolean(image.float.alt?.decorative);
  const altText = isDecorative
    ? ""
    : image.alt || image.float.alt?.text || image.float.alt?.title || "";
  const ariaLabel =
    altText ||
    image.float.alt?.title ||
    t["com.myoxus.word-doc.object.image"]();
  const isSvgSource = Boolean(image.packageSvgMediaKey || image.svgBlobKey);

  return (
    <span
      ref={figureRef}
      className="word-doc-image-frame"
      contentEditable={false}
      tabIndex={0}
      role="figure"
      aria-label={ariaLabel}
      style={figureStyle}
      data-word-obj-id={objId}
      data-word-obj-type="image"
      data-wrap-mode={wrapMode}
      data-float-align={floatAlign}
      data-svg-paired={isSvgSource ? "true" : undefined}
      data-ole-preserved={image.oleRef ? "true" : undefined}
      data-selected={selected ? "true" : undefined}
      data-testid={`word-doc-image-${objId}`}
      onMouseDown={(event) => {
        if (event.button !== 0 && event.button !== 2) return;
        event.stopPropagation();
        if (
          event.target instanceof Element &&
          event.target.closest(".word-doc-image-handle")
        ) {
          return;
        }
        selectThisImage();
      }}
      onPointerUp={(event) => {
        event.stopPropagation();
      }}
      onClick={handleClick}
      onKeyDown={handleKeyDown}
    >
      <span className="word-doc-image-viewport" style={viewportStyle}>
        {objectUrl && !loadFailed ? (
          <img
            className="word-doc-image-el"
            src={objectUrl}
            alt={altText}
            draggable={false}
            style={imgStyle}
            onError={() => setLoadFailed(true)}
          />
        ) : loading ? (
          <span
            className="word-doc-image-loading"
            data-testid="word-doc-image-loading"
            aria-busy="true"
          />
        ) : (
          <span
            className="word-doc-image-fallback"
            data-testid="word-doc-image-fallback"
          >
            <BrokenImageIcon aria-hidden="true" />
            <MyoxusText typographySlot="caption" tone="secondary">
              {altText || t["com.myoxus.word-doc.image.load-error"]()}
            </MyoxusText>
          </span>
        )}
      </span>

      {image.oleRef ? (
        <span className="word-doc-image-badge" aria-hidden="true">
          <Badge tone="neutral" surface="floating">
            {t["com.myoxus.word-doc.image.preserved-badge"]({
              kind: t["com.myoxus.word-doc.image.kind.ole"](),
            })}
          </Badge>
        </span>
      ) : null}

      {link ? (
        <span
          className="word-doc-image-link-badge"
          title={linkTooltip ?? link}
          data-testid="word-doc-image-link-badge"
        >
          <LinkIcon aria-hidden="true" />
        </span>
      ) : null}

      {selected && !isReadonly ? (
        <>
          <span
            className="word-doc-image-handle"
            data-handle="nw"
            aria-hidden="true"
            onPointerDown={(e) => startResize("nw", e)}
          />
          <span
            className="word-doc-image-handle"
            data-handle="ne"
            aria-hidden="true"
            onPointerDown={(e) => startResize("ne", e)}
          />
          <span
            className="word-doc-image-handle"
            data-handle="sw"
            aria-hidden="true"
            onPointerDown={(e) => startResize("sw", e)}
          />
          <span
            className="word-doc-image-handle"
            data-handle="se"
            role="separator"
            tabIndex={0}
            aria-label={t["com.myoxus.word-doc.image.resize-handle"]()}
            aria-valuenow={Math.round(displayW)}
            aria-valuemin={WORD_DOC_MIN_DRAWING_PT}
            aria-valuemax={WORD_DOC_MAX_DRAWING_PT}
            data-testid="word-doc-image-resize-se"
            onPointerDown={(e) => startResize("se", e)}
            onKeyDown={handleKeyboardResize}
          />
          <span
            className="word-doc-image-handle"
            data-handle="e"
            aria-hidden="true"
            onPointerDown={(e) => startResize("e", e)}
          />
          <span
            className="word-doc-image-handle"
            data-handle="s"
            aria-hidden="true"
            onPointerDown={(e) => startResize("s", e)}
          />
        </>
      ) : null}
    </span>
  );
}
