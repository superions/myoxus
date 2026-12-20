// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  DownloadTrigger,
  type DownloadTriggerData,
  type DownloadTriggerPayload,
  type DownloadTriggerProps,
} from "@mantine/core";

export {
  DownloadTrigger,
  type DownloadTriggerData,
  type DownloadTriggerPayload,
  type DownloadTriggerProps,
};

export interface DownloadBlobOptions {
  /** MIME type used when `content` is a string. */
  mimeType?: string;
  /**
   * Delay before revoking the temporary object URL. Defaults to `0` (immediate
   * synchronous revoke in `finally`); pass a positive millisecond delay (for
   * example `1000`) when large payloads need deferred cleanup.
   */
  revokeDelayMs?: number;
}

/**
 * Trigger a client-side download from a pre-existing URL (for example an
 * already materialized blob URL or static resource URL).
 */
export function downloadBlobUrl(
  url: string,
  fileName: string,
  options?: { target?: string },
): void {
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = fileName;
  anchor.rel = "noopener noreferrer";
  anchor.style.display = "none";
  if (options?.target) {
    anchor.target = options.target;
  }
  document.body.append(anchor);
  try {
    anchor.click();
  } finally {
    anchor.remove();
  }
}

/**
 * Trigger an imperative client-side file download from a `Blob`, `File`, or
 * string payload. For declarative download buttons, prefer `DownloadTrigger`.
 */
export function downloadBlob(
  content: Blob | File | string,
  fileName?: string,
  options?: DownloadBlobOptions,
): void {
  const blob =
    typeof content === "string"
      ? new Blob([content], { type: options?.mimeType })
      : content;
  const resolvedName = fileName ?? (blob instanceof File ? blob.name : "");
  const url = URL.createObjectURL(blob);
  const revokeDelayMs = options?.revokeDelayMs ?? 0;

  try {
    downloadBlobUrl(url, resolvedName);
  } finally {
    if (revokeDelayMs > 0) {
      setTimeout(() => URL.revokeObjectURL(url), revokeDelayMs);
    } else {
      URL.revokeObjectURL(url);
    }
  }
}
