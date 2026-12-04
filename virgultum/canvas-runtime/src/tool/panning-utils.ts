import type { IVec } from "@virgultum/core/primitives/gfx";
import type { PointerEventState } from "@virgultum/core/runtime";
import { createRafCoalescer, type Viewport } from "@virgultum/core/runtime/gfx";
import { Point } from "@virgultum/core/primitives/gfx";
import { isTouchPadPinchEvent } from "@virgultum/core/utils";
import { normalizeWheelDeltaY } from "../utils";

/** Wheel coordinates are relative to the viewport, not to an overlay under
 * the pointer. The same camera policy applies to readonly and writable views. */
export function wheelCanvas(
  viewport: Viewport,
  e: WheelEvent,
  rect: DOMRect,
  scrollZoom: boolean,
) {
  e.preventDefault();
  if (viewport.locked) return;
  if (isTouchPadPinchEvent(e) || scrollZoom) {
    const [x, y] = viewport.toModelCoord(
      e.clientX - rect.x,
      e.clientY - rect.y,
    );
    viewport.setZoom(
      normalizeWheelDeltaY(e.deltaY, viewport.zoom),
      new Point(x, y),
      true,
    );
  } else {
    // Support Shift+Wheel horizontal panning on external mice across platforms
    // without overriding native horizontal trackpad/macOS Shift+Wheel deltaX.
    const horizontal = e.shiftKey && e.deltaX === 0 && e.deltaY !== 0;
    const dx = (horizontal ? e.deltaY : e.deltaX) / viewport.zoom,
      dy = horizontal ? 0 : e.deltaY / viewport.zoom;
    viewport.applyDeltaCenter(dx, dy);
    viewport.viewportMoved.next([dx, dy]);
  }
  e.stopPropagation();
}

const PANNING_DISTANCE = 30;

/** Accumulate model-space movement between frames and commit the last delta
 * on release. Pointer capture is owned by the view initiating the gesture. */
export function cameraPan(camera: Viewport) {
  let last: IVec | null = null,
    dx = 0,
    dy = 0;
  const frames = createRafCoalescer<void>(() => {
    if (dx || dy) camera.applyDeltaCenter(dx, dy);
    dx = dy = 0;
  });
  return {
    start(x: number, y: number) {
      frames.cancel();
      last = [x, y];
      dx = dy = 0;
    },
    move(x: number, y: number) {
      if (!last) return;
      dx += (last[0] - x) / camera.zoom;
      dy += (last[1] - y) / camera.zoom;
      last = [x, y];
      frames.schedule(undefined);
    },
    end() {
      frames.flush();
      last = null;
    },
    cancel() {
      frames.cancel();
      dx = dy = 0;
      last = null;
    },
  };
}

export function calPanDeltaFromClientPoint({
  clientX,
  clientY,
  edgeDistance = 20,
  height,
  left,
  maxDelta = PANNING_DISTANCE,
  top,
  width,
}: {
  clientX: number;
  clientY: number;
  edgeDistance?: number;
  height: number;
  left: number;
  maxDelta?: number;
  top: number;
  width: number;
}): IVec | null {
  const nearLeft = clientX < left + edgeDistance;
  const nearRight = clientX > left + width - edgeDistance;
  const nearTop = clientY < top + edgeDistance;
  const nearBottom = clientY > top + height - edgeDistance;
  if (!(nearLeft || nearRight || nearTop || nearBottom)) return null;
  const panLimit = Number.isFinite(maxDelta)
    ? Math.max(0, maxDelta)
    : PANNING_DISTANCE;

  let deltaX = 0;
  let deltaY = 0;
  if (nearLeft) {
    deltaX = Math.max(-panLimit, clientX - (left + edgeDistance));
  } else if (nearRight) {
    deltaX = Math.min(panLimit, clientX - (left + width - edgeDistance));
  }

  if (nearTop) {
    deltaY = Math.max(-panLimit, clientY - (top + edgeDistance));
  } else if (nearBottom) {
    deltaY = Math.min(panLimit, clientY - (top + height - edgeDistance));
  }

  return [deltaX, deltaY];
}

export function calPanDelta(
  viewport: Viewport,
  e: PointerEventState,
  edgeDistance = 20,
): IVec | null {
  // Get viewport edge
  const { left, top } = viewport;
  const { width, height } = viewport;
  // Get pointer position
  let { x, y } = e;
  const { containerOffset } = e;
  x += containerOffset.x;
  y += containerOffset.y;
  return calPanDeltaFromClientPoint({
    clientX: x,
    clientY: y,
    edgeDistance,
    height,
    left,
    top,
    width,
  });
}
