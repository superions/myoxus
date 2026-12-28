// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DatabaseTaskSummaryFragment } from "@myoxus/graphql";

export type TaskDueBucket = "overdue" | "today" | "upcoming";

function calendarDay(instant: Date, timeZone: string) {
  const parts = new Intl.DateTimeFormat("en-CA", {
    timeZone,
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  }).formatToParts(instant);
  return ["year", "month", "day"]
    .map((type) => parts.find((part) => part.type === type)?.value)
    .join("-");
}

/** All-day values retain their Cell calendar; timed values use the actor's
 * timezone. Overdue and bucket classification compare the same start point
 * as the server Task query.
 */
export function presentTaskDue(
  due: DatabaseTaskSummaryFragment["due"],
  language: string,
  actorTimeZone: string,
  now = new Date(),
): {
  label: string;
  overdue: boolean;
  bucket: TaskDueBucket;
} | null {
  if (!due) return null;
  const start = new Date(due.start);
  const todayDay = calendarDay(now, actorTimeZone);
  const startDay = calendarDay(
    start,
    due.allDay ? due.timeZone : actorTimeZone,
  );
  const overdue = due.allDay ? startDay < todayDay : start < now;
  const bucket: TaskDueBucket = overdue
    ? "overdue"
    : startDay === todayDay
      ? "today"
      : "upcoming";
  return {
    label: new Intl.DateTimeFormat(language, {
      dateStyle: "medium",
      ...(due.allDay ? {} : { timeStyle: "short" as const }),
      timeZone: due.allDay ? due.timeZone : actorTimeZone,
    }).format(start),
    overdue,
    bucket,
  };
}
