// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import type { BlockStdScope } from "@virgultum/core/runtime";
import { EditorChromeHostIdentifier } from "@virgultum/core/services";

import { ZoomController } from "./zoom-controller";

const DEFAULT_ZOOM_CLEARANCE_PX = 210;
const ZOOM_CLEARANCE_GAP_PX = 24;
const HIDDEN_ZOOM_CLEARANCE_PX = 16;

export function mountCanvasZoom(std: BlockStdScope, overlay: HTMLElement) {
  const mount = std.getOptional(EditorChromeHostIdentifier)?.mountZoom;
  if (!mount) return;

  // Canvas owns the overlay coordinates. The facade owns the controls.
  const anchor = overlay.ownerDocument.createElement("div");
  anchor.dataset.canvasZoom = "";
  Object.assign(anchor.style, {
    position: "absolute",
    left: "var(--mantine-spacing-sm)",
    bottom: "var(--mantine-spacing-md)",
    zIndex: "var(--myoxus-z-index-popover)",
  });
  overlay.append(anchor);

  // Publish live horizontal clearance for edgeless-toolbar-widget so the dock's
  // OverflowList folds before colliding with the Zoom pill.
  const syncClearance = () => {
    const width = anchor.getBoundingClientRect().width;
    const clearance =
      width > 0
        ? Math.ceil(width) + ZOOM_CLEARANCE_GAP_PX
        : HIDDEN_ZOOM_CLEARANCE_PX;
    overlay.style.setProperty(
      "--myoxus-canvas-zoom-clearance",
      `${clearance}px`,
    );
  };
  overlay.style.setProperty(
    "--myoxus-canvas-zoom-clearance",
    `${DEFAULT_ZOOM_CLEARANCE_PX}px`,
  );

  const observer =
    typeof ResizeObserver === "undefined"
      ? null
      : new ResizeObserver(syncClearance);
  observer?.observe(anchor);

  const controls = new ZoomController(std);
  const unmount = mount(anchor, controls);
  return () => {
    observer?.disconnect();
    overlay.style.removeProperty("--myoxus-canvas-zoom-clearance");
    unmount();
    controls.dispose();
    anchor.remove();
  };
}
