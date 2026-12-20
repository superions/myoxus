// SPDX-License-Identifier: AGPL-3.0-or-later

import { Box, Text, Tooltip } from "@mantine/core";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  useEffect,
  useRef,
  useState,
} from "react";

import { ganttSnapValue, ganttValueToOffset } from "./geometry";
import type {
  GanttAxisProjection,
  GanttCommentAnchorView,
  GanttMarkerIntent,
  GanttMarkerView,
} from "./gantt-view";

const DRAG_THRESHOLD = 4;

/**
 * Vertical `vert` markers plus the anchored popover host slot. Markers are real
 * objects: they own direct move by pointer or keyboard, inline rename and their
 * own delete, sharing snap/preview/apply/cancel semantics with task bars.
 */
export function GanttOverlays({
  axis,
  connecting,
  commentAnchors,
  getAxisRect,
  height,
  markers,
  offsetById,
  onOpenComment,
  onCommitMarker,
  onConnectTarget,
  onDeleteMarker,
  onOpenMarker,
  onPreviewMarker,
  onRenameMarker,
  onSelectMarker,
  popover,
  readonly,
  width,
}: {
  axis: GanttAxisProjection;
  connecting: boolean;
  commentAnchors: readonly GanttCommentAnchorView[];
  getAxisRect?: () => DOMRect | null;
  height: number;
  markers: readonly GanttMarkerView[];
  offsetById: ReadonlyMap<string, number>;
  onOpenComment?: (anchor: GanttCommentAnchorView) => void;
  onCommitMarker?: (intent: GanttMarkerIntent) => void;
  onConnectTarget: (markerId: string) => void;
  onDeleteMarker?: (markerId: string) => void;
  onOpenMarker?: (markerId: string) => void;
  onPreviewMarker?: (intent: GanttMarkerIntent | null) => void;
  onRenameMarker?: (markerId: string) => void;
  onSelectMarker?: (markerId: string | null) => void;
  popover: ReactNode;
  readonly: boolean;
  width: number;
}) {
  return (
    <>
      {markers.map((marker) => (
        <GanttMarker
          axis={axis}
          connecting={connecting}
          getAxisRect={getAxisRect}
          height={height}
          key={marker.id}
          marker={marker}
          onCommitMarker={onCommitMarker}
          onConnectTarget={onConnectTarget}
          onDeleteMarker={onDeleteMarker}
          onOpenMarker={onOpenMarker}
          onPreviewMarker={onPreviewMarker}
          onRenameMarker={onRenameMarker}
          onSelectMarker={onSelectMarker}
          readonly={readonly}
          width={width}
        />
      ))}
      {commentAnchors.map((anchor) => (
        <Tooltip key={anchor.id} label={anchor.text} withArrow>
          <Box
            component="button"
            data-myoxus-ui-role="gantt-comment-marker"
            data-testid={`gantt-comment-${anchor.id}`}
            onClick={() => onOpenComment?.(anchor)}
            style={{
              insetBlockStart: (offsetById.get(anchor.objectId) ?? 0) + 8,
              insetInlineEnd: 8,
              position: "absolute",
              zIndex: 5,
            }}
            type="button"
          >
            <Text span fz="xs" fw={700}>
              {anchor.count}
            </Text>
          </Box>
        </Tooltip>
      ))}
      {popover}
    </>
  );
}

type MarkerDrag = {
  pointerId?: number;
  pointerStart: number | null;
  startAxisOffset?: number;
  captured?: boolean;
  moved?: boolean;
  original: number;
  delta: number;
  valuePerPixel?: number;
};

function GanttMarker({
  axis,
  connecting,
  getAxisRect,
  height,
  marker,
  onCommitMarker,
  onConnectTarget,
  onDeleteMarker,
  onOpenMarker,
  onPreviewMarker,
  onRenameMarker,
  onSelectMarker,
  readonly,
  width,
}: {
  axis: GanttAxisProjection;
  connecting: boolean;
  getAxisRect?: () => DOMRect | null;
  height: number;
  marker: GanttMarkerView;
  onCommitMarker?: (intent: GanttMarkerIntent) => void;
  onConnectTarget: (markerId: string) => void;
  onDeleteMarker?: (markerId: string) => void;
  onOpenMarker?: (markerId: string) => void;
  onPreviewMarker?: (intent: GanttMarkerIntent | null) => void;
  onRenameMarker?: (markerId: string) => void;
  onSelectMarker?: (markerId: string | null) => void;
  readonly: boolean;
  width: number;
}) {
  const [drag, setDrag] = useState<MarkerDrag | null>(null);
  const dragRef = useRef<MarkerDrag | null>(null);
  const markerRef = useRef<HTMLDivElement>(null);
  const windowCleanupRef = useRef<(() => void) | null>(null);
  const editable = !readonly && (marker.move?.enabled ?? false);
  const value = drag ? drag.original + drag.delta : marker.value;
  const offset = ganttValueToOffset(axis, value, width);
  const flip = offset > width * 0.72;

  const detachWindowListeners = () => {
    windowCleanupRef.current?.();
    windowCleanupRef.current = null;
  };

  const releaseCapture = (pointerId?: number) => {
    if (pointerId === undefined) return;
    try {
      if (markerRef.current?.hasPointerCapture?.(pointerId) !== false) {
        markerRef.current?.releasePointerCapture?.(pointerId);
      }
    } catch {
      /* already released */
    }
  };

  // Convert the client-space pointer delta using the live rendered axis width
  // so zoomed Edgeless/Page canvases track 1:1 without half-axis clamping.
  const deltaFor = (clientX: number, start: MarkerDrag) => {
    const axisRect = getAxisRect?.();
    const rawDelta =
      start.startAxisOffset !== undefined && axisRect && axisRect.width > 0
        ? clientX - axisRect.left - start.startAxisOffset
        : clientX - (start.pointerStart ?? clientX);
    return (
      ganttSnapValue(
        rawDelta *
          (start.valuePerPixel ?? (axis.end - axis.start) / Math.max(1, width)),
        axis.step,
      ) || 0
    );
  };

  const cancel = () => {
    const live = dragRef.current;
    detachWindowListeners();
    dragRef.current = null;
    setDrag(null);
    if (live?.captured) releaseCapture(live.pointerId);
    onPreviewMarker?.(null);
  };

  const move = (event: PointerEvent) => {
    const start = dragRef.current;
    if (!start || start.pointerStart === null) return;
    if (
      start.pointerId !== undefined &&
      event.pointerId !== undefined &&
      event.pointerId !== start.pointerId
    )
      return;
    const raw = event.clientX - start.pointerStart;
    if (!start.moved && Math.abs(raw) < DRAG_THRESHOLD) return;
    let captured = start.captured ?? false;
    if (!start.moved && event.pointerId !== undefined) {
      try {
        markerRef.current?.setPointerCapture?.(event.pointerId);
        captured = true;
      } catch {
        /* best effort */
      }
    }
    const next: MarkerDrag = {
      ...start,
      captured,
      moved: true,
      delta: deltaFor(event.clientX, start),
    };
    dragRef.current = next;
    setDrag(next);
    onPreviewMarker?.({
      markerId: marker.id,
      mode: "move",
      value: next.original + next.delta,
    });
  };

  const end = (pointerId?: number) => {
    const start = dragRef.current ?? drag;
    if (!start) return;
    if (
      pointerId !== undefined &&
      start.pointerId !== undefined &&
      pointerId !== start.pointerId
    )
      return;
    detachWindowListeners();
    dragRef.current = null;
    setDrag(null);
    if (start.captured) releaseCapture(pointerId ?? start.pointerId);
    onPreviewMarker?.(null);
    // Selection clicks and a move returned to its origin are not conversions.
    if (start.delta === 0) return;
    onCommitMarker?.({
      markerId: marker.id,
      mode: "move",
      value: start.original + start.delta,
    });
  };

  const pointerHandlersRef = useRef({
    move,
    up: (event: PointerEvent) => end(event.pointerId),
    cancel: (event: PointerEvent) => {
      const live = dragRef.current;
      if (
        live?.pointerId !== undefined &&
        event.pointerId !== undefined &&
        event.pointerId !== live.pointerId
      )
        return;
      cancel();
    },
  });
  pointerHandlersRef.current = {
    move,
    up: (event: PointerEvent) => end(event.pointerId),
    cancel: (event: PointerEvent) => {
      const live = dragRef.current;
      if (
        live?.pointerId !== undefined &&
        event.pointerId !== undefined &&
        event.pointerId !== live.pointerId
      )
        return;
      cancel();
    },
  };

  const begin = (event: ReactPointerEvent) => {
    if (event.pointerType === "mouse" && event.button !== 0) return;
    event.stopPropagation();
    const target = markerRef.current ?? (event.currentTarget as HTMLElement);
    target.focus({ preventScroll: true });
    onSelectMarker?.(marker.id);
    if (!editable) return;
    if (connecting) {
      onConnectTarget(marker.id);
      return;
    }
    event.preventDefault();
    const axisRect = getAxisRect?.();
    const renderedWidth =
      axisRect && axisRect.width > 0 ? axisRect.width : width;
    const started: MarkerDrag = {
      captured: false,
      delta: 0,
      moved: false,
      original: marker.value,
      pointerId: event.pointerId,
      pointerStart: event.clientX,
      startAxisOffset:
        axisRect && axisRect.width > 0
          ? event.clientX - axisRect.left
          : undefined,
      valuePerPixel: (axis.end - axis.start) / Math.max(1, renderedWidth),
    };
    detachWindowListeners();
    const ownerWindow = target.ownerDocument?.defaultView ?? window;
    const onMove = (nativeEvent: PointerEvent) =>
      pointerHandlersRef.current.move(nativeEvent);
    const onUp = (nativeEvent: PointerEvent) =>
      pointerHandlersRef.current.up(nativeEvent);
    const onCancelEvent = (nativeEvent: PointerEvent) =>
      pointerHandlersRef.current.cancel(nativeEvent);
    ownerWindow.addEventListener("pointermove", onMove, true);
    ownerWindow.addEventListener("pointerup", onUp, true);
    ownerWindow.addEventListener("pointercancel", onCancelEvent, true);
    windowCleanupRef.current = () => {
      ownerWindow.removeEventListener("pointermove", onMove, true);
      ownerWindow.removeEventListener("pointerup", onUp, true);
      ownerWindow.removeEventListener("pointercancel", onCancelEvent, true);
    };
    dragRef.current = started;
    setDrag(started);
  };
  useEffect(() => {
    if (dragRef.current) cancel();
    // Source, permission and connection-mode changes revoke the move draft.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [editable, marker.value, marker.end, connecting]);
  useEffect(() => detachWindowListeners, []);
  const handleKey = (event: ReactKeyboardEvent) => {
    if (
      editable &&
      connecting &&
      (event.key === "Enter" || event.key === " ")
    ) {
      event.preventDefault();
      event.stopPropagation();
      onConnectTarget(marker.id);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      cancel();
      return;
    }
    if (!editable) return;
    if (event.key === "Enter" && dragRef.current) {
      event.preventDefault();
      end();
      return;
    }
    if (event.key === "Enter" && event.shiftKey) {
      event.preventDefault();
      onOpenMarker?.(marker.id);
      return;
    }
    if (event.key === "Enter" || event.key === "F2") {
      event.preventDefault();
      onRenameMarker?.(marker.id);
      return;
    }
    if (event.key === " ") {
      event.preventDefault();
      onSelectMarker?.(marker.id);
      return;
    }
    if (event.key === "Delete" || event.key === "Backspace") {
      event.preventDefault();
      onDeleteMarker?.(marker.id);
      return;
    }
    if (!editable) return;
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      event.preventDefault();
      const step = axis.step * (event.key === "ArrowLeft" ? -1 : 1);
      const next = {
        original: marker.value,
        pointerStart: null,
        delta: (dragRef.current?.delta ?? 0) + step,
      };
      dragRef.current = next;
      setDrag(next);
      onPreviewMarker?.({
        markerId: marker.id,
        mode: "move",
        value: marker.value + next.delta,
      });
    }
    if (event.key === "Escape") {
      event.preventDefault();
      cancel();
    }
  };

  if (!editable) {
    // View/readonly markers are a static projection, not a focusable control.
    return (
      <Box
        className="myoxus-gantt-marker"
        data-editable={false}
        data-readonly={readonly}
        data-testid={`gantt-marker-${marker.id}`}
        style={{
          insetBlockStart: 0,
          insetInlineStart: offset,
          minHeight: height,
          position: "absolute",
        }}
      >
        <Text className="myoxus-gantt-marker-label" size="xs" textWrap="nowrap">
          {marker.label}
        </Text>
      </Box>
    );
  }
  return (
    <Box
      className="myoxus-gantt-marker"
      data-editable={editable}
      data-readonly={readonly}
      data-selected={marker.selected}
      data-testid={`gantt-marker-${marker.id}`}
      onDoubleClick={() => onRenameMarker?.(marker.id)}
      onKeyDown={handleKey}
      onPointerDown={begin}
      onLostPointerCapture={() => {
        if (dragRef.current?.captured) cancel();
      }}
      ref={markerRef}
      role="button"
      style={{
        insetBlockStart: 0,
        insetInlineStart: offset,
        minHeight: height,
        position: "absolute",
        zIndex: marker.selected ? 4 : 1,
      }}
      tabIndex={0}
    >
      <Text
        className="myoxus-gantt-marker-label"
        size="xs"
        textWrap="nowrap"
        style={
          flip
            ? {
                insetInlineEnd: 0,
                insetInlineStart: "auto",
                transform: "translateX(-2px)",
              }
            : undefined
        }
      >
        {marker.label}
      </Text>
    </Box>
  );
}
