// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { useI18n } from "@myoxus/i18n";
import {
  Checkbox,
  FormSelect,
  Group,
  MyoxusText,
  RadioCard,
  RadioCardGroup,
  RadioCardIndicator,
  SettingsNotice,
  Stack,
} from "@myoxus/ui-facade";
import { useMemo } from "react";

export type SeriesProtocolMode = "advance" | "shared" | "first_only" | "none";

export const SERIES_PROTOCOL_DEFAULT_LEAD_MINUTES = 10_080; // 1 week

function localizeBlockedReason(
  reason: string,
  t: ReturnType<typeof useI18n>,
): string {
  switch (reason.trim()) {
    case "calendarProtocolTemplateUnavailable":
    case "calendarProtocolTemplateSourceInvalid":
      return t[
        "com.myoxus.meeting-assistant.series-protocol.blocked-reason.template-unavailable"
      ]();
    case "calendarProtocolFolderUnavailable":
      return t[
        "com.myoxus.meeting-assistant.series-protocol.blocked-reason.folder-unavailable"
      ]();
    case "calendarProtocolActorUnavailable":
      return t[
        "com.myoxus.meeting-assistant.series-protocol.blocked-reason.actor-unavailable"
      ]();
    case "calendarProtocolActorUnauthorized":
    case "calendarProtocolPermissionDenied":
      return t[
        "com.myoxus.meeting-assistant.series-protocol.blocked-reason.permission-denied"
      ]();
    default:
      return reason;
  }
}

export interface SeriesProtocolScheduleControlProps {
  mode: SeriesProtocolMode;
  leadMinutes: number;
  createFirstImmediately?: boolean;
  showSharedOption?: boolean;
  showNoneOption?: boolean;
  showFirstImmediatelyToggle?: boolean;
  existingSchedule?: {
    nextAdmissionAt?: string | null;
    blockedReason?: string | null;
  } | null;
  timezone?: string;
  onModeChange: (mode: SeriesProtocolMode) => void;
  onLeadMinutesChange: (leadMinutes: number) => void;
  onCreateFirstImmediatelyChange?: (value: boolean) => void;
  disabled?: boolean;
  testId?: string;
}

/**
 * Reusable recurring series protocol automation selector shared by
 * `MeetingSchedulingAssistantModal` and `EventEditDialog`.
 */
export function SeriesProtocolScheduleControl({
  mode,
  leadMinutes,
  createFirstImmediately = true,
  showSharedOption = true,
  showNoneOption = false,
  showFirstImmediatelyToggle = true,
  existingSchedule = null,
  timezone,
  onModeChange,
  onLeadMinutesChange,
  onCreateFirstImmediatelyChange,
  disabled = false,
  testId = "series-protocol-schedule-control",
}: SeriesProtocolScheduleControlProps) {
  const t = useI18n();

  const leadOptions = useMemo(
    () => [
      {
        value: "1440",
        label: t["com.myoxus.meeting-assistant.series-protocol.lead.1d"](),
      },
      {
        value: "4320",
        label: t["com.myoxus.meeting-assistant.series-protocol.lead.3d"](),
      },
      {
        value: "10080",
        label: t["com.myoxus.meeting-assistant.series-protocol.lead.1w"](),
      },
      {
        value: "20160",
        label: t["com.myoxus.meeting-assistant.series-protocol.lead.2w"](),
      },
      {
        value: "40320",
        label: t["com.myoxus.meeting-assistant.series-protocol.lead.4w"](),
      },
    ],
    [t],
  );

  const formattedNextAdmission = useMemo(() => {
    if (!existingSchedule?.nextAdmissionAt) return null;
    try {
      return new Intl.DateTimeFormat(t.language, {
        dateStyle: "medium",
        timeStyle: "short",
        timeZone: timezone || undefined,
      }).format(new Date(existingSchedule.nextAdmissionAt));
    } catch {
      return existingSchedule.nextAdmissionAt;
    }
  }, [existingSchedule?.nextAdmissionAt, t.language, timezone]);

  const choices: Array<{
    value: SeriesProtocolMode;
    label: string;
    desc: string;
  }> = [
    {
      value: "advance",
      label: t["com.myoxus.meeting-assistant.series-protocol.mode.advance"](),
      desc: t[
        "com.myoxus.meeting-assistant.series-protocol.mode.advance.desc"
      ](),
    },
    ...(showSharedOption
      ? [
          {
            value: "shared" as const,
            label:
              t["com.myoxus.meeting-assistant.series-protocol.mode.shared"](),
            desc: t[
              "com.myoxus.meeting-assistant.series-protocol.mode.shared.desc"
            ](),
          },
        ]
      : []),
    ...(showNoneOption
      ? [
          {
            value: "none" as const,
            label:
              t["com.myoxus.meeting-assistant.series-protocol.mode.none"](),
            desc: t[
              "com.myoxus.meeting-assistant.series-protocol.mode.none.desc"
            ](),
          },
        ]
      : [
          {
            value: "first_only" as const,
            label:
              t[
                "com.myoxus.meeting-assistant.series-protocol.mode.first-only"
              ](),
            desc: t[
              "com.myoxus.meeting-assistant.series-protocol.mode.first-only.desc"
            ](),
          },
        ]),
  ];

  return (
    <Stack
      gap="sm"
      data-testid={testId}
      data-myoxus-ui-role="series-protocol-schedule-control"
    >
      <MyoxusText typographySlot="dense-label">
        {t["com.myoxus.meeting-assistant.series-protocol.title"]()}
      </MyoxusText>

      <RadioCardGroup
        value={mode}
        onChange={(nextValue) => {
          if (
            nextValue === "advance" ||
            nextValue === "shared" ||
            nextValue === "first_only" ||
            nextValue === "none"
          ) {
            onModeChange(nextValue);
          }
        }}
      >
        <Stack gap="xs">
          {choices.map((choice) => (
            <RadioCard
              key={choice.value}
              density="compact"
              value={choice.value}
              selected={mode === choice.value}
              disabled={disabled}
              data-testid={`${testId}-mode-${choice.value}`}
            >
              <Group align="flex-start" gap="sm" wrap="nowrap">
                <RadioCardIndicator />
                <Stack gap={0} flex={1} miw={0}>
                  <MyoxusText typographySlot="dense-label">
                    {choice.label}
                  </MyoxusText>
                  <MyoxusText tone="secondary" typographySlot="caption">
                    {choice.desc}
                  </MyoxusText>
                </Stack>
              </Group>
            </RadioCard>
          ))}
        </Stack>
      </RadioCardGroup>

      {mode === "advance" ? (
        <Stack gap="xs">
          <FormSelect
            label={t[
              "com.myoxus.meeting-assistant.series-protocol.lead-time"
            ]()}
            disabled={disabled}
            value={String(leadMinutes)}
            data={leadOptions}
            onChange={(nextValue) => {
              if (!nextValue) return;
              const parsed = Number.parseInt(nextValue, 10);
              if (Number.isFinite(parsed) && parsed > 0) {
                onLeadMinutesChange(parsed);
              }
            }}
            data-testid={`${testId}-lead-select`}
          />

          {showFirstImmediatelyToggle && onCreateFirstImmediatelyChange ? (
            <Checkbox
              checked={createFirstImmediately}
              disabled={disabled}
              label={t[
                "com.myoxus.meeting-assistant.series-protocol.create-first-now"
              ]()}
              onChange={(event) =>
                onCreateFirstImmediatelyChange(event.currentTarget.checked)
              }
              data-testid={`${testId}-create-first-now`}
            />
          ) : null}
        </Stack>
      ) : null}

      {formattedNextAdmission ? (
        <MyoxusText
          tone="secondary"
          typographySlot="caption"
          data-testid={`${testId}-next-run`}
        >
          {t["com.myoxus.meeting-assistant.series-protocol.next-run"]({
            time: formattedNextAdmission,
          })}
        </MyoxusText>
      ) : null}

      {existingSchedule?.blockedReason ? (
        <SettingsNotice
          tone="warning"
          role="alert"
          data-testid={`${testId}-blocked`}
        >
          {t["com.myoxus.meeting-assistant.series-protocol.blocked"]({
            reason: localizeBlockedReason(existingSchedule.blockedReason, t),
          })}
        </SettingsNotice>
      ) : null}
    </Stack>
  );
}
