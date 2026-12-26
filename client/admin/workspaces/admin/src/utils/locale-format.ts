// SPDX-License-Identifier: AGPL-3.0-or-later

const NBSP = "\u00a0";
const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

type TemporalInput = Date | number | string | null | undefined;

function toDate(value: TemporalInput): Date | null {
  if (value === null || value === undefined) return null;
  const date = value instanceof Date ? value : new Date(value);
  return Number.isNaN(date.getTime()) ? null : date;
}

export function formatAdminDateTime(
  language: string | undefined,
  value: TemporalInput,
  fallback = "--",
): string {
  const date = toDate(value);
  if (!date) return typeof value === "string" && value ? value : fallback;
  return new Intl.DateTimeFormat(language, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

export function formatAdminDate(
  language: string | undefined,
  value: TemporalInput,
  fallback = "--",
): string {
  const date = toDate(value);
  if (!date) return typeof value === "string" && value ? value : fallback;
  return new Intl.DateTimeFormat(language, {
    dateStyle: "medium",
  }).format(date);
}

export function formatAdminCompactDate(
  language: string | undefined,
  value: TemporalInput,
  fallback = "--",
): string {
  const date = toDate(value);
  if (!date) return typeof value === "string" && value ? value : fallback;
  return new Intl.DateTimeFormat(language, {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  }).format(date);
}

export function formatAdminTime(
  language: string | undefined,
  value: TemporalInput,
  fallback = "--",
): string {
  const date = toDate(value);
  if (!date) return typeof value === "string" && value ? value : fallback;
  return new Intl.DateTimeFormat(language, {
    timeStyle: "medium",
  }).format(date);
}

export function formatAdminInteger(
  language: string | undefined,
  value: number | null | undefined,
  fallback = "--",
): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return fallback;
  }
  return new Intl.NumberFormat(language, {
    maximumFractionDigits: 0,
  }).format(value);
}

export interface FormatAdminPercentOptions {
  fallback?: string;
  minimumFractionDigits?: number;
  maximumFractionDigits?: number;
}

/**
 * Formats a ratio (`0..1`) as a locale-aware percentage using
 * `Intl.NumberFormat` (preserving native NBSP spacing in locales like German).
 */
export function formatAdminPercent(
  language: string | undefined,
  value: number | null | undefined,
  fallbackOrOptions: string | FormatAdminPercentOptions = "--",
): string {
  const opts =
    typeof fallbackOrOptions === "string"
      ? { fallback: fallbackOrOptions }
      : fallbackOrOptions;
  const fallback = opts.fallback ?? "--";
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return fallback;
  }
  const minimumFractionDigits = opts.minimumFractionDigits ?? 0;
  const maximumFractionDigits =
    opts.maximumFractionDigits ?? Math.max(1, minimumFractionDigits);
  return new Intl.NumberFormat(language, {
    style: "percent",
    minimumFractionDigits: Math.min(
      minimumFractionDigits,
      maximumFractionDigits,
    ),
    maximumFractionDigits,
  }).format(value);
}

export interface FormatAdminBytesOptions {
  fallback?: string;
  minimumFractionDigits?: number;
  maximumFractionDigits?: number;
}

function resolveByteFractionDigits(
  magnitude: number,
  scaled: number,
  options: FormatAdminBytesOptions,
): { minDigits: number; maxDigits: number } {
  if (magnitude === 0) {
    return { minDigits: 0, maxDigits: 0 };
  }
  const hasMin = options.minimumFractionDigits !== undefined;
  const hasMax = options.maximumFractionDigits !== undefined;
  if (!hasMin && !hasMax) {
    const digits = scaled < 10 ? 1 : 0;
    return { minDigits: digits, maxDigits: digits };
  }
  const defaultMax = scaled < 10 ? 1 : 0;
  const maxDigits = hasMax
    ? options.maximumFractionDigits!
    : Math.max(defaultMax, options.minimumFractionDigits!);
  const minDigits = Math.min(options.minimumFractionDigits ?? 0, maxDigits);
  return { minDigits, maxDigits };
}

/**
 * Formats a non-negative byte count into a locale-aware string with consistent
 * non-breaking space (`\u00a0`) unit separation (`B`, `KB`, `MB`, `GB`, `TB`).
 * Promotes to the next unit when decimal rounding reaches `1024`.
 */
export function formatAdminBytes(
  language: string | undefined,
  bytes: number | null | undefined,
  options: FormatAdminBytesOptions = {},
): string {
  const fallback = options.fallback ?? "--";
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) {
    return fallback;
  }
  if (bytes < 0) {
    return fallback;
  }
  if (bytes < 1) {
    return `${new Intl.NumberFormat(language, {
      maximumFractionDigits: 0,
    }).format(0)}${NBSP}B`;
  }

  let magnitude = Math.min(
    Math.floor(Math.log(bytes) / Math.log(1024)),
    BYTE_UNITS.length - 1,
  );
  let scaled = bytes / 1024 ** magnitude;
  let { minDigits, maxDigits } = resolveByteFractionDigits(
    magnitude,
    scaled,
    options,
  );

  // Promote to the next unit when rounding reaches 1024 (e.g., 1023.9 B -> 1.0 KB,
  // 1024^2 - 1 -> 1.0 MB) so output never displays "1,024 KB".
  if (
    magnitude < BYTE_UNITS.length - 1 &&
    Math.round(scaled * 10 ** maxDigits) >= 1024 * 10 ** maxDigits
  ) {
    magnitude += 1;
    scaled = bytes / 1024 ** magnitude;
    ({ minDigits, maxDigits } = resolveByteFractionDigits(
      magnitude,
      scaled,
      options,
    ));
  }

  const formatted = new Intl.NumberFormat(language, {
    minimumFractionDigits: minDigits,
    maximumFractionDigits: maxDigits,
  }).format(scaled);

  return `${formatted}${NBSP}${BYTE_UNITS[magnitude]}`;
}

export interface FormatAdminDurationOptions {
  fallback?: string;
  /**
   * `"auto"` scales seconds into compact `s` / `m` / `h m` / `d h` spans.
   * `"seconds"` keeps an explicit seconds unit (e.g., cache TTL tables).
   */
  mode?: "auto" | "seconds";
}

/**
 * Formats a duration in seconds using `Intl.NumberFormat` and consistent
 * non-breaking space (`\u00a0`) unit separation.
 */
export function formatAdminDuration(
  language: string | undefined,
  seconds: number | null | undefined,
  options: FormatAdminDurationOptions = {},
): string {
  const fallback = options.fallback ?? "—";
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds)) {
    return fallback;
  }
  const intFmt = new Intl.NumberFormat(language, { maximumFractionDigits: 0 });
  const totalSeconds = Math.max(0, Math.round(seconds));
  if (options.mode === "seconds" || totalSeconds < 60) {
    return `${intFmt.format(totalSeconds)}${NBSP}s`;
  }
  const minutes = Math.floor(totalSeconds / 60);
  if (minutes < 60) {
    return `${intFmt.format(minutes)}${NBSP}m`;
  }
  const hours = Math.floor(minutes / 60);
  if (hours < 48) {
    return `${intFmt.format(hours)}${NBSP}h ${intFmt.format(minutes % 60)}${NBSP}m`;
  }
  return `${intFmt.format(Math.floor(hours / 24))}${NBSP}d ${intFmt.format(hours % 24)}${NBSP}h`;
}
