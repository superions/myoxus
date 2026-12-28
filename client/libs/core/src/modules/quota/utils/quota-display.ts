// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { formatByteSize } from "@virgultum/core/primitives/utils";

const NEUTRAL_UNLIMITED_STORAGE_SENTINEL = Number.MAX_SAFE_INTEGER;
const NEUTRAL_UNLIMITED_MEMBER_SENTINEL = 2_000_000_000;

/**
 * Myoxus has no billing plans. GraphQL quota payloads may therefore expose
 * neutral "unlimited" sentinels; the UI must render them as unlimited, not as
 * 8192 PB/2147483647 style implementation values.
 */
export function isUnlimitedStorageQuota(value: number | null | undefined) {
  return (
    value !== null &&
    value !== undefined &&
    (value <= 0 || value >= NEUTRAL_UNLIMITED_STORAGE_SENTINEL)
  );
}

const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB", "PB"] as const;

/**
 * Formats a byte count using the active UI locale's decimal separator via
 * `Intl.NumberFormat` (e.g. `"7,24 MB"` in German, `"7.24 MB"` in English).
 */
export function formatLocalizedByteSize(
  bytes: number | null | undefined,
  locale?: string,
): string | null {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) {
    return null;
  }
  const safeBytes = Math.max(0, bytes);
  if (safeBytes < 1) return "0 B";
  const unitIndex = Math.max(
    0,
    Math.min(
      BYTE_UNITS.length - 1,
      Math.floor(Math.log(safeBytes) / Math.log(1024)),
    ),
  );
  const value = safeBytes / 1024 ** unitIndex;
  const maxFractionDigits =
    unitIndex === 0 ? 0 : value < 10 ? 2 : value < 100 ? 1 : 0;
  const formatted = new Intl.NumberFormat(locale || undefined, {
    minimumFractionDigits: 0,
    maximumFractionDigits: maxFractionDigits,
  }).format(value);
  return `${formatted} ${BYTE_UNITS[unitIndex]}`;
}

export function formatStorageQuotaLimit(
  value: number | null | undefined,
  locale?: string,
) {
  if (value === null || value === undefined || isUnlimitedStorageQuota(value)) {
    return null;
  }
  return locale
    ? formatLocalizedByteSize(value, locale)
    : formatByteSize(value);
}

export function computeStorageQuotaPercent(
  max: number | null | undefined,
  used: number | null | undefined,
) {
  if (
    max === null ||
    max === undefined ||
    used === null ||
    used === undefined ||
    isUnlimitedStorageQuota(max)
  ) {
    return null;
  }
  return Math.min(100, Math.max(0.5, Number(((used / max) * 100).toFixed(4))));
}

export function isUnlimitedMemberLimit(value: number | null | undefined) {
  return (
    value !== null &&
    value !== undefined &&
    (value <= 0 || value >= NEUTRAL_UNLIMITED_MEMBER_SENTINEL)
  );
}

export function formatMemberLimit(
  value: number | null | undefined,
  unlimitedLabel: string,
) {
  if (value === null || value === undefined || isUnlimitedMemberLimit(value)) {
    return unlimitedLabel;
  }
  return String(value);
}
