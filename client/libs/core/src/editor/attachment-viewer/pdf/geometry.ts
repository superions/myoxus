// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { PageSize } from "@myoxus/core/modules/pdf/renderer/types";

export interface FittedPageGeometry extends PageSize {
  readonly aspectRatio: number;
}

function isValidSize(size: PageSize | null | undefined): size is PageSize {
  return Boolean(
    size &&
    Number.isFinite(size.width) &&
    Number.isFinite(size.height) &&
    size.width > 0 &&
    size.height > 0,
  );
}

/**
 * Fits a PDF page inside the available viewport bounds while preserving its
 * aspect ratio. Returns zeroed geometry for invalid or collapsed containers so
 * canvas allocation never produces NaN or negative sizes.
 */
export function fitToPage(
  viewportInfo: PageSize,
  actualSize: PageSize,
  maxSize: PageSize,
  isThumbnail = false,
): FittedPageGeometry {
  if (
    !isValidSize(viewportInfo) ||
    !isValidSize(actualSize) ||
    !isValidSize(maxSize)
  ) {
    return { width: 0, height: 0, aspectRatio: 1 };
  }

  const aspectRatio = actualSize.width / actualSize.height;
  const widthRatio = viewportInfo.width / maxSize.width;
  const heightRatio = viewportInfo.height / maxSize.height;
  const scale = isThumbnail ? widthRatio : Math.min(widthRatio, heightRatio);

  return {
    width: Math.floor(actualSize.width * scale),
    height: Math.floor(actualSize.height * scale),
    aspectRatio,
  };
}

/**
 * Applies an explicit user zoom factor on top of the viewport-fitted page size
 * when zooming in/out on the main PDF canvas.
 */
export function scalePageGeometry(
  viewportInfo: PageSize,
  actualSize: PageSize,
  maxSize: PageSize,
  zoomFactor: number | null,
  isThumbnail = false,
): FittedPageGeometry {
  const base = fitToPage(viewportInfo, actualSize, maxSize, isThumbnail);
  if (isThumbnail || zoomFactor === null || zoomFactor === 1) {
    return base;
  }
  return {
    width: Math.floor(base.width * zoomFactor),
    height: Math.floor(base.height * zoomFactor),
    aspectRatio: base.aspectRatio,
  };
}
