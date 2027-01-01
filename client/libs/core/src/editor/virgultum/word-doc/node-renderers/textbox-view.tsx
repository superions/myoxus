// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  AddTextIcon,
  DeleteIcon,
  LinkIcon,
  Settings2Icon,
  UnlinkIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Checkbox,
  Divider,
  Group,
  IconButton,
  Input,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Select,
  SettingsNotice,
  Stack,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  applyWordColorTintShade,
  DEFAULT_WORD_THEME_COLORS,
  getParagraphDelta,
  getParagraphYText,
  getStoryMap,
  getWordDocObjects,
  rgbToHex,
  sanitizeWordUrl,
} from "@virgultum/content/word-doc";
import {
  WORD_DOC_MAX_DRAWING_PT,
  WORD_DOC_MIN_DRAWING_PT,
  type WordDocFloatAlign,
  type WordDocWrapMode,
} from "@virgultum/content/word-doc/image-ops";
import {
  checkControlRangeEditability,
  deleteWordShape,
  ensureWordShapeTextStory,
  getWordShape,
  isStoryInsideTextbox,
  listWordShapes,
  setWordShapeLink,
  updateTextBoxBody,
  updateWordShape,
  type WordDocRgb,
  type WordDocShapeFill,
  type WordDocShapeKind,
  type WordDocShapeObject,
  type WordDocTextAnchor,
  type WordDocTextVert,
} from "@virgultum/content/word-doc/objects-ops";
import {
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";
import type * as Y from "yjs";

import {
  findLiveEmbedOffset,
  openSafeWordDrawingLink,
  readObjectEmbedLink,
} from "./image-view";
import type { WordDocInlineObjectViewProps } from "./index";
import { focusWordStoryBlock } from "./table-view";

type CssVarsStyle = CSSProperties & Record<`--${string}`, string | number>;
type ResizeHandleCorner = "nw" | "ne" | "sw" | "se" | "e" | "s";

const PX_TO_PT = 72 / 96;
const EMU_PER_PT = 12_700;
const KEYBOARD_RESIZE_STEP_PT = 6;
const DEFAULT_INSET_PT: readonly [number, number, number, number] = [
  7.2, 3.6, 7.2, 3.6,
];

function clampDimPt(value: number): number {
  if (!Number.isFinite(value)) return WORD_DOC_MIN_DRAWING_PT;
  return Math.max(
    WORD_DOC_MIN_DRAWING_PT,
    Math.min(WORD_DOC_MAX_DRAWING_PT, value),
  );
}

function clampOffsetPt(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(-720, Math.min(720, Math.round(value * 10) / 10));
}

function rgbToCss(rgb: WordDocRgb, transparencyPct = 0): string {
  const alpha = Math.max(0, Math.min(1, 1 - transparencyPct / 100));
  return alpha >= 0.999
    ? `rgb(${rgb[0]}, ${rgb[1]}, ${rgb[2]})`
    : `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${alpha.toFixed(2)})`;
}

function isRgbTuple(fill: WordDocShapeFill): fill is WordDocRgb {
  return Array.isArray(fill);
}

function getFillCss(fill: WordDocShapeFill | null): {
  readonly svgFill: string;
  readonly gradientStops: ReadonlyArray<{
    readonly pos: number;
    readonly color: string;
  }> | null;
  readonly gradientAngle: number;
} {
  if (!fill) {
    return { svgFill: "none", gradientStops: null, gradientAngle: 0 };
  }
  if (isRgbTuple(fill)) {
    return {
      svgFill: rgbToCss(fill),
      gradientStops: null,
      gradientAngle: 0,
    };
  }
  if (fill.type === "solid") {
    return {
      svgFill: rgbToCss(fill.color, fill.transparency ?? 0),
      gradientStops: null,
      gradientAngle: 0,
    };
  }
  if (fill.type === "gradient" && fill.stops.length > 0) {
    const angle =
      typeof fill.kind?.angle === "number" && Number.isFinite(fill.kind.angle)
        ? fill.kind.angle
        : 90;
    return {
      svgFill: "gradient",
      gradientStops: fill.stops.map((stop) => ({
        pos: Math.max(0, Math.min(100, stop.pos)),
        color: rgbToCss(stop.color, stop.transparency ?? 0),
      })),
      gradientAngle: angle,
    };
  }
  return { svgFill: "none", gradientStops: null, gradientAngle: 0 };
}

function renderShapeGeometry(
  kind: WordDocShapeKind,
  fillAttr: string,
  strokeAttr: string,
  strokeWidthAttr: number,
): ReactNode {
  const sw = strokeAttr === "none" ? 0 : Math.max(0.5, strokeWidthAttr);
  const common = {
    fill: fillAttr,
    stroke: strokeAttr,
    strokeWidth: sw,
    vectorEffect: "non-scaling-stroke" as const,
  };

  switch (kind) {
    case "roundedRectangle":
      return (
        <rect x="2" y="2" width="96" height="96" rx="14" ry="14" {...common} />
      );
    case "ellipse":
    case "flowchartOr":
      return (
        <>
          <ellipse cx="50" cy="50" rx="48" ry="48" {...common} />
          {kind === "flowchartOr" ? (
            <>
              <line
                x1="50"
                y1="2"
                x2="50"
                y2="98"
                stroke={strokeAttr}
                strokeWidth={sw}
                vectorEffect="non-scaling-stroke"
              />
              <line
                x1="2"
                y1="50"
                x2="98"
                y2="50"
                stroke={strokeAttr}
                strokeWidth={sw}
                vectorEffect="non-scaling-stroke"
              />
            </>
          ) : null}
        </>
      );
    case "triangle":
      return <polygon points="50,3 97,97 3,97" {...common} />;
    case "rightTriangle":
      return <polygon points="3,3 97,97 3,97" {...common} />;
    case "diamond":
      return <polygon points="50,2 98,50 50,98 2,50" {...common} />;
    case "arrow":
      return (
        <polygon points="2,30 62,30 62,8 98,50 62,92 62,70 2,70" {...common} />
      );
    case "arrowLeft":
      return (
        <polygon points="98,30 38,30 38,8 2,50 38,92 38,70 98,70" {...common} />
      );
    case "arrowUp":
      return (
        <polygon points="30,98 30,38 8,38 50,2 92,38 70,38 70,98" {...common} />
      );
    case "arrowDown":
      return (
        <polygon points="30,2 30,62 8,62 50,98 92,62 70,62 70,2" {...common} />
      );
    case "star":
      return (
        <polygon
          points="50,3 62,36 97,36 69,57 80,93 50,71 20,93 31,57 3,36 38,36"
          {...common}
        />
      );
    case "heart":
      return (
        <path
          d="M50,88 C22,68 4,48 4,28 C4,14 15,4 28,4 C37,4 45,10 50,18 C55,10 63,4 72,4 C85,4 96,14 96,28 C96,48 78,68 50,88 Z"
          {...common}
        />
      );
    case "line":
    case "straightConnector":
      return (
        <line
          x1="2"
          y1="50"
          x2="98"
          y2="50"
          stroke={strokeAttr === "none" ? "currentColor" : strokeAttr}
          strokeWidth={Math.max(1, sw)}
          vectorEffect="non-scaling-stroke"
        />
      );
    case "elbowConnector":
      return (
        <polyline
          points="2,15 50,15 50,85 98,85"
          fill="none"
          stroke={strokeAttr === "none" ? "currentColor" : strokeAttr}
          strokeWidth={Math.max(1, sw)}
          vectorEffect="non-scaling-stroke"
        />
      );
    case "curvedConnector":
      return (
        <path
          d="M2,85 C50,85 50,15 98,15"
          fill="none"
          stroke={strokeAttr === "none" ? "currentColor" : strokeAttr}
          strokeWidth={Math.max(1, sw)}
          vectorEffect="non-scaling-stroke"
        />
      );
    case "frame":
      return (
        <>
          <rect x="2" y="2" width="96" height="96" {...common} />
          <rect
            x="14"
            y="14"
            width="72"
            height="72"
            fill="none"
            stroke={strokeAttr}
            strokeWidth={sw}
            vectorEffect="non-scaling-stroke"
          />
        </>
      );
    case "rectangle":
    case "textBox":
    case "freeform":
    default:
      return <rect x="1" y="1" width="98" height="98" {...common} />;
  }
}

function rgbEqual(a: WordDocRgb | null, b: WordDocRgb): boolean {
  return Boolean(a && a[0] === b[0] && a[1] === b[1] && a[2] === b[2]);
}

function extractSolidRgb(fill: WordDocShapeFill | null): WordDocRgb | null {
  if (!fill) return null;
  if (isRgbTuple(fill)) return fill;
  if (fill.type === "solid") return fill.color;
  return null;
}

/**
 * Interactive WordCraft Text Box & Basic Shape renderer (`WD-09c`):
 * renders geometric `ShapeKind` SVG backdrops, live collaborative nested
 * `stories["textbox:<id>"]` stories honoring `TextBody`, drag-resize &
 * drag-reposition handles, and a scoped fill/stroke/link/wrap/TextBody popover.
 */
export function WordDocTextboxView({
  session,
  storyId,
  blockId,
  offset,
  objId,
  readonly,
  selected,
  onSelectObject,
  renderStory,
}: WordDocInlineObjectViewProps) {
  const t = useI18n();
  const isReadonly = readonly || session.readonly;
  const gradId = useId();

  const frameRef = useRef<HTMLSpanElement | null>(null);
  const cleanupDragRef = useRef<(() => void) | null>(null);
  const justDraggedRef = useRef(false);
  const wasOpenRef = useRef(false);

  const [rev, setRev] = useState(0);
  const [propsOpen, setPropsOpen] = useState(false);
  const [liveSize, setLiveSize] = useState<{
    readonly w: number;
    readonly h: number;
  } | null>(null);
  const [liveOffset, setLiveOffset] = useState<{
    readonly x: number;
    readonly y: number;
  } | null>(null);

  const [widthDraft, setWidthDraft] = useState("");
  const [heightDraft, setHeightDraft] = useState("");
  const [strokeWidthDraft, setStrokeWidthDraft] = useState("");
  const [xOffsetDraft, setXOffsetDraft] = useState("");
  const [yOffsetDraft, setYOffsetDraft] = useState("");
  const [linkDraft, setLinkDraft] = useState("");
  const [linkError, setLinkError] = useState<string | null>(null);
  const [cycleError, setCycleError] = useState<string | null>(null);

  /**
   * True ONLY when `target` is inside a nested `[data-word-story-root]` that is
   * a descendant of THIS shape frame (never matching the enclosing parent story).
   */
  const isInsideOwnNestedStory = useCallback((target: EventTarget | null) => {
    if (!(target instanceof Element) || !frameRef.current) return false;
    const nested = target.closest("[data-word-story-root]");
    return Boolean(nested && frameRef.current.contains(nested));
  }, []);

  // Observe ONLY this shape's Y.Map, its nested textbox story Y.Map (`partBody`),
  // and its owning paragraph Y.Text (for embed hyperlink attributes).
  useEffect(() => {
    const objects = getWordDocObjects(session.ydoc);
    const objMap = objects?.get(objId);
    const bump = () => setRev((v) => v + 1);
    let nestedStoryMap: Y.Map<unknown> | undefined;

    const attachNested = () => {
      if (nestedStoryMap) {
        nestedStoryMap.unobserve(bump);
        nestedStoryMap = undefined;
      }
      const sid =
        objMap instanceof Object && "get" in objMap
          ? (objMap as Y.Map<unknown>).get("storyId")
          : null;
      if (typeof sid === "string" && sid.length > 0) {
        nestedStoryMap = getStoryMap(session.ydoc, sid);
        nestedStoryMap?.observe(bump);
      }
    };

    const onObjChange = () => {
      attachNested();
      bump();
    };

    if (objMap && typeof (objMap as Y.Map<unknown>).observe === "function") {
      (objMap as Y.Map<unknown>).observe(onObjChange);
      attachNested();
    }

    const parentYText = getParagraphYText(session.ydoc, storyId, blockId);
    parentYText?.observe(bump);

    return () => {
      if (
        objMap &&
        typeof (objMap as Y.Map<unknown>).unobserve === "function"
      ) {
        (objMap as Y.Map<unknown>).unobserve(onObjChange);
      }
      nestedStoryMap?.unobserve(bump);
      parentYText?.unobserve(bump);
    };
  }, [blockId, objId, session.ydoc, storyId]);

  useEffect(() => {
    return () => {
      cleanupDragRef.current?.();
      cleanupDragRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (!selected && propsOpen) {
      setPropsOpen(false);
    }
  }, [propsOpen, selected]);

  const shape: WordDocShapeObject | null = useMemo(() => {
    void rev;
    return getWordShape(session.ydoc, objId);
  }, [objId, rev, session.ydoc]);

  const { link, tooltip: linkTooltip } = useMemo(() => {
    void rev;
    const delta = getParagraphDelta(session.ydoc, storyId, blockId);
    return readObjectEmbedLink(delta, objId);
  }, [blockId, objId, rev, session.ydoc, storyId]);

  const parentInsideTextbox = useMemo(
    () => isStoryInsideTextbox(session.ydoc, storyId),
    [session.ydoc, storyId],
  );

  const linkableTextboxes = useMemo(() => {
    void rev;
    if (!propsOpen || !shape?.storyId) return [];
    const currentSid = shape.storyId;
    return listWordShapes(session.ydoc)
      .filter((loc) => loc.shape.storyId && loc.shape.storyId !== currentSid)
      .map((loc, idx) => ({
        value: loc.shape.storyId!,
        label: `${t["com.myoxus.word-doc.object.textbox"]()} #${idx + 1}`,
      }));
  }, [propsOpen, rev, session.ydoc, shape?.storyId, t]);

  // Hydrate popover drafts strictly on the false -> true open transition so
  // concurrent edits in the owning paragraph never wipe unsaved input drafts.
  useEffect(() => {
    const justOpened = propsOpen && !wasOpenRef.current;
    wasOpenRef.current = propsOpen;
    if (!justOpened || !shape) return;
    setWidthDraft(String(Math.round(shape.w)));
    setHeightDraft(String(Math.round(shape.h)));
    setStrokeWidthDraft(String(Math.round(shape.strokeWidth * 100) / 100));
    setXOffsetDraft(String(Math.round((shape.float.x ?? 0) * 10) / 10));
    setYOffsetDraft(String(Math.round((shape.float.y ?? 0) * 10) / 10));
    setLinkDraft(link ?? "");
    setLinkError(null);
    setCycleError(null);
  }, [link, propsOpen, shape]);

  const fillSwatches = useMemo(
    () =>
      DEFAULT_WORD_THEME_COLORS.slice(0, 8).map((entry) => {
        const rgb: WordDocRgb = applyWordColorTintShade(entry.rgb, 0.72);
        return { key: entry.slot, rgb, hex: rgbToHex(rgb) };
      }),
    [],
  );

  const strokeSwatches = useMemo(
    () =>
      DEFAULT_WORD_THEME_COLORS.slice(0, 8).map((entry) => ({
        key: entry.slot,
        rgb: entry.rgb as WordDocRgb,
        hex: rgbToHex(entry.rgb),
      })),
    [],
  );

  const selectThisShape = useCallback(() => {
    const live = findLiveEmbedOffset(
      session.ydoc,
      storyId,
      blockId,
      objId,
      offset,
    );
    window.getSelection()?.removeAllRanges();
    frameRef.current?.focus({ preventScroll: true });
    if (onSelectObject) {
      onSelectObject(objId);
      return;
    }
    session.commitSelection({
      kind: "object",
      storyId,
      blockId,
      objId,
      offset: live.offset,
    });
  }, [blockId, objId, offset, onSelectObject, session, storyId]);

  const startResize = useCallback(
    (corner: ResizeHandleCorner, event: ReactPointerEvent<HTMLElement>) => {
      if (isReadonly || !shape || event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();

      const startX = event.clientX;
      const startY = event.clientY;
      const origW = shape.w;
      const origH = shape.h;
      const handleEl = event.currentTarget;
      const rawZoom =
        typeof window !== "undefined"
          ? Number.parseFloat(
              window
                .getComputedStyle(handleEl)
                .getPropertyValue("--word-zoom")
                .trim(),
            )
          : 1;
      const zoom =
        Number.isFinite(rawZoom) && rawZoom >= 0.25 && rawZoom <= 4
          ? rawZoom
          : 1;
      const pointerId = event.pointerId;
      try {
        handleEl.setPointerCapture(pointerId);
      } catch {
        // Ignore synthetic events lacking active pointer capture.
      }

      let latestW = origW;
      let latestH = origH;
      let moved = false;

      const onMove = (moveEvent: PointerEvent) => {
        const dxPt = ((moveEvent.clientX - startX) * PX_TO_PT) / zoom;
        const dyPt = ((moveEvent.clientY - startY) * PX_TO_PT) / zoom;
        let nextW = origW;
        let nextH = origH;
        if (corner === "e" || corner === "ne" || corner === "se") {
          nextW = clampDimPt(origW + dxPt);
        } else if (corner === "nw" || corner === "sw") {
          nextW = clampDimPt(origW - dxPt);
        }
        if (corner === "s" || corner === "se" || corner === "sw") {
          nextH = clampDimPt(origH + dyPt);
        } else if (corner === "ne" || corner === "nw") {
          nextH = clampDimPt(origH - dyPt);
        }
        latestW = Math.round(nextW * 10) / 10;
        latestH = Math.round(nextH * 10) / 10;
        moved = true;
        setLiveSize({ w: latestW, h: latestH });
      };

      const finish = (commit: boolean) => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        cleanupDragRef.current = null;
        try {
          if (handleEl.hasPointerCapture(pointerId)) {
            handleEl.releasePointerCapture(pointerId);
          }
        } catch {
          // Ignore release failures.
        }
        setLiveSize(null);
        if (moved) {
          justDraggedRef.current = true;
          requestAnimationFrame(() => {
            justDraggedRef.current = false;
          });
        }
        if (
          commit &&
          (Math.abs(latestW - origW) >= 0.5 || Math.abs(latestH - origH) >= 0.5)
        ) {
          setWidthDraft(String(Math.round(latestW)));
          setHeightDraft(String(Math.round(latestH)));
          updateWordShape(session.ydoc, objId, {
            widthPt: latestW,
            heightPt: latestH,
            origin: session.localOrigin,
          });
        }
      };

      const onUp = () => finish(true);
      const onCancel = () => finish(false);

      cleanupDragRef.current?.();
      cleanupDragRef.current = () => finish(false);
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
    },
    [isReadonly, objId, session.localOrigin, session.ydoc, shape],
  );

  const startReposition = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      if (isReadonly || !shape || event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();

      const startX = event.clientX;
      const startY = event.clientY;
      const origX = shape.float.wrap === "inline" ? 0 : (shape.float.x ?? 0);
      const origY = shape.float.wrap === "inline" ? 0 : (shape.float.y ?? 0);
      const handleEl = event.currentTarget;
      const rawZoom =
        typeof window !== "undefined"
          ? Number.parseFloat(
              window
                .getComputedStyle(handleEl)
                .getPropertyValue("--word-zoom")
                .trim(),
            )
          : 1;
      const zoom =
        Number.isFinite(rawZoom) && rawZoom >= 0.25 && rawZoom <= 4
          ? rawZoom
          : 1;
      const pointerId = event.pointerId;
      try {
        handleEl.setPointerCapture(pointerId);
      } catch {
        // Ignore synthetic events lacking active pointer capture.
      }

      let latestX = origX;
      let latestY = origY;
      let moved = false;

      const onMove = (moveEvent: PointerEvent) => {
        latestX = clampOffsetPt(
          origX + ((moveEvent.clientX - startX) * PX_TO_PT) / zoom,
        );
        latestY = clampOffsetPt(
          origY + ((moveEvent.clientY - startY) * PX_TO_PT) / zoom,
        );
        moved = true;
        setLiveOffset({ x: latestX, y: latestY });
      };

      const finish = (commit: boolean) => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        cleanupDragRef.current = null;
        try {
          if (handleEl.hasPointerCapture(pointerId)) {
            handleEl.releasePointerCapture(pointerId);
          }
        } catch {
          // Ignore release failures.
        }
        setLiveOffset(null);
        if (moved) {
          justDraggedRef.current = true;
          requestAnimationFrame(() => {
            justDraggedRef.current = false;
          });
        }
        if (
          commit &&
          (Math.abs(latestX - origX) >= 0.5 || Math.abs(latestY - origY) >= 0.5)
        ) {
          setXOffsetDraft(String(Math.round(latestX * 10) / 10));
          setYOffsetDraft(String(Math.round(latestY * 10) / 10));
          // Clear `hAlign` when committing an explicit `x` offset so WordCraft
          // PDF/DOCX layout (`float.rs:146`) matches the repositioned canvas.
          updateWordShape(session.ydoc, objId, {
            float: {
              wrap: shape.float.wrap === "inline" ? "square" : shape.float.wrap,
              hAlign: undefined,
              x: latestX,
              y: latestY,
            },
            origin: session.localOrigin,
          });
        }
      };

      const onUp = () => finish(true);
      const onCancel = () => finish(false);

      cleanupDragRef.current?.();
      cleanupDragRef.current = () => finish(false);
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
    },
    [isReadonly, objId, session.localOrigin, session.ydoc, shape],
  );

  const deleteAndRestoreFocus = useCallback(() => {
    if (isReadonly) return;
    const live = findLiveEmbedOffset(
      session.ydoc,
      storyId,
      blockId,
      objId,
      offset,
    );
    const lockCheck = checkControlRangeEditability(
      session.ydoc,
      storyId,
      blockId,
      live.offset,
      blockId,
      live.offset + 1,
      "delete",
    );
    if (!lockCheck.allowed) return;
    setPropsOpen(false);
    const removed = deleteWordShape(
      session.ydoc,
      storyId,
      blockId,
      objId,
      session.localOrigin,
    );
    if (removed) {
      focusWordStoryBlock(session, storyId, blockId, live.offset);
    }
  }, [blockId, isReadonly, objId, offset, session, storyId]);

  const handleFrameKeyDown = (event: ReactKeyboardEvent<HTMLSpanElement>) => {
    // Ignore React synthetic events bubbling out of portaled PopoverContent or
    // interactive form controls / nested textbox story editors.
    if (
      !(event.target instanceof Node) ||
      !frameRef.current?.contains(event.target)
    ) {
      return;
    }
    if (isInsideOwnNestedStory(event.target)) return;
    if (
      event.target instanceof Element &&
      event.target.closest("input, textarea, select, [contenteditable='true']")
    ) {
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setPropsOpen(false);
      const live = findLiveEmbedOffset(
        session.ydoc,
        storyId,
        blockId,
        objId,
        offset,
      );
      focusWordStoryBlock(
        session,
        storyId,
        blockId,
        Math.min(live.textLength, live.offset + 1),
      );
      return;
    }
    if (!isReadonly && (event.key === "Delete" || event.key === "Backspace")) {
      event.preventDefault();
      event.stopPropagation();
      deleteAndRestoreFocus();
    }
  };

  const handleKeyboardResize = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (isReadonly || !shape) return;
    const step = event.shiftKey
      ? KEYBOARD_RESIZE_STEP_PT * 3
      : KEYBOARD_RESIZE_STEP_PT;
    if (
      event.key === "ArrowRight" ||
      event.key === "ArrowLeft" ||
      event.key === "ArrowDown" ||
      event.key === "ArrowUp"
    ) {
      event.preventDefault();
      event.stopPropagation();
      const nextW =
        event.key === "ArrowRight"
          ? clampDimPt(shape.w + step)
          : event.key === "ArrowLeft"
            ? clampDimPt(shape.w - step)
            : shape.w;
      const nextH =
        event.key === "ArrowDown"
          ? clampDimPt(shape.h + step)
          : event.key === "ArrowUp"
            ? clampDimPt(shape.h - step)
            : shape.h;
      updateWordShape(session.ydoc, objId, {
        widthPt: nextW,
        heightPt: nextH,
        origin: session.localOrigin,
      });
    }
  };

  const handleFrameClick = (event: ReactMouseEvent<HTMLSpanElement>) => {
    if (
      !(event.target instanceof Node) ||
      !frameRef.current?.contains(event.target)
    ) {
      return;
    }
    if (isInsideOwnNestedStory(event.target)) return;
    event.stopPropagation();
    if (justDraggedRef.current) return;
    if (link && (isReadonly || event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      openSafeWordDrawingLink(link, frameRef.current);
    }
  };

  const handleAddTextStory = () => {
    if (isReadonly || !shape || shape.storyId || parentInsideTextbox) return;
    try {
      const created = ensureWordShapeTextStory(session.ydoc, storyId, objId, {
        initialText: "",
        origin: session.localOrigin,
      });
      if (created) {
        setPropsOpen(false);
        requestAnimationFrame(() => {
          focusWordStoryBlock(session, created.storyId, created.textBlockId, 0);
        });
      }
    } catch {
      // Nested textbox restriction already guarded via parentInsideTextbox.
    }
  };

  const commitWidthDraft = () => {
    if (!widthDraft.trim()) return;
    const n = Number(widthDraft);
    if (Number.isFinite(n)) {
      updateWordShape(session.ydoc, objId, {
        widthPt: n,
        origin: session.localOrigin,
      });
    }
  };

  const commitHeightDraft = () => {
    if (!heightDraft.trim()) return;
    const n = Number(heightDraft);
    if (Number.isFinite(n)) {
      updateWordShape(session.ydoc, objId, {
        heightPt: n,
        origin: session.localOrigin,
      });
    }
  };

  const commitStrokeWidthDraft = () => {
    if (!strokeWidthDraft.trim()) return;
    const n = Number(strokeWidthDraft);
    if (Number.isFinite(n) && n >= 0) {
      updateWordShape(session.ydoc, objId, {
        strokeWidth: n,
        origin: session.localOrigin,
      });
    }
  };

  const commitXOffsetDraft = () => {
    if (!xOffsetDraft.trim()) return;
    const n = Number(xOffsetDraft);
    if (Number.isFinite(n)) {
      updateWordShape(session.ydoc, objId, {
        float: { hAlign: undefined, x: clampOffsetPt(n) },
        origin: session.localOrigin,
      });
    }
  };

  const commitYOffsetDraft = () => {
    if (!yOffsetDraft.trim()) return;
    const n = Number(yOffsetDraft);
    if (Number.isFinite(n)) {
      updateWordShape(session.ydoc, objId, {
        float: { y: clampOffsetPt(n) },
        origin: session.localOrigin,
      });
    }
  };

  const handleApplyLink = () => {
    if (isReadonly) return;
    const trimmed = linkDraft.trim();
    if (!trimmed) {
      setWordShapeLink(session.ydoc, storyId, blockId, objId, null, {
        origin: session.localOrigin,
      });
      setLinkError(null);
      return;
    }
    const checked = sanitizeWordUrl(trimmed);
    if (!checked.ok) {
      setLinkError(t["com.myoxus.word-doc.fields.hyperlink-invalid"]());
      return;
    }
    setWordShapeLink(session.ydoc, storyId, blockId, objId, checked.href, {
      origin: session.localOrigin,
    });
    setLinkError(null);
  };

  if (!shape) return null;

  const displayW = liveSize?.w ?? shape.w;
  const displayH = liveSize?.h ?? shape.h;
  const wrapMode: WordDocWrapMode = shape.float.wrap;
  const isFloating = wrapMode !== "inline";
  const displayX = liveOffset?.x ?? (isFloating ? (shape.float.x ?? 0) : 0);
  const displayY = liveOffset?.y ?? (isFloating ? (shape.float.y ?? 0) : 0);
  const floatAlign: WordDocFloatAlign =
    shape.float.hAlign === "end"
      ? "end"
      : shape.float.hAlign === "center"
        ? "center"
        : "start";

  const fillInfo = getFillCss(shape.fill);
  const svgFillAttr =
    fillInfo.svgFill === "gradient" ? `url(#${gradId})` : fillInfo.svgFill;
  const svgStrokeAttr = shape.stroke
    ? rgbToCss(shape.stroke)
    : shape.kind === "textBox" && shape.strokeWidth > 0
      ? "var(--myoxus-border-color)"
      : "none";

  const insetsPt = shape.textBody?.inset
    ? shape.textBody.inset.map((emu) => Math.max(0, emu / EMU_PER_PT))
    : DEFAULT_INSET_PT;
  const textAnchor: WordDocTextAnchor = shape.textBody?.anchor ?? "top";
  const textVert: WordDocTextVert = shape.textBody?.vert ?? "horz";
  const autoFit = Boolean(shape.textBody?.autoFit);
  const autoColorCss = shape.textBody?.autoColor
    ? rgbToCss(shape.textBody.autoColor)
    : undefined;

  const frameStyle: CssVarsStyle = {
    "--word-shape-w": `${displayW}pt`,
    "--word-shape-h": `${displayH}pt`,
    "--word-shape-x": `${displayX}pt`,
    "--word-shape-y": `${displayY}pt`,
    "--word-img-dist-x": `${Math.max(0, shape.float.dist || 6)}pt`,
    "--word-img-dist-t": `${Math.max(0, shape.float.distTop || 4)}pt`,
    "--word-img-dist-b": `${Math.max(0, shape.float.distBottom || 4)}pt`,
    "--word-tb-pad-l": `${insetsPt[0]}pt`,
    "--word-tb-pad-t": `${insetsPt[1]}pt`,
    "--word-tb-pad-r": `${insetsPt[2]}pt`,
    "--word-tb-pad-b": `${insetsPt[3]}pt`,
    ...(autoColorCss ? { "--word-tb-auto-color": autoColorCss } : {}),
  };

  const solidFillRgb = extractSolidRgb(shape.fill);
  const shapeKindOptions: Array<{ value: string; label: string }> = [
    { value: "textBox", label: t["com.myoxus.word-doc.shape.kind.text-box"]() },
    {
      value: "rectangle",
      label: t["com.myoxus.word-doc.shape.kind.rectangle"](),
    },
    {
      value: "roundedRectangle",
      label: t["com.myoxus.word-doc.shape.kind.rounded-rectangle"](),
    },
    { value: "ellipse", label: t["com.myoxus.word-doc.shape.kind.ellipse"]() },
    {
      value: "triangle",
      label: t["com.myoxus.word-doc.shape.kind.triangle"](),
    },
    { value: "diamond", label: t["com.myoxus.word-doc.shape.kind.diamond"]() },
    { value: "arrow", label: t["com.myoxus.word-doc.shape.kind.arrow"]() },
    { value: "star", label: t["com.myoxus.word-doc.shape.kind.star"]() },
    { value: "heart", label: t["com.myoxus.word-doc.shape.kind.heart"]() },
    { value: "line", label: t["com.myoxus.word-doc.shape.kind.line"]() },
  ];

  const wrapOptions: Array<{ value: WordDocWrapMode; label: string }> = [
    { value: "inline", label: t["com.myoxus.word-doc.image.wrap.inline"]() },
    { value: "square", label: t["com.myoxus.word-doc.image.wrap.square"]() },
    {
      value: "topAndBottom",
      label: t["com.myoxus.word-doc.image.wrap.top-bottom"](),
    },
    {
      value: "behindText",
      label: t["com.myoxus.word-doc.image.wrap.behind"](),
    },
    {
      value: "inFrontOfText",
      label: t["com.myoxus.word-doc.image.wrap.in-front"](),
    },
  ];

  const alignOptions: Array<{ value: WordDocFloatAlign; label: string }> = [
    { value: "start", label: t["com.myoxus.editor.menu.left"]() },
    { value: "center", label: t["com.myoxus.editor.menu.center"]() },
    { value: "end", label: t["com.myoxus.editor.menu.right"]() },
  ];

  const anchorOptions: Array<{ value: WordDocTextAnchor; label: string }> = [
    { value: "top", label: t["com.myoxus.word-doc.shape.anchor-top"]() },
    { value: "center", label: t["com.myoxus.word-doc.shape.anchor-center"]() },
    { value: "bottom", label: t["com.myoxus.word-doc.shape.anchor-bottom"]() },
  ];

  const dirOptions: Array<{ value: WordDocTextVert; label: string }> = [
    { value: "horz", label: t["com.myoxus.word-doc.shape.dir-horz"]() },
    { value: "vert", label: t["com.myoxus.word-doc.shape.dir-vert"]() },
    { value: "vert270", label: t["com.myoxus.word-doc.shape.dir-vert270"]() },
    { value: "stacked", label: t["com.myoxus.word-doc.shape.dir-stacked"]() },
  ];

  return (
    <span
      ref={frameRef}
      className="word-doc-shape-frame"
      contentEditable={false}
      tabIndex={0}
      role="group"
      aria-label={
        shape.storyId
          ? t["com.myoxus.word-doc.object.textbox"]()
          : t["com.myoxus.word-doc.shape.kind"]()
      }
      style={frameStyle}
      data-word-obj-id={objId}
      data-word-obj-type="shape"
      data-shape-kind={shape.kind}
      data-wrap-mode={wrapMode}
      data-float-align={floatAlign}
      data-autofit={autoFit ? "true" : undefined}
      data-has-story={shape.storyId ? "true" : undefined}
      data-selected={selected ? "true" : undefined}
      data-testid={`word-doc-shape-${objId}`}
      onMouseDown={(event) => {
        if (event.button !== 0 && event.button !== 2) return;
        if (
          !(event.target instanceof Node) ||
          !frameRef.current?.contains(event.target)
        ) {
          return;
        }
        if (isInsideOwnNestedStory(event.target)) return;
        if (
          event.target instanceof Element &&
          (event.target.closest(".word-doc-image-handle") ||
            event.target.closest(".word-doc-shape-chrome"))
        ) {
          return;
        }
        event.stopPropagation();
        selectThisShape();
      }}
      onPointerUp={(event) => {
        if (isInsideOwnNestedStory(event.target)) return;
        event.stopPropagation();
      }}
      onClick={handleFrameClick}
      onKeyDown={handleFrameKeyDown}
    >
      <svg
        className="word-doc-shape-svg"
        viewBox="0 0 100 100"
        preserveAspectRatio="none"
        aria-hidden="true"
      >
        {fillInfo.gradientStops ? (
          <defs>
            <linearGradient
              id={gradId}
              gradientTransform={`rotate(${fillInfo.gradientAngle}, 0.5, 0.5)`}
            >
              {fillInfo.gradientStops.map((stop, idx) => (
                <stop
                  key={idx}
                  offset={`${stop.pos}%`}
                  stopColor={stop.color}
                />
              ))}
            </linearGradient>
          </defs>
        ) : null}
        {renderShapeGeometry(
          shape.kind,
          svgFillAttr,
          svgStrokeAttr,
          shape.strokeWidth,
        )}
      </svg>

      {shape.storyId && renderStory ? (
        <span
          className="word-doc-textbox-body"
          data-tb-anchor={textAnchor}
          data-tb-vert={textVert}
          data-word-textbox-story={shape.storyId}
          data-testid={`word-doc-textbox-body-${objId}`}
        >
          {renderStory(shape.storyId, { compact: true, readonly: isReadonly })}
        </span>
      ) : null}

      {shape.textBody?.nextStoryId ? (
        <span className="word-doc-shape-linked-badge">
          <Badge tone="info" surface="floating">
            {t["com.myoxus.word-doc.shape.linked-badge"]()}
          </Badge>
        </span>
      ) : null}

      {link ? (
        <span
          className="word-doc-image-link-badge"
          title={linkTooltip ?? link}
          data-testid="word-doc-shape-link-badge"
        >
          <LinkIcon aria-hidden="true" />
        </span>
      ) : null}

      {!isReadonly ? (
        <span
          className="word-doc-shape-chrome"
          data-visible={selected || propsOpen ? "true" : undefined}
        >
          <Tooltip content={t["com.myoxus.word-doc.shape.drag-move"]()}>
            <span
              className="word-doc-shape-drag-bar"
              role="button"
              tabIndex={-1}
              aria-label={t["com.myoxus.word-doc.shape.drag-move"]()}
              data-testid={`word-doc-shape-drag-${objId}`}
              onMouseDown={(e) => {
                if (e.button !== 0) return;
                e.stopPropagation();
                selectThisShape();
              }}
              onPointerDown={startReposition}
            />
          </Tooltip>

          <Popover
            open={propsOpen}
            onOpenChange={setPropsOpen}
            returnFocus={false}
            position="bottom-end"
          >
            <PopoverTarget>
              <IconButton
                size="small"
                variant="plain"
                aria-label={t["com.myoxus.word-doc.shape.properties"]()}
                tooltip={t["com.myoxus.word-doc.shape.properties"]()}
                data-testid={`word-doc-shape-props-btn-${objId}`}
                onMouseDown={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  selectThisShape();
                }}
                onClick={(e) => {
                  e.stopPropagation();
                  setPropsOpen((o) => !o);
                }}
              >
                <Settings2Icon />
              </IconButton>
            </PopoverTarget>
            <PopoverContent
              className="word-doc-shape-popover"
              data-testid="word-doc-shape-popover"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => e.stopPropagation()}
              onKeyDown={(e) => e.stopPropagation()}
            >
              <Stack gap="xs">
                <MyoxusText typographySlot="label">
                  {t["com.myoxus.word-doc.shape.properties"]()}
                </MyoxusText>

                <Select
                  label={t["com.myoxus.word-doc.shape.kind"]()}
                  size="xs"
                  data={shapeKindOptions}
                  value={
                    shapeKindOptions.some((o) => o.value === shape.kind)
                      ? shape.kind
                      : "rectangle"
                  }
                  data-testid="word-doc-shape-kind-select"
                  onChange={(val) => {
                    if (val) {
                      updateWordShape(session.ydoc, objId, {
                        kind: val as WordDocShapeKind,
                        origin: session.localOrigin,
                      });
                    }
                  }}
                />

                <Group gap="xs" wrap="nowrap">
                  <Input
                    label={t["com.myoxus.word-doc.shape.width"]()}
                    type="number"
                    min={WORD_DOC_MIN_DRAWING_PT}
                    max={WORD_DOC_MAX_DRAWING_PT}
                    value={widthDraft}
                    data-testid="word-doc-shape-width-input"
                    onChange={(val) => setWidthDraft(val)}
                    onBlur={commitWidthDraft}
                    onEnter={commitWidthDraft}
                  />
                  <Input
                    label={t["com.myoxus.word-doc.shape.height"]()}
                    type="number"
                    min={WORD_DOC_MIN_DRAWING_PT}
                    max={WORD_DOC_MAX_DRAWING_PT}
                    value={heightDraft}
                    data-testid="word-doc-shape-height-input"
                    onChange={(val) => setHeightDraft(val)}
                    onBlur={commitHeightDraft}
                    onEnter={commitHeightDraft}
                  />
                </Group>

                <Stack gap="2xs">
                  <MyoxusText typographySlot="caption" tone="secondary">
                    {t["com.myoxus.word-doc.shape.fill"]()}
                  </MyoxusText>
                  <Group gap="2xs" wrap="wrap">
                    <Button
                      size="compact"
                      variant={shape.fill === null ? "secondary" : "plain"}
                      data-testid="word-doc-shape-fill-none"
                      onClick={() =>
                        updateWordShape(session.ydoc, objId, {
                          fill: null,
                          origin: session.localOrigin,
                        })
                      }
                    >
                      {t["com.myoxus.word-doc.shape.no-fill"]()}
                    </Button>
                    {fillSwatches.map((sw) => (
                      <button
                        key={sw.key}
                        type="button"
                        className="word-doc-shape-swatch"
                        aria-label={`${t["com.myoxus.word-doc.shape.fill"]()} ${sw.hex}`}
                        data-selected={
                          rgbEqual(solidFillRgb, sw.rgb) ? "true" : undefined
                        }
                        data-testid={`word-doc-shape-fill-${sw.key}`}
                        style={
                          { "--word-swatch-color": sw.hex } as CssVarsStyle
                        }
                        onClick={() =>
                          updateWordShape(session.ydoc, objId, {
                            fill: sw.rgb,
                            origin: session.localOrigin,
                          })
                        }
                      />
                    ))}
                  </Group>
                </Stack>

                <Stack gap="2xs">
                  <MyoxusText typographySlot="caption" tone="secondary">
                    {t["com.myoxus.word-doc.shape.stroke"]()}
                  </MyoxusText>
                  <Group gap="2xs" wrap="wrap">
                    <Button
                      size="compact"
                      variant={shape.stroke === null ? "secondary" : "plain"}
                      data-testid="word-doc-shape-stroke-none"
                      onClick={() => {
                        setStrokeWidthDraft("0");
                        updateWordShape(session.ydoc, objId, {
                          stroke: null,
                          strokeWidth: 0,
                          origin: session.localOrigin,
                        });
                      }}
                    >
                      {t["com.myoxus.word-doc.shape.no-stroke"]()}
                    </Button>
                    {strokeSwatches.map((sw) => (
                      <button
                        key={sw.key}
                        type="button"
                        className="word-doc-shape-swatch"
                        aria-label={`${t["com.myoxus.word-doc.shape.stroke"]()} ${sw.hex}`}
                        data-selected={
                          rgbEqual(shape.stroke, sw.rgb) ? "true" : undefined
                        }
                        data-testid={`word-doc-shape-stroke-${sw.key}`}
                        style={
                          { "--word-swatch-color": sw.hex } as CssVarsStyle
                        }
                        onClick={() => {
                          const nextWidth =
                            shape.strokeWidth > 0 ? shape.strokeWidth : 1;
                          if (shape.strokeWidth <= 0) {
                            setStrokeWidthDraft("1");
                          }
                          updateWordShape(session.ydoc, objId, {
                            stroke: sw.rgb,
                            strokeWidth: nextWidth,
                            origin: session.localOrigin,
                          });
                        }}
                      />
                    ))}
                  </Group>
                  <Input
                    label={t["com.myoxus.word-doc.shape.stroke-width"]()}
                    type="number"
                    min={0}
                    max={24}
                    step={0.5}
                    value={strokeWidthDraft}
                    data-testid="word-doc-shape-stroke-width-input"
                    onChange={(val) => setStrokeWidthDraft(val)}
                    onBlur={commitStrokeWidthDraft}
                    onEnter={commitStrokeWidthDraft}
                  />
                </Stack>

                <Divider />

                <Group gap="xs" wrap="nowrap">
                  <Select
                    label={t["com.myoxus.word-doc.image.wrap"]()}
                    size="xs"
                    data={wrapOptions}
                    value={
                      wrapOptions.some((o) => o.value === wrapMode)
                        ? wrapMode
                        : "square"
                    }
                    data-testid="word-doc-shape-wrap-select"
                    onChange={(val) => {
                      if (!val) return;
                      const nextWrap = val as WordDocWrapMode;
                      if (nextWrap === "inline") {
                        setXOffsetDraft("0");
                        setYOffsetDraft("0");
                      }
                      updateWordShape(session.ydoc, objId, {
                        float:
                          nextWrap === "inline"
                            ? {
                                wrap: "inline",
                                hAlign: undefined,
                                x: 0,
                                y: 0,
                              }
                            : { wrap: nextWrap },
                        origin: session.localOrigin,
                      });
                    }}
                  />
                  {isFloating ? (
                    <Select
                      label={t["com.myoxus.word-doc.image.align"]()}
                      size="xs"
                      data={alignOptions}
                      value={floatAlign}
                      data-testid="word-doc-shape-align-select"
                      onChange={(val) => {
                        if (val) {
                          setXOffsetDraft("0");
                          updateWordShape(session.ydoc, objId, {
                            float: { hAlign: val as WordDocFloatAlign, x: 0 },
                            origin: session.localOrigin,
                          });
                        }
                      }}
                    />
                  ) : null}
                </Group>

                {isFloating ? (
                  <Group gap="xs" wrap="nowrap">
                    <Input
                      label={t["com.myoxus.word-doc.shape.x-offset"]()}
                      type="number"
                      value={xOffsetDraft}
                      data-testid="word-doc-shape-x-input"
                      onChange={(val) => setXOffsetDraft(val)}
                      onBlur={commitXOffsetDraft}
                      onEnter={commitXOffsetDraft}
                    />
                    <Input
                      label={t["com.myoxus.word-doc.shape.y-offset"]()}
                      type="number"
                      value={yOffsetDraft}
                      data-testid="word-doc-shape-y-input"
                      onChange={(val) => setYOffsetDraft(val)}
                      onBlur={commitYOffsetDraft}
                      onEnter={commitYOffsetDraft}
                    />
                  </Group>
                ) : null}

                <Divider />

                <Stack gap="2xs">
                  <Group gap="2xs" align="flex-end" wrap="nowrap">
                    <Input
                      label={t["com.myoxus.word-doc.fields.hyperlink-url"]()}
                      value={linkDraft}
                      data-testid="word-doc-shape-link-input"
                      onChange={(val) => {
                        setLinkDraft(val);
                        setLinkError(null);
                      }}
                      onEnter={handleApplyLink}
                    />
                    <Button
                      size="compact"
                      variant="secondary"
                      data-testid="word-doc-shape-link-apply"
                      onClick={handleApplyLink}
                    >
                      {t["com.myoxus.word-doc.control.apply"]()}
                    </Button>
                    {link ? (
                      <IconButton
                        size="small"
                        variant="plain"
                        aria-label={t[
                          "com.myoxus.word-doc.image.remove-link"
                        ]()}
                        tooltip={t["com.myoxus.word-doc.image.remove-link"]()}
                        data-testid="word-doc-shape-link-remove"
                        onClick={() => {
                          setLinkDraft("");
                          setWordShapeLink(
                            session.ydoc,
                            storyId,
                            blockId,
                            objId,
                            null,
                            { origin: session.localOrigin },
                          );
                        }}
                      >
                        <UnlinkIcon />
                      </IconButton>
                    ) : null}
                  </Group>
                  {linkError ? (
                    <SettingsNotice
                      tone="error"
                      data-testid="word-doc-shape-link-error"
                    >
                      {linkError}
                    </SettingsNotice>
                  ) : null}
                </Stack>

                <Divider />

                {shape.storyId ? (
                  <Stack gap="xs">
                    <Group gap="xs" wrap="nowrap">
                      <Select
                        label={t["com.myoxus.word-doc.shape.text-anchor"]()}
                        size="xs"
                        data={anchorOptions}
                        value={textAnchor}
                        data-testid="word-doc-shape-anchor-select"
                        onChange={(val) => {
                          if (val && shape.storyId) {
                            updateTextBoxBody(
                              session.ydoc,
                              shape.storyId,
                              { anchor: val as WordDocTextAnchor },
                              session.localOrigin,
                            );
                          }
                        }}
                      />
                      <Select
                        label={t["com.myoxus.word-doc.shape.text-direction"]()}
                        size="xs"
                        data={dirOptions}
                        value={textVert}
                        data-testid="word-doc-shape-dir-select"
                        onChange={(val) => {
                          if (val && shape.storyId) {
                            updateTextBoxBody(
                              session.ydoc,
                              shape.storyId,
                              { vert: val as WordDocTextVert },
                              session.localOrigin,
                            );
                          }
                        }}
                      />
                    </Group>

                    <Checkbox
                      checked={autoFit}
                      label={t["com.myoxus.word-doc.shape.auto-fit"]()}
                      data-testid="word-doc-shape-autofit-checkbox"
                      onChange={(event) => {
                        if (shape.storyId) {
                          updateTextBoxBody(
                            session.ydoc,
                            shape.storyId,
                            { autoFit: event.currentTarget.checked },
                            session.localOrigin,
                          );
                        }
                      }}
                    />

                    {linkableTextboxes.length > 0 ? (
                      <Select
                        label={t["com.myoxus.word-doc.shape.link-overflow"]()}
                        size="xs"
                        data={[
                          {
                            value: "",
                            label:
                              t[
                                "com.myoxus.word-doc.shape.link-overflow-none"
                              ](),
                          },
                          ...linkableTextboxes,
                        ]}
                        value={shape.textBody?.nextStoryId ?? ""}
                        data-testid="word-doc-shape-overflow-select"
                        onChange={(val) => {
                          if (!shape.storyId) return;
                          try {
                            updateTextBoxBody(
                              session.ydoc,
                              shape.storyId,
                              { nextStoryId: val ? val : null },
                              session.localOrigin,
                            );
                            setCycleError(null);
                          } catch {
                            setCycleError(
                              t["com.myoxus.word-doc.shape.cycle-error"](),
                            );
                          }
                        }}
                      />
                    ) : null}

                    {cycleError ? (
                      <SettingsNotice tone="error">{cycleError}</SettingsNotice>
                    ) : null}
                  </Stack>
                ) : !parentInsideTextbox && shape.kind !== "line" ? (
                  <Button
                    size="compact"
                    variant="secondary"
                    prefix={<AddTextIcon />}
                    data-testid="word-doc-shape-add-text-btn"
                    onClick={handleAddTextStory}
                  >
                    {t["com.myoxus.word-doc.shape.add-text"]()}
                  </Button>
                ) : null}

                <Divider />

                <Group justify="flex-end">
                  <Button
                    size="compact"
                    variant="error"
                    prefix={<DeleteIcon />}
                    data-testid="word-doc-shape-delete-btn"
                    onClick={deleteAndRestoreFocus}
                  >
                    {t["com.myoxus.word-doc.shape.delete"]()}
                  </Button>
                </Group>
              </Stack>
            </PopoverContent>
          </Popover>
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
            aria-label={t["com.myoxus.word-doc.shape.resize-handle"]()}
            aria-valuenow={Math.round(displayW)}
            aria-valuemin={WORD_DOC_MIN_DRAWING_PT}
            aria-valuemax={WORD_DOC_MAX_DRAWING_PT}
            data-testid={`word-doc-shape-resize-se-${objId}`}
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
