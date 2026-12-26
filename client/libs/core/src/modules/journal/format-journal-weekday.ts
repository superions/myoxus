// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import dayjs from "dayjs";

/**
 * Format a daily journal date string (YYYY-MM-DD) into a localized full weekday label.
 * Returns null for empty or invalid date strings, and falls back to the runtime
 * default locale when an unsupported BCP-47 tag is supplied.
 */
export function formatLocalizedJournalWeekday(
  dateStr: string | undefined,
  locale: string | undefined,
): string | null {
  if (!dateStr) return null;
  const parsed = dayjs(dateStr);
  if (!parsed.isValid()) return null;
  const dateObj = parsed.toDate();
  try {
    return new Intl.DateTimeFormat(locale || undefined, {
      weekday: "long",
    }).format(dateObj);
  } catch {
    return new Intl.DateTimeFormat(undefined, { weekday: "long" }).format(
      dateObj,
    );
  }
}
