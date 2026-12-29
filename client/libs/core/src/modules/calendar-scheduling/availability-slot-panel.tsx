// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  databaseWallTimeToInstant,
  databaseZonedDateTime,
} from "@myoxus/core/modules/database/shared/schedule";
import { IntegrationService } from "@myoxus/core/modules/integration";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import {
  AvailabilityBusySource,
  AvailabilityCoverage,
  type CalendarSchedulingAvailabilityQuery,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import {
  AvailabilityTimeline,
  type AvailabilityTimelineBlock,
  type AvailabilityTimelineCoverage,
  type AvailabilityTimelineLabels,
  type AvailabilityTimelineRow,
  type AvailabilityTimelineWindow,
  Button,
  Card,
  Group,
  MyoxusText,
  SettingsNotice,
  Stack,
  StatusDot,
} from "@myoxus/ui-facade";
import dayjs from "dayjs";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

type AvailabilityResult =
  CalendarSchedulingAvailabilityQuery["calendarSchedulingAvailability"];

export interface AvailabilitySlotPanelProps {
  /** Civil start string (`YYYY-MM-DDTHH:mm:ss` or `YYYY-MM-DD`). */
  startsAtCivil: string;
  /** Civil end string (`YYYY-MM-DDTHH:mm:ss` or `YYYY-MM-DD`). */
  endsAtCivil: string;
  timezone: string;
  allDay: boolean;
  allMembers: boolean;
  userIds: readonly string[];
  excludeEventId?: string | null;
  durationMinutes: number;
  /** Invoked when the user clicks a suggested slot chip or retimes directly on the timeline. */
  onSelectCivilRange: (next: {
    startsAtCivil: string;
    endsAtCivil: string;
  }) => void;
  disabled?: boolean;
  testId?: string;
}

const MINUTES_PER_DAY = 24 * 60;

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

function resolveSafeTimezone(timezone: string): string {
  if (!timezone?.trim()) return "UTC";
  try {
    new Intl.DateTimeFormat("en", { timeZone: timezone }).format(new Date(0));
    return timezone;
  } catch {
    return "UTC";
  }
}

function parseCivilDatePart(civil: string): string | null {
  const match = /^(\d{4}-\d{2}-\d{2})/.exec(civil);
  return match ? match[1] : null;
}

function parseCivilMinuteOfDay(civil: string): number | null {
  const match = /^\d{4}-\d{2}-\d{2}[T ](\d{2}):(\d{2})/.exec(civil);
  if (!match) return null;
  return Number(match[1]) * 60 + Number(match[2]);
}

function formatCivilFromDateAndMinute(
  datePart: string,
  minute: number,
): string {
  if (minute >= MINUTES_PER_DAY) {
    const nextDay = dayjs(datePart).add(1, "day").format("YYYY-MM-DD");
    return `${nextDay}T00:00:00`;
  }
  const clamped = Math.max(0, minute);
  const hours = Math.floor(clamped / 60);
  const mins = clamped % 60;
  return `${datePart}T${pad2(hours)}:${pad2(mins)}:00`;
}

/**
 * Projects a UTC ISO timestamp onto minute offset `[0..1440]` of `targetDate`
 * in the target IANA `timezone`, flooring seconds for starts and ceiling
 * seconds for ends so partial-minute occupancy is preserved without shifting
 * starts forward.
 */
function projectIsoToDayMinute(
  iso: string,
  targetDate: string,
  timezone: string,
  edge: "start" | "end",
): number {
  const zoned = databaseZonedDateTime(iso, timezone);
  const datePart = zoned.slice(0, 10);
  if (datePart < targetDate) return 0;
  if (datePart > targetDate) return MINUTES_PER_DAY;
  const hour = Number(zoned.slice(11, 13));
  const min = Number(zoned.slice(14, 16));
  const sec = Number(zoned.slice(17, 19));
  const extra = edge === "end" && sec > 0 ? 1 : 0;
  return Math.min(MINUTES_PER_DAY, hour * 60 + min + extra);
}

function mapCoverage(
  coverage: AvailabilityCoverage,
  t: ReturnType<typeof useI18n>,
): { kind: AvailabilityTimelineCoverage; label: string } {
  switch (coverage) {
    case AvailabilityCoverage.MYOXUS_AND_EXTERNAL:
      return {
        kind: "full",
        label: t["com.myoxus.meeting-assistant.availability.coverage.full"](),
      };
    case AvailabilityCoverage.MYOXUS_ONLY_EXTERNAL_PRIVATE:
      return {
        kind: "partial-private",
        label:
          t[
            "com.myoxus.meeting-assistant.availability.coverage.partial-private"
          ](),
      };
    default:
      return {
        kind: "partial-none",
        label:
          t[
            "com.myoxus.meeting-assistant.availability.coverage.partial-none"
          ](),
      };
  }
}

/**
 * Live privacy-hardened availability & free-slot suggestion panel shared by
 * `MeetingSchedulingAssistantModal` and `EventEditDialog`.
 */
export function AvailabilitySlotPanel({
  startsAtCivil,
  endsAtCivil,
  timezone,
  allDay,
  allMembers,
  userIds,
  excludeEventId = null,
  durationMinutes,
  onSelectCivilRange,
  disabled = false,
  testId = "availability-slot-panel",
}: AvailabilitySlotPanelProps) {
  const t = useI18n();
  const calendar = useService(IntegrationService).calendar;
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const account = useLiveData(server?.account$ ?? null);
  const [result, setResult] = useState<AvailabilityResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const requestGenRef = useRef(0);

  const safeZone = useMemo(() => resolveSafeTimezone(timezone), [timezone]);
  const datePart = parseCivilDatePart(startsAtCivil);

  const effectiveUserIds = useMemo(() => {
    if (allMembers) return [];
    const deduped = [...new Set(userIds.filter(Boolean))];
    if (deduped.length > 0) return deduped;
    return account?.id ? [account.id] : [];
  }, [account?.id, allMembers, userIds]);

  const userIdsKey = effectiveUserIds.join(",");

  useEffect(() => {
    if (allDay || !datePart || (!allMembers && effectiveUserIds.length === 0)) {
      setResult(null);
      setLoading(false);
      setError(false);
      return;
    }

    const controller = new AbortController();
    const generation = ++requestGenRef.current;
    setLoading(true);
    setError(false);

    const timer = setTimeout(() => {
      void (async () => {
        try {
          // Anchor `from` at local midnight of `datePart` (never backward into
          // yesterday) and extend 3 days forward so slot suggestions stay on
          // the selected day first and spill forward only when full.
          const forwardEndDate = dayjs(datePart)
            .add(3, "day")
            .format("YYYY-MM-DD");
          const fromIso =
            databaseWallTimeToInstant(`${datePart} 00:00:00`, safeZone) ??
            `${datePart}T00:00:00.000Z`;
          const toIso =
            databaseWallTimeToInstant(`${forwardEndDate} 00:00:00`, safeZone) ??
            `${forwardEndDate}T00:00:00.000Z`;

          const data = await calendar.checkSchedulingAvailability(
            {
              from: fromIso,
              to: toIso,
              allMembers,
              userIds: allMembers ? undefined : effectiveUserIds,
              durationMinutes: Math.max(5, Math.min(durationMinutes, 480)),
              timezone: safeZone,
              excludeEventId: excludeEventId ?? undefined,
              maxSuggestions: 5,
            },
            controller.signal,
          );
          if (controller.signal.aborted || generation !== requestGenRef.current)
            return;
          setResult(data);
        } catch {
          if (controller.signal.aborted || generation !== requestGenRef.current)
            return;
          setError(true);
        } finally {
          if (
            !controller.signal.aborted &&
            generation === requestGenRef.current
          ) {
            setLoading(false);
          }
        }
      })();
    }, 220);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
    // `userIdsKey` captures stable identity of `effectiveUserIds`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    allDay,
    allMembers,
    calendar,
    datePart,
    durationMinutes,
    excludeEventId,
    safeZone,
    userIdsKey,
  ]);

  const proposedWindow: AvailabilityTimelineWindow | null = useMemo(() => {
    if (allDay || !datePart) return null;
    const startMin = parseCivilMinuteOfDay(startsAtCivil);
    if (startMin === null) return null;
    const endDate = parseCivilDatePart(endsAtCivil);
    const parsedEnd = parseCivilMinuteOfDay(endsAtCivil);
    const endMin =
      endDate && endDate > datePart
        ? MINUTES_PER_DAY
        : parsedEnd !== null && parsedEnd > startMin
          ? parsedEnd
          : Math.min(MINUTES_PER_DAY, startMin + Math.max(5, durationMinutes));
    return { startMinute: startMin, endMinute: endMin };
  }, [allDay, datePart, durationMinutes, endsAtCivil, startsAtCivil]);

  const rows: AvailabilityTimelineRow[] = useMemo(() => {
    if (!result || !datePart) return [];
    return result.members.map((member) => {
      const coverage = mapCoverage(member.coverage, t);
      const blocks: AvailabilityTimelineBlock[] = [];
      member.busyBlocks.forEach((block, idx) => {
        const startMinute = projectIsoToDayMinute(
          block.start,
          datePart,
          safeZone,
          "start",
        );
        const endMinute = projectIsoToDayMinute(
          block.end,
          datePart,
          safeZone,
          "end",
        );
        if (endMinute <= startMinute) return;
        const isWorkspaceEvent =
          block.sourceKind === AvailabilityBusySource.WORKSPACE_EVENT;
        blocks.push({
          // Include `idx` to prevent duplicate keys on same-day recurring occurrences,
          // and never read `eventId` on non-workspace blocks (defense-in-depth).
          id:
            isWorkspaceEvent && block.eventId
              ? `${member.userId}-${block.eventId}-${idx}`
              : `${member.userId}-anon-${idx}`,
          startMinute,
          endMinute,
          kind: isWorkspaceEvent ? "known" : "anonymized",
          title: isWorkspaceEvent ? block.title : null,
          tentative: block.tentative,
        });
      });

      return {
        id: member.userId,
        name: member.name?.trim() || member.email,
        avatarUrl: member.avatarUrl,
        coverage: coverage.kind,
        coverageLabel: coverage.label,
        blocks,
      };
    });
  }, [datePart, result, safeZone, t]);

  const conflictCount = useMemo(() => {
    if (!proposedWindow) return 0;
    return rows.filter((row) =>
      row.blocks.some(
        (block) =>
          block.startMinute < proposedWindow.endMinute &&
          block.endMinute > proposedWindow.startMinute,
      ),
    ).length;
  }, [proposedWindow, rows]);

  const dateLabel = useMemo(() => {
    if (!datePart) return "";
    try {
      const [y, m, d] = datePart.split("-").map(Number);
      const utcNoon = new Date(Date.UTC(y, m - 1, d, 12, 0, 0));
      return new Intl.DateTimeFormat(t.language, {
        weekday: "long",
        day: "numeric",
        month: "short",
        timeZone: "UTC",
      }).format(utcNoon);
    } catch {
      return datePart;
    }
  }, [datePart, t.language]);

  const timelineLabels: AvailabilityTimelineLabels = useMemo(
    () => ({
      gridAriaLabel: t["com.myoxus.meeting-assistant.availability.grid-aria"](),
      personColumnLabel:
        t["com.myoxus.meeting-assistant.availability.person-column"](),
      busyLabel: t["com.myoxus.meeting-assistant.availability.busy"](),
      proposedLabel: t["com.myoxus.meeting-assistant.availability.proposed"](),
      conflictLabel: t["com.myoxus.meeting-assistant.availability.conflict"](),
      fullDayToggleLabel:
        t["com.myoxus.meeting-assistant.availability.full-day"](),
      workingHoursToggleLabel:
        t["com.myoxus.meeting-assistant.availability.working-hours"](),
      emptyLabel: t["com.myoxus.meeting-assistant.availability.empty"](),
      formatHour: (hour) => `${pad2(hour)}:00`,
      formatRange: (s, e) =>
        `${pad2(Math.floor(s / 60))}:${pad2(s % 60)}–${pad2(Math.floor(e / 60))}:${pad2(e % 60)}`,
    }),
    [t],
  );

  const handleSelectWindow = useCallback(
    (next: AvailabilityTimelineWindow) => {
      if (disabled || !datePart) return;
      const startCivil = formatCivilFromDateAndMinute(
        datePart,
        next.startMinute,
      );
      const endMinute = Math.min(
        MINUTES_PER_DAY,
        Math.max(next.startMinute + 5, next.endMinute),
      );
      const endCivil = formatCivilFromDateAndMinute(datePart, endMinute);
      onSelectCivilRange({
        startsAtCivil: startCivil,
        endsAtCivil: endCivil,
      });
    },
    [datePart, disabled, onSelectCivilRange],
  );

  const formatSlotChipLabel = useCallback(
    (
      startIso: string,
      endIso: string,
      availableCount: number,
      totalCount: number,
      hasConflicts: boolean,
    ) => {
      let base: string;
      try {
        const startDate = new Date(startIso);
        const endDate = new Date(endIso);
        const dayText = new Intl.DateTimeFormat(t.language, {
          weekday: "short",
          day: "numeric",
          month: "short",
          timeZone: safeZone,
        }).format(startDate);
        const timeFmt = new Intl.DateTimeFormat(t.language, {
          hour: "2-digit",
          minute: "2-digit",
          timeZone: safeZone,
        });
        base = `${dayText} ${timeFmt.format(startDate)}–${timeFmt.format(endDate)}`;
      } catch {
        base = `${startIso.slice(11, 16)}–${endIso.slice(11, 16)}`;
      }
      return hasConflicts ? `${base} (${availableCount}/${totalCount})` : base;
    },
    [safeZone, t.language],
  );

  const handlePickSuggestedSlot = (startIso: string, endIso: string) => {
    if (disabled) return;
    onSelectCivilRange({
      startsAtCivil: databaseZonedDateTime(startIso, safeZone).replace(
        " ",
        "T",
      ),
      endsAtCivil: databaseZonedDateTime(endIso, safeZone).replace(" ", "T"),
    });
  };

  return (
    <Card
      padding="md"
      data-testid={testId}
      data-myoxus-ui-role="availability-slot-panel"
    >
      <Stack gap="sm">
        <MyoxusText typographySlot="card-title">
          {t["com.myoxus.meeting-assistant.availability.title"]()}
        </MyoxusText>

        {allDay ? (
          <SettingsNotice tone="info">
            {t["com.myoxus.meeting-assistant.availability.all-day-info"]()}
          </SettingsNotice>
        ) : (
          <>
            {error ? (
              <SettingsNotice tone="error" role="alert">
                {t["com.myoxus.meeting-assistant.availability.load-error"]()}
              </SettingsNotice>
            ) : !loading && rows.length > 0 && proposedWindow ? (
              conflictCount === 0 ? (
                <StatusDot
                  tone="success"
                  label={t[
                    "com.myoxus.meeting-assistant.availability.conflict-free"
                  ]()}
                  data-testid={`${testId}-conflict-free`}
                />
              ) : (
                <SettingsNotice
                  tone="warning"
                  role="status"
                  data-testid={`${testId}-conflicts`}
                >
                  {conflictCount === 1
                    ? t[
                        "com.myoxus.meeting-assistant.availability.conflicts-count-one"
                      ]()
                    : t[
                        "com.myoxus.meeting-assistant.availability.conflicts-count"
                      ]({ count: String(conflictCount) })}
                </SettingsNotice>
              )
            ) : null}

            <AvailabilityTimeline
              dateLabel={dateLabel}
              timezoneLabel={safeZone}
              rows={rows}
              proposedWindow={proposedWindow}
              onSelectWindow={disabled ? undefined : handleSelectWindow}
              labels={timelineLabels}
              loading={loading}
              truncatedNote={
                result && result.truncatedMembersCount > 0
                  ? t["com.myoxus.meeting-assistant.availability.truncated"]({
                      count: String(result.truncatedMembersCount),
                    })
                  : null
              }
            />

            {!loading && result ? (
              <Stack gap="xs" data-testid={`${testId}-suggestions`}>
                <MyoxusText typographySlot="label-compact" tone="secondary">
                  {t[
                    "com.myoxus.meeting-assistant.availability.suggestions-title"
                  ]()}
                </MyoxusText>
                {result.suggestedSlots.length > 0 ? (
                  <Group gap="xs" wrap="wrap">
                    {result.suggestedSlots.map((slot, index) => {
                      const hasConflicts = slot.conflictingUserIds.length > 0;
                      return (
                        <Button
                          key={`${slot.start}-${slot.end}`}
                          size="compact"
                          variant={hasConflicts ? "plain" : "secondary"}
                          disabled={disabled}
                          onClick={() =>
                            handlePickSuggestedSlot(slot.start, slot.end)
                          }
                          data-testid={`${testId}-suggestion-${index}`}
                        >
                          {formatSlotChipLabel(
                            slot.start,
                            slot.end,
                            slot.availableCount,
                            slot.totalCount,
                            hasConflicts,
                          )}
                        </Button>
                      );
                    })}
                  </Group>
                ) : (
                  <MyoxusText tone="secondary" typographySlot="caption">
                    {t[
                      "com.myoxus.meeting-assistant.availability.suggestions-empty"
                    ]()}
                  </MyoxusText>
                )}
              </Stack>
            ) : null}

            <MyoxusText tone="secondary" typographySlot="caption">
              {t["com.myoxus.meeting-assistant.availability.coverage-note"]()}
            </MyoxusText>
          </>
        )}
      </Stack>
    </Card>
  );
}
