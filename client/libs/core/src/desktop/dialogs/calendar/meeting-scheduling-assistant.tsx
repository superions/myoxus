// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import {
  deduplicateReminders,
  type ExternalGuestDraft,
  FolderDestinationPicker,
  type FolderDestinationValue,
  PeopleAudiencePicker,
  type ReminderDraft,
  ReminderListInput,
  rememberAssistantFolder,
  resolveFolderPathLabel,
  TemplateChoicePicker,
  type TemplateChoiceSelection,
} from "@myoxus/core/modules/assistant-controls";
import {
  AvailabilitySlotPanel,
  SERIES_PROTOCOL_DEFAULT_LEAD_MINUTES,
  type SeriesProtocolMode,
  SeriesProtocolScheduleControl,
} from "@myoxus/core/modules/calendar-scheduling";
import { databaseZonedDateTime } from "@myoxus/core/modules/database/shared/schedule";
import type { DialogComponentProps } from "@myoxus/core/modules/dialogs";
import type { WORKSPACE_DIALOG_SCHEMA } from "@myoxus/core/modules/dialogs/constant";
import { IntegrationService } from "@myoxus/core/modules/integration";
import { OrganizeService } from "@myoxus/core/modules/organize";
import {
  RecurrencePreview,
  useRecurrencePreview,
} from "@myoxus/core/modules/recurrence/preview";
import {
  type RecurrenceDraft,
  recurrenceRule,
  RecurrenceRuleFields,
} from "@myoxus/core/modules/recurrence/rule-fields";
import { WorkspaceServerService } from "@myoxus/core/modules/server/services/workspace-server";
import { GlobalStateService } from "@myoxus/core/modules/storage";
import { normalizeTemplateInputs } from "@myoxus/core/modules/template-doc/services/template-inputs";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import { UserFriendlyError } from "@myoxus/error";
import {
  CalendarProtocolTemplateSourceKind,
  type NativeParticipantInput,
  RecurrenceFrequency,
  RecurrenceMode,
  RecurrenceRelativeUnit,
  RecurrenceWeekday,
  type ScheduleMeetingInput,
  type ScheduleMeetingMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { getArtworkUrl } from "@myoxus/theme/artwork";
import {
  AssistantDialogShell,
  Button,
  Card,
  Checkbox,
  FormSelect,
  Group,
  Input,
  MyoxusText,
  notify,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsSwitchRow,
  SimpleGrid,
  Stack,
  Switch,
  Textarea,
} from "@myoxus/ui-facade";
import {
  LocalizedDateInput,
  LocalizedDateTimeInput,
} from "@myoxus/ui-facade/dates";
import dayjs from "dayjs";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

type Props = DialogComponentProps<
  WORKSPACE_DIALOG_SCHEMA["meeting-scheduling"]
>;
type ScheduledResult = ScheduleMeetingMutation["scheduleMeeting"];

const DURATION_PRESETS = [15, 30, 45, 60, 90] as const;

function dateBoundary(value: string, end = false): string {
  const date = new Date(`${value.slice(0, 10)}T00:00:00Z`);
  if (end) date.setUTCDate(date.getUTCDate() + 1);
  return date.toISOString();
}

function normalizeProtocolLocale(language: string): "de" | "en" | "fr" | "es" {
  const base = language.split("-")[0]?.toLowerCase();
  if (base === "de" || base === "fr" || base === "es") return base;
  return "en";
}

/** Matches server `build_meeting_template_variables` date formatting across all 4 locales. */
function formatDateForProtocolTitle(datePart: string, locale: string): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})/.exec(datePart);
  if (!match) return datePart;
  const [, y, m, d] = match;
  const lang = normalizeProtocolLocale(locale);
  if (lang === "de") return `${d}.${m}.${y}`;
  if (lang === "fr" || lang === "es") return `${d}/${m}/${y}`;
  return `${y}-${m}-${d}`;
}

function computeDurationMinutes(
  startsAtCivil: string,
  endsAtCivil: string,
  allDay: boolean,
): number {
  if (allDay) return 60;
  const start = dayjs(startsAtCivil);
  const end = dayjs(endsAtCivil);
  if (!start.isValid() || !end.isValid()) return 45;
  const diff = end.diff(start, "minute");
  return diff > 0 ? Math.min(diff, 480) : 45;
}

function initialScheduleTimes(defaultDate: string | undefined, zone: string) {
  const nowCivil = databaseZonedDateTime(new Date().toISOString(), zone);
  const nextHour = dayjs(nowCivil).startOf("hour").add(1, "hour");
  const datePart = defaultDate?.slice(0, 10) || nextHour.format("YYYY-MM-DD");
  const timePart = defaultDate ? "09:00:00" : nextHour.format("HH:mm:ss");
  const startsAt = `${datePart}T${timePart}`;
  const endsAt = dayjs(startsAt)
    .add(45, "minute")
    .format("YYYY-MM-DDTHH:mm:ss");
  return { startsAt, endsAt };
}

const WEEKDAYS_BY_JS_DAY: readonly RecurrenceWeekday[] = [
  RecurrenceWeekday.Sunday,
  RecurrenceWeekday.Monday,
  RecurrenceWeekday.Tuesday,
  RecurrenceWeekday.Wednesday,
  RecurrenceWeekday.Thursday,
  RecurrenceWeekday.Friday,
  RecurrenceWeekday.Saturday,
];

function weekdayFromCivilDate(value: string): RecurrenceWeekday {
  const parsed = dayjs(value.slice(0, 10));
  return (
    WEEKDAYS_BY_JS_DAY[parsed.isValid() ? parsed.day() : 1] ??
    RecurrenceWeekday.Monday
  );
}

function buildInitialRecurrenceDraft(
  startsAt: string,
  zone: string,
): RecurrenceDraft {
  return {
    mode: RecurrenceMode.Fixed,
    frequency: RecurrenceFrequency.Weekly,
    interval: 1,
    unit: RecurrenceRelativeUnit.Weeks,
    dateOnly: false,
    start: startsAt,
    end: "",
    zone,
    weekdays: [weekdayFromCivilDate(startsAt)],
    day: Number(startsAt.slice(8, 10)) || 1,
    lastDay: false,
    month: Number(startsAt.slice(5, 7)) || 1,
    completionReference: "",
  };
}

/**
 * Flagship 2-step Meeting Scheduling Assistant (`MSA10-08`).
 *
 * Step 1: Event details, participants, recurrence, multi-reminders, and live
 * privacy-hardened availability & free-slot suggestions.
 * Step 2: Protocol template selection + preview, localized title
 * ("Protokoll zum Termin <Name> <Datum>"), Organizer folder, recurring advance
 * generation, live creation summary, and direct idempotent `scheduleMeeting`.
 */
export function MeetingSchedulingAssistantModal(props: Props) {
  const t = useI18n();
  const regional = useRegionalPreferences();
  const defaultZone = regional.timezone || "UTC";
  const calendar = useService(IntegrationService).calendar;
  const workspace = useService(WorkspaceService).workspace;
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const account = useLiveData(server?.account$ ?? null);
  const globalState = useServiceOptional(GlobalStateService)?.globalState;
  const organizeService = useService(OrganizeService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const tags = useLiveData(calendar.tags$);
  const folderRows = useLiveData(organizeService.folderTree.allFolderRows$);

  // Stable session idempotency key guarantees retry safety without duplicates.
  const idempotencyKeyRef = useRef<string>(createOperationUuid());
  const submittingRef = useRef(false);
  const folderTouchedRef = useRef(false);

  const initialTimes = useMemo(
    () => initialScheduleTimes(props.defaultDate, defaultZone),
    // Initialize once on mount so clock ticks do not reset edited times.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );

  const [activeStep, setActiveStep] = useState(0);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [validationError, setValidationError] = useState<string | null>(null);
  const [folderError, setFolderError] = useState<string | null>(null);
  const [completed, setCompleted] = useState<ScheduledResult | null>(null);

  // Step 1 state
  const [title, setTitle] = useState(props.initialTitle ?? "");
  const [tagId, setTagId] = useState("");
  const [location, setLocation] = useState("");
  const [agendaNotes, setAgendaNotes] = useState("");
  const [allMembers, setAllMembers] = useState(false);
  const [selectedUserIds, setSelectedUserIds] = useState<string[]>(() =>
    account?.id ? [account.id] : [],
  );
  const [externalGuests, setExternalGuests] = useState<ExternalGuestDraft[]>(
    [],
  );
  const [allDay, setAllDay] = useState(false);
  const [startsAt, setStartsAt] = useState(initialTimes.startsAt);
  const [endsAt, setEndsAt] = useState(initialTimes.endsAt);
  const [repeat, setRepeat] = useState(false);
  const [recurrenceDraftState, setRecurrenceDraftState] =
    useState<RecurrenceDraft>(() =>
      buildInitialRecurrenceDraft(initialTimes.startsAt, defaultZone),
    );
  const [reminders, setReminders] = useState<ReminderDraft[]>([
    { minutesBefore: 15, channel: "in_app" },
  ]);
  const remindersInitializedRef = useRef(false);

  // Step 2 state
  const [autoCreateProtocol, setAutoCreateProtocol] = useState(true);
  const [selectedTemplate, setSelectedTemplate] =
    useState<TemplateChoiceSelection | null>(null);
  const [extraInputValues, setExtraInputValues] = useState<
    Record<string, string>
  >({});
  const [templateInputInfo, setTemplateInputInfo] = useState<{
    inputNames: readonly string[];
    blocked: boolean;
    loading: boolean;
  }>({ inputNames: [], blocked: false, loading: false });
  const [protocolTitle, setProtocolTitle] = useState("");
  const [protocolTitleManual, setProtocolTitleManual] = useState(false);
  const [folderValue, setFolderValue] = useState<FolderDestinationValue>({
    folderId: null,
    newFolderName: "",
    creatingNew: false,
  });
  const [seriesMode, setSeriesMode] = useState<SeriesProtocolMode>("advance");
  const [leadMinutes, setLeadMinutes] = useState<number>(
    SERIES_PROTOCOL_DEFAULT_LEAD_MINUTES,
  );
  const [createFirstImmediately, setCreateFirstImmediately] = useState(true);
  const [openProtocolAfter, setOpenProtocolAfter] = useState(true);

  const activeZone = repeat
    ? recurrenceDraftState.zone || defaultZone
    : defaultZone;

  // Ensure workspace calendar tags & default reminder settings are loaded.
  useEffect(() => {
    let active = true;
    void calendar.listTags().catch(() => undefined);
    void calendar
      .getSettings()
      .then((settings) => {
        if (!active || remindersInitializedRef.current) return;
        remindersInitializedRef.current = true;
        if (
          settings?.defaultReminderOffsetMinutes !== null &&
          settings?.defaultReminderOffsetMinutes !== undefined
        ) {
          setReminders([
            {
              minutesBefore: settings.defaultReminderOffsetMinutes,
              channel: "in_app",
            },
          ]);
        }
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [calendar]);

  // Pre-select signed-in organizer once account resolves if user hasn't picked anyone yet.
  const organizerSeededRef = useRef(selectedUserIds.length > 0);
  useEffect(() => {
    if (organizerSeededRef.current || !account?.id) return;
    organizerSeededRef.current = true;
    setSelectedUserIds([account.id]);
  }, [account?.id]);

  // Keep default protocol title synced to meeting title + date until manually edited.
  const defaultProtocolTitle = useMemo(() => {
    const meetingTitle =
      title.trim() || t["com.myoxus.integration.calendar.untitled-event"]();
    const formattedDate = formatDateForProtocolTitle(
      startsAt.slice(0, 10),
      t.language,
    );
    return t["com.myoxus.meeting-assistant.protocol.title-default"]({
      title: meetingTitle,
      date: formattedDate,
    });
  }, [startsAt, t, title]);

  useEffect(() => {
    if (!protocolTitleManual) {
      setProtocolTitle(defaultProtocolTitle);
    }
  }, [defaultProtocolTitle, protocolTitleManual]);

  // Keep the untouched recurrence draft aligned with the chosen start date
  // while recurrence is toggled off so toggling it on produces a valid rule.
  useEffect(() => {
    if (repeat) return;
    const weekday = weekdayFromCivilDate(startsAt);
    const day = Number(startsAt.slice(8, 10)) || 1;
    const month = Number(startsAt.slice(5, 7)) || 1;
    setRecurrenceDraftState((prev) => ({
      ...prev,
      weekdays: [weekday],
      day,
      month,
    }));
  }, [repeat, startsAt]);

  const durationMinutes = useMemo(
    () => computeDurationMinutes(startsAt, endsAt, allDay),
    [allDay, endsAt, startsAt],
  );

  // Preserve user-selected `recurrenceDraftState.zone` instead of overwriting
  // with `regional.timezone`.
  const effectiveRecurrenceDraft: RecurrenceDraft = useMemo(
    () => ({
      ...recurrenceDraftState,
      dateOnly: allDay,
      start: startsAt,
      zone: recurrenceDraftState.zone || defaultZone,
    }),
    [allDay, defaultZone, recurrenceDraftState, startsAt],
  );

  const compiledRecurrence = useMemo(
    () => (repeat ? recurrenceRule(effectiveRecurrenceDraft) : null),
    [effectiveRecurrenceDraft, repeat],
  );

  const previewIdentity =
    server && account
      ? `${workspace.id}:${server.id}:${server.baseUrl}:${account.id}`
      : "";
  const recurrencePreview = useRecurrencePreview(
    server,
    previewIdentity,
    workspace.id,
    repeat ? compiledRecurrence : null,
  );

  const recurrenceInvalid =
    repeat &&
    (!compiledRecurrence?.fixed ||
      recurrencePreview.isLoading ||
      Boolean(recurrencePreview.error) ||
      !recurrencePreview.data?.workspace?.recurrencePreview?.length);

  const isAdvanceRecurring =
    repeat && autoCreateProtocol && seriesMode === "advance";

  const willCreateImmediateProtocol =
    autoCreateProtocol &&
    (!repeat || seriesMode !== "advance" || createFirstImmediately);

  const handleApplyDuration = (minutes: number) => {
    setAllDay(false);
    const baseStart = startsAt.includes("T")
      ? startsAt
      : `${startsAt.slice(0, 10)}T09:00:00`;
    const nextEnd = dayjs(baseStart)
      .add(minutes, "minute")
      .format("YYYY-MM-DDTHH:mm:ss");
    setStartsAt(baseStart);
    setEndsAt(nextEnd);
    setRecurrenceDraftState((prev) => ({
      ...prev,
      end: prev.end
        ? prev.end.length === 10
          ? `${prev.end}T23:59:59`
          : prev.end
        : "",
    }));
    setValidationError(null);
  };

  const handleToggleAllDay = (nextAllDay: boolean) => {
    setAllDay(nextAllDay);
    if (nextAllDay) {
      setStartsAt(startsAt.slice(0, 10));
      setEndsAt(endsAt.slice(0, 10));
      setRecurrenceDraftState((prev) => ({
        ...prev,
        end: prev.end ? prev.end.slice(0, 10) : "",
      }));
    } else {
      const startDay = startsAt.slice(0, 10);
      const startCivil = `${startDay}T09:00:00`;
      setStartsAt(startCivil);
      setEndsAt(
        dayjs(startCivil).add(45, "minute").format("YYYY-MM-DDTHH:mm:ss"),
      );
      setRecurrenceDraftState((prev) => ({
        ...prev,
        end: prev.end
          ? prev.end.length === 10
            ? `${prev.end}T23:59:59`
            : prev.end
          : "",
      }));
    }
    setValidationError(null);
  };

  const handleStartChange = (nextStart: string | null) => {
    if (!nextStart) return;
    if (allDay) {
      const day = nextStart.slice(0, 10);
      setStartsAt(day);
      if (endsAt.slice(0, 10) < day) setEndsAt(day);
    } else {
      const normalized = nextStart.replace(" ", "T");
      const withSec =
        normalized.length === 16 ? `${normalized}:00` : normalized;
      setStartsAt(withSec);
      setEndsAt(
        dayjs(withSec)
          .add(durationMinutes, "minute")
          .format("YYYY-MM-DDTHH:mm:ss"),
      );
    }
    setValidationError(null);
  };

  const handleEndChange = (nextEnd: string | null) => {
    if (!nextEnd) return;
    if (allDay) {
      setEndsAt(nextEnd.slice(0, 10));
    } else {
      const normalized = nextEnd.replace(" ", "T");
      setEndsAt(normalized.length === 16 ? `${normalized}:00` : normalized);
    }
    setValidationError(null);
  };

  const validateStep1 = (): boolean => {
    if (!title.trim()) {
      setValidationError(
        t["com.myoxus.integration.calendar.event-dialog.missing-title"](),
      );
      return false;
    }
    if (!startsAt || !endsAt) {
      setValidationError(
        t["com.myoxus.integration.calendar.event-dialog.missing-date"](),
      );
      return false;
    }
    if (allDay) {
      if (endsAt.slice(0, 10) < startsAt.slice(0, 10)) {
        setValidationError(
          t["com.myoxus.integration.calendar.event-dialog.missing-date"](),
        );
        return false;
      }
    } else if (!dayjs(endsAt).isAfter(dayjs(startsAt))) {
      setValidationError(
        t["com.myoxus.integration.calendar.event-dialog.missing-date"](),
      );
      return false;
    }
    if (recurrenceInvalid) {
      setValidationError(
        t["com.myoxus.meeting-assistant.validation.recurrence-invalid"](),
      );
      return false;
    }
    setValidationError(null);
    return true;
  };

  const validateStep2 = (): boolean => {
    setFolderError(null);
    if (!autoCreateProtocol) {
      setValidationError(null);
      return true;
    }
    if (!selectedTemplate) {
      setValidationError(
        t["com.myoxus.meeting-assistant.validation.missing-template"](),
      );
      return false;
    }
    if (isAdvanceRecurring && templateInputInfo.blocked) {
      setValidationError(
        templateInputInfo.inputNames.length > 0
          ? t["com.myoxus.assistant-controls.template.manual-inputs-blocked"]()
          : t["com.myoxus.assistant-controls.template.inspect-error"](),
      );
      return false;
    }
    if (
      !isAdvanceRecurring &&
      willCreateImmediateProtocol &&
      templateInputInfo.inputNames.length > 0
    ) {
      try {
        normalizeTemplateInputs(templateInputInfo.inputNames, extraInputValues);
      } catch {
        setValidationError(
          t["com.myoxus.meeting-assistant.validation.missing-extra-inputs"](),
        );
        return false;
      }
    }
    if (folderValue.creatingNew && !folderValue.newFolderName.trim()) {
      const msg =
        t["com.myoxus.meeting-assistant.validation.missing-folder-name"]();
      setFolderError(msg);
      setValidationError(msg);
      return false;
    }
    setValidationError(null);
    return true;
  };

  const handleSubmit = useCallback(async () => {
    if (submittingRef.current) return;
    if (!validateStep1() || !validateStep2()) return;

    submittingRef.current = true;
    setSubmitting(true);
    setSubmitError(null);
    try {
      let resolvedStartIso: string;
      let resolvedEndIso: string;
      if (allDay) {
        resolvedStartIso = dateBoundary(startsAt, false);
        resolvedEndIso = dateBoundary(endsAt, true);
      } else {
        const [startUtc, endUtc] = await Promise.all([
          calendar.resolveWallTime(startsAt, activeZone),
          calendar.resolveWallTime(endsAt, activeZone),
        ]);
        if (
          !startUtc ||
          !endUtc ||
          new Date(endUtc).getTime() <= new Date(startUtc).getTime()
        ) {
          setValidationError(
            t["com.myoxus.integration.calendar.event-dialog.time-invalid"](),
          );
          setActiveStep(0);
          return;
        }
        resolvedStartIso = startUtc;
        resolvedEndIso = endUtc;
      }

      const participants: NativeParticipantInput[] = [];
      if (!allMembers) {
        for (const userId of new Set(selectedUserIds)) {
          if (userId) participants.push({ userId });
        }
      }
      for (const guest of externalGuests) {
        const email = guest.email.trim().toLowerCase();
        if (email) {
          participants.push({
            email,
            displayName: guest.displayName?.trim() || undefined,
          });
        }
      }

      const protocolLocale = normalizeProtocolLocale(t.language);
      const trimmedNewFolder = folderValue.newFolderName.trim() || undefined;
      const resolvedFolderId = trimmedNewFolder
        ? undefined
        : (folderValue.folderId ?? undefined);

      const templateRef =
        autoCreateProtocol && selectedTemplate
          ? {
              templateSourceKind: selectedTemplate.sourceKind,
              templateRevisionId:
                selectedTemplate.sourceKind ===
                CalendarProtocolTemplateSourceKind.REGISTRY_REVISION
                  ? (selectedTemplate.revisionId ?? undefined)
                  : undefined,
              templateDocExternalId:
                selectedTemplate.sourceKind ===
                CalendarProtocolTemplateSourceKind.WORKSPACE_DOC
                  ? (selectedTemplate.docExternalId ?? undefined)
                  : undefined,
            }
          : null;

      let extraInputs: Array<{ key: string; value: string }> | undefined;
      if (
        !isAdvanceRecurring &&
        willCreateImmediateProtocol &&
        templateInputInfo.inputNames.length > 0
      ) {
        const normalized = normalizeTemplateInputs(
          templateInputInfo.inputNames,
          extraInputValues,
        );
        extraInputs = templateInputInfo.inputNames.map((name) => ({
          key: name,
          value: normalized[name] ?? "",
        }));
      }

      const uniqueReminders = deduplicateReminders(reminders);

      // When creating both an immediate protocol and an advance schedule with a
      // new folder, only pass `newFolderName` on `protocol` so the server
      // reuses `immediate_folder_id` instead of creating two duplicate folders.
      const scheduleFolderProps =
        willCreateImmediateProtocol && trimmedNewFolder
          ? {}
          : {
              folderId: resolvedFolderId,
              newFolderName: trimmedNewFolder,
            };

      const input: Omit<ScheduleMeetingInput, "workspaceId"> = {
        idempotencyKey: idempotencyKeyRef.current,
        title: title.trim(),
        location: location.trim() || undefined,
        startsAt: resolvedStartIso,
        endsAt: resolvedEndIso,
        allDay,
        allMembers,
        participants: participants.length > 0 ? participants : undefined,
        tagId: tagId || undefined,
        descriptionDelta: agendaNotes.trim()
          ? { text: agendaNotes.trim() }
          : undefined,
        recurrence:
          repeat && compiledRecurrence?.fixed
            ? compiledRecurrence.fixed
            : undefined,
        reminders: uniqueReminders.map((item) => ({
          minutesBefore: item.minutesBefore,
          channel: item.channel,
        })),
        protocol:
          templateRef && willCreateImmediateProtocol
            ? {
                ...templateRef,
                locale: protocolLocale,
                folderId: resolvedFolderId,
                newFolderName: trimmedNewFolder,
                // Omit `titleOverride` when untouched so server formats the canonical
                // localized title consistently across occurrence 1 and series occurrences.
                titleOverride:
                  protocolTitleManual && protocolTitle.trim()
                    ? protocolTitle.trim()
                    : undefined,
                extraInputs,
                sharedSeriesProtocol:
                  repeat && seriesMode === "shared" ? true : undefined,
              }
            : undefined,
        protocolSchedule:
          templateRef && isAdvanceRecurring
            ? {
                ...templateRef,
                leadMinutes,
                locale: protocolLocale,
                ...scheduleFolderProps,
              }
            : undefined,
      };

      const result = await calendar.scheduleMeeting(input);
      if (calendar.refreshFailed$.value) {
        notify({ title: t["com.myoxus.integration.calendar.saved-refresh"]() });
      }
      if (result.folderId) {
        rememberAssistantFolder(
          globalState,
          workspace.id,
          "meeting-protocol",
          result.folderId,
        );
      }

      if (openProtocolAfter && result.protocolExternalId && workbench) {
        props.close({
          eventId: result.event.id,
          protocolExternalId: result.protocolExternalId,
          folderId: result.folderId ?? null,
        });
        workbench.openDoc(result.protocolExternalId);
        return;
      }

      setCompleted(result);
    } catch (error) {
      console.error("Failed to schedule meeting", error);
      const detail =
        error instanceof UserFriendlyError ? error.message : String(error);
      setSubmitError(
        detail || t["com.myoxus.meeting-assistant.submit.error"](),
      );
    } finally {
      submittingRef.current = false;
      setSubmitting(false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    activeZone,
    agendaNotes,
    allDay,
    allMembers,
    autoCreateProtocol,
    calendar,
    compiledRecurrence,
    createFirstImmediately,
    endsAt,
    externalGuests,
    extraInputValues,
    folderValue,
    globalState,
    isAdvanceRecurring,
    leadMinutes,
    location,
    openProtocolAfter,
    props,
    protocolTitle,
    protocolTitleManual,
    reminders,
    repeat,
    selectedTemplate,
    selectedUserIds,
    seriesMode,
    startsAt,
    t,
    tagId,
    templateInputInfo,
    title,
    willCreateImmediateProtocol,
    workbench,
    workspace.id,
  ]);

  const tagSelectData = useMemo(
    () => [
      {
        value: "",
        label: t["com.myoxus.integration.calendar.event-dialog.no-tag"](),
      },
      ...tags.map((tag) => ({ value: tag.id, label: tag.name })),
    ],
    [t, tags],
  );

  const formattedEventWindow = useMemo(() => {
    const startDay = startsAt.slice(0, 10);
    const endDay = endsAt.slice(0, 10);
    const startDayText = formatDateForProtocolTitle(startDay, t.language);
    const endDayText = formatDateForProtocolTitle(endDay, t.language);
    if (allDay) {
      const range =
        endDay && endDay !== startDay
          ? `${startDayText} – ${endDayText}`
          : startDayText;
      return `${range} · ${t["com.myoxus.integration.calendar.all-day"]()}`;
    }
    if (endDay && endDay !== startDay) {
      return `${startDayText} ${startsAt.slice(11, 16)} – ${endDayText} ${endsAt.slice(11, 16)} (${activeZone})`;
    }
    return `${startDayText} · ${startsAt.slice(11, 16)}–${endsAt.slice(11, 16)} (${activeZone})`;
  }, [activeZone, allDay, endsAt, startsAt, t]);

  const audienceSummary = useMemo(() => {
    if (allMembers) {
      const base =
        t["com.myoxus.integration.calendar.event-dialog.all-members"]();
      return externalGuests.length > 0
        ? `${base} + ${externalGuests.length}`
        : base;
    }
    const total = selectedUserIds.length + externalGuests.length;
    return t["com.myoxus.meeting-assistant.summary.participants-count"]({
      count: String(total),
    });
  }, [allMembers, externalGuests.length, selectedUserIds.length, t]);

  const folderSummaryLabel = useMemo(() => {
    if (folderValue.newFolderName.trim()) {
      return folderValue.newFolderName.trim();
    }
    return resolveFolderPathLabel(folderRows, folderValue.folderId);
  }, [folderRows, folderValue.folderId, folderValue.newFolderName]);

  const reminderSummary = useMemo(() => {
    const unique = deduplicateReminders(reminders);
    if (unique.length === 0) {
      return t["com.myoxus.assistant-controls.reminders.empty"]();
    }
    const formatOffset = (minutes: number): string => {
      switch (minutes) {
        case 0:
          return t[
            "com.myoxus.integration.calendar.event-dialog.reminder.at-start"
          ]();
        case 5:
          return t["com.myoxus.common.reminder.before.5min"]();
        case 15:
          return t["com.myoxus.common.reminder.before.15min"]();
        case 30:
          return t["com.myoxus.common.reminder.before.30min"]();
        case 60:
          return t["com.myoxus.common.reminder.before.1h"]();
        case 1440:
          return t["com.myoxus.common.reminder.before.1d"]();
        default:
          return t["com.myoxus.common.reminder.before-duration"]({
            duration: t["com.myoxus.meeting-assistant.duration.minutes"]({
              count: String(minutes),
            }),
          });
      }
    };
    return unique
      .map((item) => {
        const channelLabel =
          item.channel === "email"
            ? t["com.myoxus.assistant-controls.reminders.channel.email"]()
            : t["com.myoxus.assistant-controls.reminders.channel.in-app"]();
        return `${formatOffset(item.minutesBefore)} (${channelLabel})`;
      })
      .join(", ");
  }, [reminders, t]);

  const leadTimeLabel = useMemo(() => {
    const map: Record<number, string> = {
      1440: t["com.myoxus.meeting-assistant.series-protocol.lead.1d"](),
      4320: t["com.myoxus.meeting-assistant.series-protocol.lead.3d"](),
      10080: t["com.myoxus.meeting-assistant.series-protocol.lead.1w"](),
      20160: t["com.myoxus.meeting-assistant.series-protocol.lead.2w"](),
      40320: t["com.myoxus.meeting-assistant.series-protocol.lead.4w"](),
    };
    return map[leadMinutes] ?? `${leadMinutes} min`;
  }, [leadMinutes, t]);

  const steps = useMemo(
    () => [
      {
        id: "schedule",
        label: t["com.myoxus.meeting-assistant.step.schedule"](),
      },
      {
        id: "protocol",
        label: t["com.myoxus.meeting-assistant.step.protocol"](),
      },
    ],
    [t],
  );

  const step1Main = (
    <Stack gap="sm" data-testid="meeting-assistant-step-1">
      <Input
        label={t["com.myoxus.integration.calendar.event-dialog.title"]()}
        value={title}
        disabled={submitting}
        placeholder={t[
          "com.myoxus.integration.calendar.event-dialog.title-placeholder"
        ]()}
        onChange={(nextTitle) => {
          setTitle(nextTitle);
          if (validationError) setValidationError(null);
        }}
        data-testid="meeting-assistant-title-input"
      />

      <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="sm">
        <FormSelect
          label={t["com.myoxus.integration.calendar.event-dialog.tag"]()}
          value={tagId}
          disabled={submitting}
          data={tagSelectData}
          onChange={(nextTag) => setTagId(nextTag ?? "")}
          data-testid="meeting-assistant-tag-select"
        />
        <Input
          label={t["com.myoxus.meeting-assistant.location.label"]()}
          value={location}
          disabled={submitting}
          placeholder={t["com.myoxus.meeting-assistant.location.placeholder"]()}
          onChange={setLocation}
          data-testid="meeting-assistant-location-input"
        />
      </SimpleGrid>

      <Textarea
        label={t["com.myoxus.meeting-assistant.agenda.label"]()}
        placeholder={t["com.myoxus.meeting-assistant.agenda.placeholder"]()}
        value={agendaNotes}
        disabled={submitting}
        autosize
        minRows={2}
        maxRows={4}
        onChange={setAgendaNotes}
        data-testid="meeting-assistant-agenda-input"
      />

      <PeopleAudiencePicker
        allMembers={allMembers}
        selectedUserIds={selectedUserIds}
        externalGuests={externalGuests}
        onAllMembersChange={(next) => {
          organizerSeededRef.current = true;
          setAllMembers(next);
        }}
        onSelectedUserIdsChange={(nextIds) => {
          organizerSeededRef.current = true;
          setSelectedUserIds(nextIds);
        }}
        onExternalGuestsChange={setExternalGuests}
        disabled={submitting}
      />

      <Stack gap="xs">
        <MyoxusText typographySlot="dense-label">
          {t["com.myoxus.meeting-assistant.duration.label"]()}
        </MyoxusText>
        <Group gap="xs" wrap="wrap">
          {DURATION_PRESETS.map((minutes) => (
            <Button
              key={minutes}
              size="compact"
              variant={
                !allDay && durationMinutes === minutes ? "primary" : "secondary"
              }
              disabled={submitting}
              onClick={() => handleApplyDuration(minutes)}
              data-testid={`meeting-assistant-duration-${minutes}`}
            >
              {t["com.myoxus.meeting-assistant.duration.minutes"]({
                count: String(minutes),
              })}
            </Button>
          ))}
          <Button
            size="compact"
            variant={allDay ? "primary" : "secondary"}
            disabled={submitting}
            onClick={() => handleToggleAllDay(!allDay)}
            data-testid="meeting-assistant-duration-all-day"
          >
            {t["com.myoxus.integration.calendar.all-day"]()}
          </Button>
        </Group>
      </Stack>

      <SimpleGrid cols={{ base: 1, sm: 2 }} spacing="sm">
        {allDay ? (
          <>
            <LocalizedDateInput
              label={t["com.myoxus.integration.calendar.event-dialog.start"]()}
              locale={t.language}
              value={startsAt.slice(0, 10)}
              disabled={submitting}
              onChange={handleStartChange}
              data-testid="meeting-assistant-start-input"
            />
            <LocalizedDateInput
              label={t["com.myoxus.integration.calendar.event-dialog.end"]()}
              locale={t.language}
              value={endsAt.slice(0, 10)}
              disabled={submitting}
              onChange={handleEndChange}
              data-testid="meeting-assistant-end-input"
            />
          </>
        ) : (
          <>
            <LocalizedDateTimeInput
              label={t["com.myoxus.integration.calendar.event-dialog.start"]()}
              locale={t.language}
              value={startsAt.replace("T", " ")}
              disabled={submitting}
              onChange={handleStartChange}
              data-testid="meeting-assistant-start-input"
            />
            <LocalizedDateTimeInput
              label={t["com.myoxus.integration.calendar.event-dialog.end"]()}
              locale={t.language}
              value={endsAt.replace("T", " ")}
              disabled={submitting}
              onChange={handleEndChange}
              data-testid="meeting-assistant-end-input"
            />
          </>
        )}
      </SimpleGrid>

      <MyoxusText tone="secondary" typographySlot="caption">
        {t["com.myoxus.common.timezone"]()}: {activeZone}
      </MyoxusText>

      <Stack gap="xs">
        <Switch
          checked={repeat}
          disabled={submitting}
          onChange={setRepeat}
          testId="meeting-assistant-repeat-switch"
        >
          {t["com.myoxus.recurrence.repeat"]()}
        </Switch>
        {repeat ? (
          <Card padding="sm" data-testid="meeting-assistant-recurrence-panel">
            <Stack gap="sm">
              <RecurrenceRuleFields
                value={effectiveRecurrenceDraft}
                onChange={setRecurrenceDraftState}
                disabled={submitting}
                allowCompletion={false}
                boundStart
              />
              <RecurrencePreview
                result={recurrencePreview}
                conditional={false}
              />
            </Stack>
          </Card>
        ) : null}
      </Stack>

      <ReminderListInput
        reminders={reminders}
        onChange={(nextReminders) => {
          remindersInitializedRef.current = true;
          setReminders(nextReminders);
        }}
        disabled={submitting}
      />
    </Stack>
  );

  const step1Aside = (
    <AvailabilitySlotPanel
      startsAtCivil={startsAt}
      endsAtCivil={endsAt}
      timezone={activeZone}
      allDay={allDay}
      allMembers={allMembers}
      userIds={selectedUserIds}
      durationMinutes={durationMinutes}
      disabled={submitting}
      onSelectCivilRange={({ startsAtCivil, endsAtCivil }) => {
        setStartsAt(startsAtCivil);
        setEndsAt(endsAtCivil);
        setValidationError(null);
      }}
    />
  );

  const step2Main = (
    <Stack gap="md" data-testid="meeting-assistant-step-2">
      <SettingsSwitchRow
        label={t["com.myoxus.meeting-assistant.protocol.auto-create"]()}
        description={t[
          "com.myoxus.meeting-assistant.protocol.auto-create.desc"
        ]()}
        checked={autoCreateProtocol}
        disabled={submitting}
        testId="meeting-assistant-auto-protocol-switch"
        onChange={(checked) => {
          setAutoCreateProtocol(checked);
          setValidationError(null);
          setFolderError(null);
        }}
      />

      {autoCreateProtocol ? (
        <Stack gap="md">
          <TemplateChoicePicker
            defaultCategory="meeting"
            allowAllToggle
            allowManualInputs={!isAdvanceRecurring}
            value={selectedTemplate}
            onChange={(next) => {
              setSelectedTemplate(next);
              setValidationError(null);
            }}
            extraInputValues={extraInputValues}
            onExtraInputValuesChange={setExtraInputValues}
            onRequiredInputsChange={setTemplateInputInfo}
            showPreview
            disabled={submitting}
          />

          {willCreateImmediateProtocol ? (
            <Input
              label={t["com.myoxus.meeting-assistant.protocol.title-label"]()}
              value={protocolTitle}
              disabled={submitting}
              onChange={(nextValue) => {
                setProtocolTitle(nextValue);
                setProtocolTitleManual(true);
              }}
              data-testid="meeting-assistant-protocol-title-input"
            />
          ) : null}

          <FolderDestinationPicker
            scopeKey="meeting-protocol"
            value={folderValue}
            restoreRemembered={!folderTouchedRef.current}
            error={folderError}
            onChange={(next) => {
              folderTouchedRef.current = true;
              setFolderValue(next);
              setFolderError(null);
              setValidationError(null);
            }}
            disabled={submitting}
          />

          {repeat ? (
            <SeriesProtocolScheduleControl
              mode={seriesMode}
              leadMinutes={leadMinutes}
              createFirstImmediately={createFirstImmediately}
              showSharedOption
              showFirstImmediatelyToggle
              timezone={activeZone}
              disabled={submitting}
              onModeChange={(nextMode) => {
                setSeriesMode(nextMode);
                setValidationError(null);
              }}
              onLeadMinutesChange={setLeadMinutes}
              onCreateFirstImmediatelyChange={setCreateFirstImmediately}
            />
          ) : null}
        </Stack>
      ) : null}
    </Stack>
  );

  const step2Aside = (
    <Stack gap="md" data-testid="meeting-assistant-summary">
      <Card padding="md">
        <Stack gap="sm">
          <MyoxusText typographySlot="card-title">
            {t["com.myoxus.meeting-assistant.summary.title"]()}
          </MyoxusText>
          <SettingsDefinitionList>
            <SettingsDefinitionItem
              label={t["com.myoxus.meeting-assistant.summary.event"]()}
            >
              <Stack gap={0}>
                <MyoxusText typographySlot="dense-label">
                  {title.trim() || "—"}
                </MyoxusText>
                <MyoxusText tone="secondary" typographySlot="caption">
                  {formattedEventWindow}
                </MyoxusText>
                {location.trim() ? (
                  <MyoxusText tone="secondary" typographySlot="caption">
                    {location.trim()}
                  </MyoxusText>
                ) : null}
              </Stack>
            </SettingsDefinitionItem>

            <SettingsDefinitionItem
              label={t["com.myoxus.meeting-assistant.summary.participants"]()}
            >
              <MyoxusText>{audienceSummary}</MyoxusText>
            </SettingsDefinitionItem>

            <SettingsDefinitionItem
              label={t["com.myoxus.meeting-assistant.summary.reminders"]()}
            >
              <MyoxusText>{reminderSummary}</MyoxusText>
            </SettingsDefinitionItem>

            <SettingsDefinitionItem
              label={t["com.myoxus.meeting-assistant.summary.protocol"]()}
            >
              {autoCreateProtocol ? (
                <Stack gap={0}>
                  <MyoxusText typographySlot="dense-label">
                    {willCreateImmediateProtocol
                      ? protocolTitle.trim() || defaultProtocolTitle
                      : t[
                          "com.myoxus.meeting-assistant.summary.protocol-advance-later"
                        ]()}
                  </MyoxusText>
                  {selectedTemplate ? (
                    <MyoxusText tone="secondary" typographySlot="caption">
                      {selectedTemplate.title}
                    </MyoxusText>
                  ) : null}
                </Stack>
              ) : (
                <MyoxusText tone="secondary">
                  {t["com.myoxus.meeting-assistant.summary.protocol-none"]()}
                </MyoxusText>
              )}
            </SettingsDefinitionItem>

            {autoCreateProtocol && folderSummaryLabel ? (
              <SettingsDefinitionItem
                label={t["com.myoxus.meeting-assistant.summary.folder"]()}
              >
                <MyoxusText>{folderSummaryLabel}</MyoxusText>
              </SettingsDefinitionItem>
            ) : null}

            {isAdvanceRecurring ? (
              <SettingsDefinitionItem
                label={t[
                  "com.myoxus.meeting-assistant.summary.series-schedule"
                ]()}
              >
                <MyoxusText>{leadTimeLabel}</MyoxusText>
              </SettingsDefinitionItem>
            ) : null}
          </SettingsDefinitionList>
        </Stack>
      </Card>

      {willCreateImmediateProtocol ? (
        <Checkbox
          checked={openProtocolAfter}
          disabled={submitting}
          label={t["com.myoxus.meeting-assistant.protocol.open-after"]()}
          onChange={(event) =>
            setOpenProtocolAfter(event.currentTarget.checked)
          }
          data-testid="meeting-assistant-open-protocol-after"
        />
      ) : null}
    </Stack>
  );

  const errorBanner = submitError
    ? {
        message: submitError,
        retryLabel: t.Retry(),
        onRetry: () => void handleSubmit(),
      }
    : validationError
      ? { message: validationError }
      : null;

  const closeWithCompleted = useCallback(() => {
    if (!completed) {
      props.close(null);
      return;
    }
    props.close({
      eventId: completed.event.id,
      protocolExternalId: completed.protocolExternalId ?? null,
      folderId: completed.folderId ?? null,
    });
  }, [completed, props]);

  const completionState = completed
    ? {
        title: t["com.myoxus.meeting-assistant.completion.title"](),
        description: completed.protocolExternalId
          ? t["com.myoxus.meeting-assistant.completion.desc-with-protocol"]()
          : t["com.myoxus.meeting-assistant.completion.desc-event-only"](),
        artwork: {
          lightSrc: getArtworkUrl("assistant-all-set"),
        },
        details: (
          <Card padding="sm">
            <Stack gap="xs">
              <MyoxusText typographySlot="card-title">
                {completed.event.title}
              </MyoxusText>
              <MyoxusText tone="secondary" typographySlot="body-small">
                {formattedEventWindow}
              </MyoxusText>
            </Stack>
          </Card>
        ),
        primaryAction: completed.protocolExternalId
          ? {
              label:
                t["com.myoxus.meeting-assistant.completion.open-protocol"](),
              testId: "meeting-assistant-completion-open-protocol",
              onClick: () => {
                const protocolExternalId = completed.protocolExternalId;
                closeWithCompleted();
                if (protocolExternalId) {
                  workbench?.openDoc(protocolExternalId);
                }
              },
            }
          : {
              label: t["com.myoxus.member.invite.done"](),
              testId: "meeting-assistant-completion-done",
              onClick: closeWithCompleted,
            },
        secondaryAction: completed.protocolExternalId
          ? {
              label: t["com.myoxus.member.invite.done"](),
              testId: "meeting-assistant-completion-done",
              onClick: closeWithCompleted,
            }
          : undefined,
      }
    : null;

  const isStep1 = activeStep === 0;

  return (
    <AssistantDialogShell
      open
      busy={submitting}
      onOpenChange={(open) => {
        if (!open) closeWithCompleted();
      }}
      title={t["com.myoxus.meeting-assistant.title"]()}
      subtitle={t["com.myoxus.meeting-assistant.subtitle"]()}
      steps={steps}
      activeStep={activeStep}
      stepperAriaLabel={t["com.myoxus.meeting-assistant.stepper-aria"]()}
      interactiveSteps
      onStepChange={(nextIndex) => {
        if (nextIndex === 1 && !validateStep1()) return;
        setValidationError(null);
        setActiveStep(nextIndex);
      }}
      headerArtwork={{
        lightSrc: getArtworkUrl("assistant-prepare-meeting"),
      }}
      main={isStep1 ? step1Main : step2Main}
      aside={isStep1 ? step1Aside : step2Aside}
      error={errorBanner}
      completion={completionState}
      backLabel={isStep1 ? undefined : t["com.myoxus.editor.note.back"]()}
      onBack={
        isStep1
          ? undefined
          : () => {
              setValidationError(null);
              setSubmitError(null);
              setFolderError(null);
              setActiveStep(0);
            }
      }
      cancelLabel={t.Cancel()}
      onCancel={() => props.close(null)}
      primaryLabel={
        isStep1
          ? t["common.next"]()
          : willCreateImmediateProtocol
            ? t["com.myoxus.meeting-assistant.submit.with-protocol"]()
            : t["com.myoxus.meeting-assistant.submit.event-only"]()
      }
      primaryDisabled={
        isStep1
          ? recurrenceInvalid
          : recurrenceInvalid ||
            (autoCreateProtocol &&
              (templateInputInfo.loading ||
                (isAdvanceRecurring && templateInputInfo.blocked)))
      }
      primaryLoading={submitting}
      primaryTestId={
        isStep1 ? "meeting-assistant-next" : "meeting-assistant-submit"
      }
      onPrimary={() => {
        if (isStep1) {
          if (validateStep1()) setActiveStep(1);
        } else {
          void handleSubmit();
        }
      }}
      testId="meeting-scheduling-assistant-dialog"
      returnFocusRef={props.returnFocusRef}
    />
  );
}
