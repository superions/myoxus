// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  AdminGitTokenRotationQuery,
  GetGitSyncProfileQuery,
  GitSyncSchedulePreviewQuery,
} from "@myoxus/graphql";

import { formatAdminDateTime } from "../../utils/locale-format";

export type AdminGitSyncProfile = NonNullable<
  NonNullable<GetGitSyncProfileQuery["workspace"]>["gitSyncProfile"]
>;
export type AdminScheduleOccurrence =
  GitSyncSchedulePreviewQuery["gitSyncSchedulePreview"][number];
export type AdminTokenRotationStatus = NonNullable<
  AdminGitTokenRotationQuery["admin"]["gitTokenRotationStatus"]
>;

export type ProfileErrorField =
  "cronExpression" | "cronTimezone" | "pollingIntervalSecs";

export interface EditorLifecycle {
  onDirtyChange?: (dirty: boolean) => void;
  onBusyChange?: (busy: boolean) => void;
}

/**
 * Formats a server-computed Cron preview occurrence as local wall time with
 * UTC offset alongside the locale-formatted UTC timestamp.
 */
export function formatScheduleOccurrence(
  language: string | undefined,
  occurrence: AdminScheduleOccurrence,
): string {
  const sign = occurrence.utcOffsetSeconds < 0 ? "-" : "+";
  const absoluteOffset = Math.abs(occurrence.utcOffsetSeconds);
  const offsetHours = String(Math.floor(absoluteOffset / 3600)).padStart(
    2,
    "0",
  );
  const offsetMinutes = String(
    Math.floor((absoluteOffset % 3600) / 60),
  ).padStart(2, "0");
  const local = occurrence.localDateTime.replace("T", " ");
  const utc = formatAdminDateTime(language, occurrence.scheduledAtUtc);
  return `${local} (UTC${sign}${offsetHours}:${offsetMinutes}) · ${utc}`;
}

/**
 * Extracts a known schedule validation field target from GraphQL error
 * extensions so server errors map inline to the matching form control.
 */
export function serverErrorField(error: unknown): ProfileErrorField | null {
  const extensions = (error as { extensions?: Record<string, unknown> })
    ?.extensions;
  const field = extensions?.field;
  return field === "cronExpression" ||
    field === "cronTimezone" ||
    field === "pollingIntervalSecs"
    ? field
    : null;
}

/**
 * Returns a trimmed non-empty server error message or falls back to localized
 * copy when an opaque/empty error is thrown.
 */
export function serverErrorMessage(error: unknown, fallback: string): string {
  const message = (error as { message?: unknown })?.message;
  return typeof message === "string" && message.trim().length > 0
    ? message.trim()
    : fallback;
}

/**
 * Formats an optional ISO-8601 profile timestamp for the active Admin locale,
 * returning `fallback` when no timestamp is present.
 */
export function profileDate(
  language: string | undefined,
  value: string | null | undefined,
  fallback: string,
) {
  return value ? formatAdminDateTime(language, value) : fallback;
}
