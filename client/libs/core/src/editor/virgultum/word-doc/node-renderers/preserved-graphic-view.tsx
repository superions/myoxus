// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  ChartPanelIcon,
  DiagramIcon,
  ImagePanelIcon,
  LinkIcon,
} from "@myoxus/icons/react";
import { Badge, MyoxusText, Tooltip } from "@myoxus/ui-facade";
import { getParagraphDelta } from "@virgultum/content/word-doc";
import {
  clampDrawingDimensionPt,
  getWordGraphic,
  normalizeFloatPlacement,
} from "@virgultum/content/word-doc/image-ops";
import {
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  sniffSafeImageBytes,
  validateSafeSvgBytes,
} from "../insert-groups/image";
import {
  findLiveEmbedOffset,
  openSafeWordDrawingLink,
  readObjectEmbedLink,
} from "./image-view";
import type { WordDocInlineObjectViewProps } from "./index";

type CssVarsStyle = CSSProperties & Record<`--${string}`, string | number>;

/**
 * Resolve a localized display name for preserved Word graphic/drawing object
 * kinds (`chart`, `smartArt`, `ink`, `group`, or generic `graphic`).
 */
export function resolveGraphicKindLabel(
  t: ReturnType<typeof useI18n>,
  type: string | null | undefined,
  graphicKind: string | null | undefined,
): string {
  if (type === "group") {
    return t["com.myoxus.word-doc.image.kind.group"]();
  }
  const normalized = (graphicKind ?? "").toLowerCase();
  if (normalized.includes("chart")) {
    return t["com.myoxus.word-doc.image.kind.chart"]();
  }
  if (normalized.includes("smart")) {
    return t["com.myoxus.word-doc.image.kind.smartart"]();
  }
  if (normalized.includes("ink")) {
    return t["com.myoxus.word-doc.image.kind.ink"]();
  }
  return t["com.myoxus.word-doc.image.kind.graphic"]();
}

/**
 * Preview-backed renderer for preserved Word `Graphic` (Charts, SmartArt,
 * InkML), `Group` / Drawing Canvas, and opaque DrawingML objects (`WD-08b-2`).
 *
 * Fetches server-rendered PNG previews from
 * `GET /api/workspaces/{ws}/docs/{doc}/word-graphics/{graphicId}/preview`
 * whenever an `opaqueRef` or `oleRef` is present and renders strictly via
 * `<img src="blob:...">` while preserving the package payload untouched.
 */
export function WordDocPreservedGraphicView({
  session,
  storyId,
  blockId,
  offset,
  objId,
  objectData,
  readonly,
  selected,
  workspaceId,
  docId,
  onSelectObject,
}: WordDocInlineObjectViewProps) {
  const t = useI18n();
  const frameRef = useRef<HTMLSpanElement>(null);
  const [sessionTick, setSessionTick] = useState(0);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [loadFailed, setLoadFailed] = useState(false);

  const isReadonly = readonly || session.readonly;

  useEffect(() => {
    return session.subscribe(() => {
      setSessionTick((v) => v + 1);
    });
  }, [session]);

  const graphic = useMemo(() => {
    void sessionTick;
    return objectData.type === "graphic"
      ? getWordGraphic(session.ydoc, objId)
      : null;
  }, [objId, objectData.type, session.ydoc, sessionTick]);

  const { link, tooltip: linkTooltip } = useMemo(() => {
    void sessionTick;
    const delta = getParagraphDelta(session.ydoc, storyId, blockId);
    return readObjectEmbedLink(delta, objId);
  }, [blockId, objId, session.ydoc, sessionTick, storyId]);

  const widthPt = clampDrawingDimensionPt(
    graphic?.w ?? (typeof objectData.w === "number" ? objectData.w : 180),
    180,
  );
  const heightPt = clampDrawingDimensionPt(
    graphic?.h ?? (typeof objectData.h === "number" ? objectData.h : 120),
    120,
  );
  const floatPlacement = useMemo(
    () => graphic?.float ?? normalizeFloatPlacement(objectData.float),
    [graphic?.float, objectData.float],
  );

  const previewRefId =
    graphic?.opaqueRef ??
    (typeof objectData.opaqueRef === "string" && objectData.opaqueRef.trim()
      ? objectData.opaqueRef.trim()
      : typeof objectData.oleRef === "string" && objectData.oleRef.trim()
        ? objectData.oleRef.trim()
        : null);

  const graphicKind =
    graphic?.graphicKind ??
    (typeof objectData.graphicKind === "string"
      ? objectData.graphicKind
      : null);

  const kindLabel = resolveGraphicKindLabel(t, objectData.type, graphicKind);
  const altText =
    graphic?.alt ||
    (typeof objectData.alt === "string" && objectData.alt.trim()) ||
    (typeof objectData.name === "string" && objectData.name.trim()) ||
    (typeof objectData.text === "string" && objectData.text.trim()) ||
    "";

  const sourceFingerprint = `${previewRefId ?? ""}|${workspaceId ?? ""}|${docId ?? ""}`;

  useEffect(() => {
    if (!previewRefId || !workspaceId || !docId) {
      setPreviewUrl(null);
      setLoading(false);
      setLoadFailed(false);
      return;
    }

    const controller = new AbortController();
    let allocatedUrl: string | null = null;
    setPreviewUrl(null);
    setLoading(true);
    setLoadFailed(false);

    const url = `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}/word-graphics/${encodeURIComponent(previewRefId)}/preview`;

    void fetch(url, {
      method: "GET",
      credentials: "include",
      signal: controller.signal,
    })
      .then(async (res) => {
        if (!res.ok) return null;
        const buf = await res.arrayBuffer();
        controller.signal.throwIfAborted();
        const bytes = new Uint8Array(buf);
        const sniffed = sniffSafeImageBytes(bytes);
        if (!sniffed) return null;
        if (sniffed.kind === "svg") {
          const validated = validateSafeSvgBytes(bytes);
          if (!validated) return null;
          const copy = new Uint8Array(validated.svgBytes.byteLength);
          copy.set(validated.svgBytes);
          return new Blob([copy], { type: "image/svg+xml" });
        }
        return new Blob([bytes], { type: sniffed.mime });
      })
      .then((blob) => {
        if (controller.signal.aborted) return;
        if (!blob) {
          setPreviewUrl(null);
          setLoading(false);
          setLoadFailed(true);
          return;
        }
        allocatedUrl = URL.createObjectURL(blob);
        setPreviewUrl(allocatedUrl);
        setLoading(false);
        setLoadFailed(false);
      })
      .catch(() => {
        if (controller.signal.aborted) return;
        setPreviewUrl(null);
        setLoading(false);
        setLoadFailed(true);
      });

    return () => {
      controller.abort();
      if (allocatedUrl) {
        URL.revokeObjectURL(allocatedUrl);
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sourceFingerprint]);

  const selectThisGraphic = useCallback(() => {
    if (
      frameRef.current &&
      typeof document !== "undefined" &&
      document.activeElement !== frameRef.current
    ) {
      frameRef.current.focus({ preventScroll: true });
    }
    window.getSelection()?.removeAllRanges();
    onSelectObject?.(objId);
  }, [objId, onSelectObject]);

  const handleClick = (event: ReactMouseEvent<HTMLSpanElement>) => {
    event.stopPropagation();
    if (link && (event.ctrlKey || event.metaKey || isReadonly)) {
      event.preventDefault();
      openSafeWordDrawingLink(link, frameRef.current);
      return;
    }
    selectThisGraphic();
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
      const storyRoot = frameRef.current?.closest<HTMLElement>(
        "[data-word-story-root]",
      );
      storyRoot?.focus({ preventScroll: true });
      session.commitSelection({
        kind: "text",
        storyId,
        anchor: { blockId, offset: afterOffset },
        focus: { blockId, offset: afterOffset },
      });
    }
  };

  const floatAlign =
    floatPlacement.hAlign === "end"
      ? "end"
      : floatPlacement.hAlign === "center"
        ? "center"
        : "start";

  const frameStyle: CssVarsStyle = {
    "--word-img-w": `${widthPt}pt`,
    "--word-img-aspect": `${widthPt} / ${heightPt}`,
    "--word-img-dist-x": `${Math.max(0, floatPlacement.dist || 6)}pt`,
    "--word-img-dist-t": `${Math.max(0, floatPlacement.distTop || 4)}pt`,
    "--word-img-dist-b": `${Math.max(0, floatPlacement.distBottom || 4)}pt`,
  };

  const badgeText = t["com.myoxus.word-doc.image.preserved-badge"]({
    kind: kindLabel,
  });

  const KindIcon = graphicKind?.toLowerCase().includes("chart")
    ? ChartPanelIcon
    : graphicKind?.toLowerCase().includes("smart") ||
        objectData.type === "group"
      ? DiagramIcon
      : ImagePanelIcon;

  return (
    <span
      ref={frameRef}
      className="word-doc-image-frame word-doc-preserved-graphic-frame"
      contentEditable={false}
      tabIndex={0}
      role="figure"
      aria-label={altText ? `${badgeText} — ${altText}` : badgeText}
      aria-selected={selected ? true : undefined}
      style={frameStyle}
      data-word-obj-id={objId}
      data-word-obj-type={objectData.type}
      data-graphic-kind={graphicKind ?? objectData.type}
      data-wrap-mode={floatPlacement.wrap}
      data-float-align={floatAlign}
      data-selected={selected ? "true" : undefined}
      data-testid={`word-doc-preserved-graphic-${objId}`}
      onMouseDown={(event) => {
        if (event.button !== 0) return;
        event.stopPropagation();
        selectThisGraphic();
      }}
      onPointerUp={(event) => {
        event.stopPropagation();
      }}
      onClick={handleClick}
      onKeyDown={handleKeyDown}
    >
      <span className="word-doc-image-viewport">
        {previewUrl && !loadFailed ? (
          <img
            className="word-doc-image-el word-doc-preserved-graphic-img"
            src={previewUrl}
            alt={altText || badgeText}
            draggable={false}
            onError={() => setLoadFailed(true)}
          />
        ) : loading ? (
          <span
            className="word-doc-image-loading"
            data-testid="word-doc-preserved-graphic-loading"
            aria-busy="true"
          />
        ) : (
          <span
            className="word-doc-preserved-graphic-placeholder"
            data-testid="word-doc-preserved-graphic-placeholder"
          >
            <KindIcon aria-hidden="true" />
            <MyoxusText typographySlot="label-compact" tone="primary">
              {badgeText}
            </MyoxusText>
            {altText ? (
              <MyoxusText typographySlot="caption" tone="secondary">
                {altText}
              </MyoxusText>
            ) : null}
          </span>
        )}
      </span>

      <span className="word-doc-image-badge">
        <Tooltip content={t["com.myoxus.word-doc.image.preserved-hint"]()}>
          <Badge tone="neutral" surface="floating">
            {badgeText}
          </Badge>
        </Tooltip>
      </span>

      {link ? (
        <span
          className="word-doc-image-link-badge"
          title={linkTooltip ?? link}
          data-testid="word-doc-image-link-badge"
        >
          <LinkIcon aria-hidden="true" />
        </span>
      ) : null}
    </span>
  );
}
