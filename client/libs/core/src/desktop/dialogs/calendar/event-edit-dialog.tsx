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
  TemplateChoicePicker,
  type TemplateChoiceSelection,
} from "@myoxus/core/modules/assistant-controls";
import {
  AvailabilitySlotPanel,
  SERIES_PROTOCOL_DEFAULT_LEAD_MINUTES,
  type SeriesProtocolMode,
  SeriesProtocolScheduleControl,
} from "@myoxus/core/modules/calendar-scheduling";
import type { DialogComponentProps } from "@myoxus/core/modules/dialogs";
import type { WORKSPACE_DIALOG_SCHEMA } from "@myoxus/core/modules/dialogs/constant";
import { DocsService } from "@myoxus/core/modules/doc";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server/services/workspace-server";
import { GlobalStateService } from "@myoxus/core/modules/storage";
import { normalizeTemplateInputs } from "@myoxus/core/modules/template-doc/services/template-inputs";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  CalendarEventOrigin,
  type CalendarEventQuery,
  CalendarProtocolTemplateSourceKind,
  CalendarTimingAction,
  NativeEventScope,
  RecurrenceFrequency,
  RecurrenceLifecycle,
  RecurrenceMode,
  RecurrenceRelativeUnit,
  RecurrenceWeekday,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { OpenInNewIcon, PageIcon, PlusIcon } from "@myoxus/icons/react";
import {
  Box,
  Button,
  Card,
  Checkbox,
  DialogFooterActions,
  Divider,
  FormSelect,
  Group,
  IconButton,
  Input,
  Modal,
  MyoxusText,
  notify,
  ResponsiveGrid,
  SettingsNotice,
  Stack,
  Switch,
  Textarea,
} from "@myoxus/ui-facade";
import {
  LocalizedDateInput,
  LocalizedDateTimeInput,
} from "@myoxus/ui-facade/dates";
import dayjs from "dayjs";
import { useEffect, useMemo, useRef, useState } from "react";
import useSWR from "swr";

import { databaseZonedDateTime } from "../../../modules/database/shared/schedule";
import { IntegrationService } from "../../../modules/integration";
import {
  RecurrencePreview,
  useRecurrencePreview,
} from "../../../modules/recurrence/preview";
import {
  type RecurrenceDraft,
  recurrenceDraft,
  recurrenceRule,
  RecurrenceRuleFields,
} from "../../../modules/recurrence/rule-fields";
import {
  eventLocationPatch,
  eventParticipantsPatch,
  type EventProtocolScheduleDraft,
  eventReminderPatch,
  extractSafeHttpUrl,
  isProtocolScheduleEqual,
  resolveAvailabilityExcludeEventId,
  serializeNativeParticipants,
} from "./event-edit-input";

type Props = DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["event-edit"]>;
type EventDetails = NonNullable<CalendarEventQuery["calendarEvent"]>;
type Snapshot = {
  existingEvent: EventDetails | null;
  master: EventDetails | null;
};
type Form = {
  title: string;
  location: string;
  startsAt: string;
  endsAt: string;
  allDay: boolean;
  allMembers: boolean;
  selectedUserIds: string[];
  externalGuests: ExternalGuestDraft[];
  reminders: ReminderDraft[];
  tagId: string;
  description: string;
  repeat: boolean;
  rule: RecurrenceDraft;
};
type Command = "skip" | "end" | "delete" | { scope: NativeEventScope };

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

function descriptionText(value: unknown): string {
  if (!value || typeof value !== "object") return "";
  if ("text" in value && typeof value.text === "string") return value.text;
  if ("delta" in value && Array.isArray(value.delta)) {
    return value.delta
      .map((entry) =>
        entry && typeof entry === "object" && typeof entry.insert === "string"
          ? entry.insert
          : "",
      )
      .join("");
  }
  return "";
}

/** Pickers display seconds, but an unchanged authored DTSTART can carry
 * microseconds. Preserve that transport precision instead of retiming a series
 * when only its title or rule selector is edited. */
function preciseCivil(value: string, source: string | undefined) {
  return `${value.replace(/\.\d+$/, "")}${source?.match(/\.\d+/)?.[0] ?? ""}`;
}

/** Date picker ends are inclusive; Calendar's wire end is an exclusive DATE
 * boundary. This is input formatting, not recurrence/admission calculation. */
function dateBoundary(value: string, end = false) {
  const date = new Date(`${value.slice(0, 10)}T00:00:00Z`);
  if (end) date.setUTCDate(date.getUTCDate() + 1);
  return date.toISOString();
}

function computeDurationMinutes(
  startsAtCivil: string,
  endsAtCivil: string,
  allDay: boolean,
): number {
  if (allDay) return 60;
  const start = dayjs(startsAtCivil);
  const end = dayjs(endsAtCivil);
  if (!start.isValid() || !end.isValid()) return 60;
  const diff = end.diff(start, "minute");
  return diff > 0 ? Math.min(diff, 480) : 60;
}

function mapSavedReminders(
  event: EventDetails | null,
  defaultReminder: number | null | undefined,
): ReminderDraft[] {
  if (event) {
    return event.reminders.map((item) => ({
      id: item.id,
      minutesBefore: item.minutesBefore,
      channel: item.channel === "email" ? "email" : "in_app",
    }));
  }
  if (defaultReminder != null && defaultReminder >= 0) {
    return [{ minutesBefore: defaultReminder, channel: "in_app" }];
  }
  return [];
}

function initialProtocolScheduleDraft(
  master: EventDetails | null,
): EventProtocolScheduleDraft {
  const saved = master?.protocolSchedule;
  if (!saved) {
    return {
      mode: "none",
      leadMinutes: SERIES_PROTOCOL_DEFAULT_LEAD_MINUTES,
      template: null,
      folder: { folderId: null, newFolderName: "", creatingNew: false },
    };
  }
  const template: TemplateChoiceSelection | null =
    saved.templateSourceKind ===
    CalendarProtocolTemplateSourceKind.REGISTRY_REVISION
      ? saved.templateRevisionId
        ? {
            sourceKind: CalendarProtocolTemplateSourceKind.REGISTRY_REVISION,
            revisionId: saved.templateRevisionId,
            docExternalId: saved.templateDocExternalId ?? null,
            templateId: saved.templateRevisionId,
            title: "",
            category: "meeting",
            origin: "builtin",
          }
        : null
      : saved.templateDocExternalId
        ? {
            sourceKind: CalendarProtocolTemplateSourceKind.WORKSPACE_DOC,
            revisionId: null,
            docExternalId: saved.templateDocExternalId,
            templateId: saved.templateDocExternalId,
            title: "",
            category: "meeting",
            origin: "custom",
          }
        : null;
  return {
    mode: "advance",
    leadMinutes: saved.leadMinutes,
    template,
    folder: {
      folderId: saved.folderId ?? null,
      newFolderName: "",
      creatingNew: false,
    },
  };
}

function normalizeFormForDirtyCheck(value: Form): Form {
  return value.allMembers ? { ...value, selectedUserIds: [] } : value;
}

function initialForm(
  snapshot: Snapshot,
  scope: NativeEventScope,
  occurrence: Props["occurrence"],
  defaultDate: string | undefined,
  zone: string,
  defaultReminder: number | null | undefined,
): Form {
  const { existingEvent, master } = snapshot;
  const event = scope === NativeEventScope.All ? master : existingEvent;
  const timing = master?.recurrence;
  const pin = timing?.zone ?? zone;
  const now = databaseZonedDateTime(new Date().toISOString(), pin);
  const startDefault = dayjs(now)
    .startOf("hour")
    .add(1, "hour")
    .format("YYYY-MM-DDTHH:mm:ss");
  const starts =
    scope !== NativeEventScope.All
      ? (occurrence?.startsAt ?? event?.startsAt)
      : event?.startsAt;
  const ends =
    scope !== NativeEventScope.All
      ? (occurrence?.endsAt ?? event?.endsAt)
      : event?.endsAt;
  const allDay = event?.allDay ?? false;
  const startsAt = starts
    ? allDay
      ? starts.slice(0, 10)
      : databaseZonedDateTime(starts, pin).replace(" ", "T")
    : `${defaultDate ?? startDefault.slice(0, 10)}T${startDefault.slice(11)}`;
  const endsAt = ends
    ? allDay
      ? new Date(new Date(ends).getTime() - 1).toISOString().slice(0, 10)
      : databaseZonedDateTime(ends, pin).replace(" ", "T")
    : dayjs(startsAt).add(1, "hour").format("YYYY-MM-DDTHH:mm:ss");
  const rule = timing?.rule
    ? recurrenceDraft(timing.rule, startsAt)
    : {
        mode: RecurrenceMode.Fixed,
        frequency: RecurrenceFrequency.Daily,
        interval: 1,
        unit: RecurrenceRelativeUnit.Days,
        dateOnly: allDay,
        start: startsAt,
        end: "",
        zone: pin,
        weekdays: [weekdayFromCivilDate(startsAt)],
        day: Number(startsAt.slice(8, 10)),
        lastDay: false,
        month: Number(startsAt.slice(5, 7)),
        completionReference: "",
      };
  const allMembers = event?.allMembers ?? false;
  const participants = event?.participants ?? [];
  const selectedUserIds = allMembers
    ? []
    : [
        ...new Set(
          participants
            .map((participant) => participant.userId)
            .filter((uid): uid is string => Boolean(uid)),
        ),
      ];
  const externalGuests: ExternalGuestDraft[] = participants
    .filter((participant) => !participant.userId && Boolean(participant.email))
    .map((participant) => ({
      email: participant.email,
      displayName: participant.displayName,
    }));

  return {
    title:
      scope !== NativeEventScope.All
        ? (occurrence?.title ?? event?.title ?? "")
        : (event?.title ?? ""),
    location: event?.location ?? "",
    startsAt,
    endsAt,
    allDay,
    allMembers,
    selectedUserIds,
    externalGuests,
    reminders: mapSavedReminders(event, defaultReminder),
    tagId: event?.tagId ?? "",
    description: descriptionText(event?.descriptionDelta),
    repeat: Boolean(timing),
    rule,
  };
}

export function EventEditDialog(props: Props) {
  const t = useI18n();
  const calendar = useService(IntegrationService).calendar;
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [pending, setPending] = useState(false);
  const [selectedEventId, setSelectedEventId] = useState(props.eventId);
  const [dirty, setDirty] = useState(false);
  const workspace = useService(WorkspaceService).workspace;
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const account = useLiveData(server?.account$);
  const series = useSWR(
    !props.eventId && server && account
      ? [
          "calendar-authored-series",
          workspace.id,
          server.id,
          server.baseUrl,
          account.id,
        ]
      : null,
    () => calendar.listSeries(),
    { suspense: false, revalidateOnFocus: false, shouldRetryOnError: false },
  );
  useEffect(() => {
    let active = true;
    setSnapshot(null);
    setError(false);
    void (async () => {
      if (!selectedEventId) {
        await calendar.getSettings();
        if (active) setSnapshot({ existingEvent: null, master: null });
        return;
      }
      const event = await calendar.revalidateEventDetails(selectedEventId);
      if (!event) throw new Error("Calendar event unavailable");
      const master = event.recurrenceParentId
        ? await calendar.revalidateEventDetails(event.recurrenceParentId)
        : event;
      if (!master) throw new Error("Calendar master unavailable");
      if (active) setSnapshot({ existingEvent: event, master });
    })().catch(() => {
      if (active) setError(true);
    });
    return () => {
      active = false;
    };
  }, [calendar, selectedEventId, attempt]);
  return (
    <Modal
      open
      scrollable
      width="52rem"
      persistent={pending}
      onOpenChange={(open) => {
        if (!open && !pending) props.close(null);
      }}
      title={
        selectedEventId
          ? t["com.myoxus.integration.calendar.event-edit"]()
          : t["com.myoxus.integration.calendar.add-event"]()
      }
    >
      <Stack>
        {!props.eventId && !selectedEventId ? (
          <Stack>
            <FormSelect
              label={t[
                "com.myoxus.integration.calendar.event-dialog.saved-series"
              ]()}
              searchable
              value=""
              data={(series.data ?? []).map((event) => ({
                value: event.id,
                label:
                  event.title ??
                  t["com.myoxus.integration.calendar.untitled-event"](),
              }))}
              disabled={pending || dirty || series.isLoading}
              onChange={(value) => {
                if (value) setSelectedEventId(value);
              }}
            />
            {series.error ? (
              <SettingsNotice tone="error">
                <Stack>
                  <MyoxusText>
                    {t["com.myoxus.editor.event.unavailable"]()}
                  </MyoxusText>
                  <Button onClick={() => void series.mutate()}>
                    {t.Retry()}
                  </Button>
                </Stack>
              </SettingsNotice>
            ) : null}
          </Stack>
        ) : null}
        {snapshot ? (
          <EventEditSession
            {...props}
            key={selectedEventId ?? "new"}
            eventId={selectedEventId}
            snapshot={snapshot}
            pending={pending}
            setPending={setPending}
            onDirtyChange={setDirty}
          />
        ) : (
          <Stack data-testid="event-edit-dialog-load-state">
            <SettingsNotice
              role={error ? "alert" : "status"}
              tone={error ? "error" : "info"}
            >
              {error ? t["com.myoxus.editor.event.unavailable"]() : t.Loading()}
            </SettingsNotice>
            <DialogFooterActions>
              <Button variant="plain" onClick={() => props.close(null)}>
                {t.Cancel()}
              </Button>
              {error ? (
                <Button onClick={() => setAttempt((value) => value + 1)}>
                  {t.Retry()}
                </Button>
              ) : null}
            </DialogFooterActions>
          </Stack>
        )}
      </Stack>
    </Modal>
  );
}

/** Capture one editing basis for the open form. Live cache hydration must not
 * overwrite unsaved fields; revision-fenced lifecycle errors retain this draft. */
function EventEditSession({
  close,
  eventId,
  occurrence,
  defaultDate,
  sourceDocId,
  intent,
  snapshot,
  pending,
  setPending,
  onDirtyChange,
}: Props & {
  snapshot: Snapshot;
  pending: boolean;
  setPending: (value: boolean) => void;
  onDirtyChange: (value: boolean) => void;
}) {
  const t = useI18n();
  const calendar = useService(IntegrationService).calendar;
  const regional = useRegionalPreferences();
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const account = useLiveData(server?.account$);
  const workspace = useService(WorkspaceService).workspace;
  const docsService = useService(DocsService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const globalState = useServiceOptional(GlobalStateService)?.globalState;
  const canManage = Boolean(
    useLiveData(useService(GuardService).can$("Workspace_CreateDoc")),
  );
  const tags = useLiveData(calendar.tags$);
  const settings = useLiveData(calendar.settings$);
  const eventsByDateMap = useLiveData(calendar.eventsByDateMap$);
  const { existingEvent, master } = snapshot;
  const [timing, setTiming] = useState(master?.recurrence);
  const originalKey =
    occurrence?.instanceStart ?? existingEvent?.recurrenceId ?? undefined;
  const [scope, setScope] = useState(
    originalKey && timing ? NativeEventScope.This : NativeEventScope.All,
  );
  const makeBasis = (value: NativeEventScope) =>
    initialForm(
      snapshot,
      value,
      occurrence,
      defaultDate,
      regional.timezone,
      settings?.defaultReminderOffsetMinutes,
    );
  const [basis, setBasis] = useState(() => makeBasis(scope));
  const [form, setForm] = useState(basis);
  const [command, setCommand] = useState<Command | null>(
    intent === "delete" ? "delete" : null,
  );
  const [submitError, setSubmitError] = useState<string | null>(null);

  // Linked protocol & 1-click creation state keyed by scope slot (`master` vs `occ:<key>`).
  const [localProtocolsBySlot, setLocalProtocolsBySlot] = useState<
    Record<string, string>
  >({});
  const [showCreateProtocol, setShowCreateProtocol] = useState(false);
  const [createProtocolTemplate, setCreateProtocolTemplate] =
    useState<TemplateChoiceSelection | null>(null);
  const [createProtocolInputs, setCreateProtocolInputs] = useState<
    Record<string, string>
  >({});
  const [createProtocolRequiredInputs, setCreateProtocolRequiredInputs] =
    useState<readonly string[]>([]);
  const [createProtocolInputsLoading, setCreateProtocolInputsLoading] =
    useState(false);
  const [createProtocolFolder, setCreateProtocolFolder] =
    useState<FolderDestinationValue>({
      folderId: null,
      newFolderName: "",
      creatingNew: false,
    });
  const [createProtocolFolderError, setCreateProtocolFolderError] = useState<
    string | null
  >(null);
  const [creatingProtocol, setCreatingProtocol] = useState(false);
  const [createProtocolError, setCreateProtocolError] = useState<string | null>(
    null,
  );
  const creatingProtocolRef = useRef(false);
  const committedTargetEventIdRef = useRef<string | null>(null);

  // Recurring advance protocol schedule state (native recurring masters).
  const [scheduleBasis, setScheduleBasis] =
    useState<EventProtocolScheduleDraft>(() =>
      initialProtocolScheduleDraft(master),
    );
  const [scheduleDraft, setScheduleDraft] =
    useState<EventProtocolScheduleDraft>(scheduleBasis);
  const [scheduleTemplateValidation, setScheduleTemplateValidation] = useState<{
    inputNames: readonly string[];
    blocked: boolean;
    loading: boolean;
  }>({ inputNames: [], blocked: false, loading: false });
  const [scheduleFolderError, setScheduleFolderError] = useState<string | null>(
    null,
  );
  const [liveProtocolSchedule, setLiveProtocolSchedule] = useState(
    master?.protocolSchedule ?? null,
  );

  const external = existingEvent?.origin === CalendarEventOrigin.External;
  const unsupported = Boolean(timing?.unsupportedReason);
  const canWrite = canManage && !external && !unsupported;
  const ended = timing?.lifecycle === RecurrenceLifecycle.Ended;
  const editRule =
    canWrite &&
    !timing?.readOnly &&
    !ended &&
    (!timing || scope !== NativeEventScope.This);
  const canConfigureProtocolSchedule = Boolean(
    eventId &&
    master &&
    timing &&
    !external &&
    !timing.readOnly &&
    !ended &&
    scope !== NativeEventScope.This,
  );

  const formDirty =
    JSON.stringify(normalizeFormForDirtyCheck(form)) !==
    JSON.stringify(normalizeFormForDirtyCheck(basis));
  const protocolScheduleDirty =
    canConfigureProtocolSchedule &&
    !isProtocolScheduleEqual(scheduleDraft, scheduleBasis);
  const dirty = formDirty || protocolScheduleDirty;
  useEffect(() => {
    onDirtyChange(dirty);
    return () => onDirtyChange(false);
  }, [dirty, onDirtyChange]);

  const change = (patch: Partial<Form>) =>
    setForm((value) => ({ ...value, ...patch }));
  const wireStart =
    scope !== NativeEventScope.All
      ? (occurrence?.startsAt ?? existingEvent?.startsAt)
      : master?.startsAt;
  const wireEnd =
    scope !== NativeEventScope.All
      ? (occurrence?.endsAt ?? existingEvent?.endsAt)
      : master?.endsAt;
  const sameKind = form.allDay === basis.allDay;
  const sameStart = sameKind && form.startsAt === basis.startsAt;
  const sameEnd = sameKind && form.endsAt === basis.endsAt;
  const startCivil =
    sameStart && !form.allDay
      ? preciseCivil(form.startsAt, wireStart)
      : form.startsAt;
  const endCivil =
    sameEnd && !form.allDay ? preciseCivil(form.endsAt, wireEnd) : form.endsAt;
  const sameZone = form.rule.zone === basis.rule.zone;
  const effectiveDraft = {
    ...form.rule,
    mode: RecurrenceMode.Fixed,
    start: startCivil,
    dateOnly: form.allDay,
  };
  const rule = form.repeat ? recurrenceRule(effectiveDraft) : null;
  const identity =
    server && account
      ? JSON.stringify([server.id, server.baseUrl, account.id, workspace.id])
      : null;
  const clock = useSWR(
    canWrite && identity && !form.allDay && form.startsAt && form.endsAt
      ? ([
          "calendar-civil-clock",
          identity,
          startCivil,
          endCivil,
          form.rule.zone,
          sameStart && sameZone ? wireStart : null,
          sameEnd && sameZone ? wireEnd : null,
        ] as const)
      : null,
    ([, , start, end, zone, savedStart, savedEnd]) =>
      Promise.all([
        savedStart ?? calendar.resolveWallTime(start, zone),
        savedEnd ?? calendar.resolveWallTime(end, zone),
      ]),
    {
      suspense: false,
      keepPreviousData: false,
      shouldRetryOnError: false,
      revalidateOnFocus: false,
      suppressErrorNotification: true,
    },
  );
  const resolvedTimes = form.allDay
    ? [
        sameStart && wireStart ? wireStart : dateBoundary(form.startsAt),
        sameEnd && wireEnd ? wireEnd : dateBoundary(form.endsAt, true),
      ]
    : !clock.error
      ? clock.data
      : undefined;

  const allDayConflicts =
    form.allDay && resolvedTimes?.[0] && resolvedTimes[1]
      ? calendar
          .checkConflicts(
            dayjs(resolvedTimes[0]),
            dayjs(resolvedTimes[1]),
            master?.id,
          )
          .filter((event) => event.id !== existingEvent?.id)
      : [];

  const preview = useRecurrencePreview(
    server,
    identity,
    workspace.id,
    form.repeat && editRule ? rule : null,
  );

  // Resolve the active protocol document external ID for the active scope slot,
  // mirroring server `resolve_protocol_external_ids` fallback semantics.
  const isOccurrenceProtocolScope =
    scope !== NativeEventScope.All && Boolean(originalKey);
  const protocolSlotKey =
    isOccurrenceProtocolScope && originalKey ? `occ:${originalKey}` : "master";

  const effectiveProtocolExternalId = useMemo(() => {
    const localHit = localProtocolsBySlot[protocolSlotKey];
    if (localHit) return localHit;
    if (isOccurrenceProtocolScope && originalKey) {
      if (occurrence?.protocolExternalId) return occurrence.protocolExternalId;
      for (const list of eventsByDateMap.values()) {
        const hit = list.find(
          (item) =>
            (item.id === existingEvent?.id || item.id === master?.id) &&
            item.recurrenceId === originalKey &&
            item.protocolExternalId,
        );
        if (hit?.protocolExternalId) return hit.protocolExternalId;
      }
      if (
        existingEvent?.recurrenceParentId &&
        existingEvent.protocolExternalId
      ) {
        return existingEvent.protocolExternalId;
      }
      return (
        master?.protocolExternalId ?? localProtocolsBySlot["master"] ?? null
      );
    }
    return master?.protocolExternalId ?? null;
  }, [
    eventsByDateMap,
    existingEvent?.id,
    existingEvent?.protocolExternalId,
    existingEvent?.recurrenceParentId,
    isOccurrenceProtocolScope,
    localProtocolsBySlot,
    master?.id,
    master?.protocolExternalId,
    occurrence?.protocolExternalId,
    originalKey,
    protocolSlotKey,
  ]);

  const linkedProtocolDoc = useLiveData(
    useMemo(
      () =>
        effectiveProtocolExternalId
          ? docsService.list.doc$(effectiveProtocolExternalId)
          : null,
      [docsService, effectiveProtocolExternalId],
    ),
  );
  const linkedProtocolTitle = useLiveData(linkedProtocolDoc?.title$ ?? null);

  const safeLocationUrl = useMemo(
    () => extractSafeHttpUrl(form.location),
    [form.location],
  );
  const durationMinutes = useMemo(
    () => computeDurationMinutes(form.startsAt, form.endsAt, form.allDay),
    [form.allDay, form.endsAt, form.startsAt],
  );

  const refreshNotice = () => {
    if (calendar.refreshFailed$.value)
      notify({ title: t["com.myoxus.integration.calendar.saved-refresh"]() });
  };
  const switchScope = (value: NativeEventScope) => {
    const next = makeBasis(value);
    setScope(value);
    setBasis(next);
    setForm(next);
    setScheduleDraft(scheduleBasis);
    setScheduleFolderError(null);
    setShowCreateProtocol(false);
    setCreateProtocolError(null);
    setCreateProtocolFolderError(null);
    committedTargetEventIdRef.current = null;
    setCommand(intent === "delete" ? "delete" : null);
    setSubmitError(null);
  };
  const fail = () =>
    setSubmitError(
      t["com.myoxus.integration.calendar.event-dialog.draft-failed"](),
    );
  const control = async (action: CalendarTimingAction) => {
    if (!master || !timing || pending || !canWrite || dirty) return;
    setPending(true);
    setSubmitError(null);
    try {
      const result = await calendar.controlRecurrence(
        master.id,
        timing.revision,
        action,
      );
      setTiming(result.recurrence);
      setLiveProtocolSchedule(result.protocolSchedule ?? null);
      refreshNotice();
      if (action === CalendarTimingAction.End) close(master.id);
    } catch {
      fail();
    } finally {
      setPending(false);
    }
  };
  const confirm = async () => {
    if (!command || pending) return;
    if (typeof command === "object") {
      switchScope(command.scope);
      return;
    }
    if (command === "end") {
      await control(CalendarTimingAction.End);
      return;
    }
    if (!master || !canWrite || dirty) return;
    setPending(true);
    setSubmitError(null);
    try {
      await calendar.deleteEvent(
        master.id,
        command === "skip" ? NativeEventScope.This : scope,
        originalKey,
      );
      refreshNotice();
      close(master.id);
    } catch {
      fail();
    } finally {
      setPending(false);
    }
  };

  const handleOpenProtocol = () => {
    if (
      !effectiveProtocolExternalId ||
      !workbench ||
      pending ||
      creatingProtocol
    )
      return;
    workbench.openDoc(effectiveProtocolExternalId);
    close(eventId ?? null);
  };

  const handleCreateProtocol = async () => {
    if (
      creatingProtocolRef.current ||
      pending ||
      !canWrite ||
      !existingEvent ||
      !createProtocolTemplate ||
      createProtocolInputsLoading
    ) {
      return;
    }
    if (
      createProtocolFolder.creatingNew &&
      !createProtocolFolder.newFolderName.trim()
    ) {
      setCreateProtocolFolderError(
        t["com.myoxus.meeting-assistant.validation.missing-folder-name"](),
      );
      return;
    }
    setCreateProtocolFolderError(null);
    const missingRequired = createProtocolRequiredInputs.some(
      (name) => !(createProtocolInputs[name] ?? "").trim(),
    );
    if (missingRequired) {
      setCreateProtocolError(
        t["com.myoxus.meeting-assistant.validation.missing-extra-inputs"](),
      );
      return;
    }

    let normalizedInputs: Record<string, string>;
    try {
      normalizedInputs = normalizeTemplateInputs(
        createProtocolRequiredInputs,
        createProtocolInputs,
      );
    } catch {
      setCreateProtocolError(
        t["com.myoxus.meeting-assistant.validation.missing-extra-inputs"](),
      );
      return;
    }

    creatingProtocolRef.current = true;
    setPending(true);
    setCreatingProtocol(true);
    setCreateProtocolError(null);
    try {
      const extraInputs = Object.entries(normalizedInputs)
        .filter(([, value]) => value.trim().length > 0)
        .map(([key, value]) => ({
          key: key.startsWith("input.") ? key : `input.${key}`,
          value,
        }));
      const targetEventId = isOccurrenceProtocolScope
        ? (existingEvent.id ?? master?.id)
        : (master?.id ?? existingEvent.id);
      const trimmedNewFolder = createProtocolFolder.creatingNew
        ? createProtocolFolder.newFolderName.trim()
        : "";
      const result = await calendar.createEventProtocol({
        eventId: targetEventId,
        occurrenceStart:
          isOccurrenceProtocolScope && originalKey ? originalKey : undefined,
        templateSourceKind: createProtocolTemplate.sourceKind,
        templateRevisionId:
          createProtocolTemplate.sourceKind ===
          CalendarProtocolTemplateSourceKind.REGISTRY_REVISION
            ? createProtocolTemplate.revisionId
            : undefined,
        templateDocExternalId:
          createProtocolTemplate.sourceKind ===
          CalendarProtocolTemplateSourceKind.WORKSPACE_DOC
            ? createProtocolTemplate.docExternalId
            : undefined,
        folderId: trimmedNewFolder
          ? undefined
          : (createProtocolFolder.folderId ?? undefined),
        newFolderName: trimmedNewFolder || undefined,
        locale: t.language,
        extraInputs: extraInputs.length > 0 ? extraInputs : undefined,
      });
      if (result.folderId) {
        rememberAssistantFolder(
          globalState,
          workspace.id,
          "meeting-protocol",
          result.folderId,
        );
      }
      setLocalProtocolsBySlot((prev) => ({
        ...prev,
        [protocolSlotKey]: result.protocolExternalId,
      }));
      setShowCreateProtocol(false);
      refreshNotice();
    } catch {
      setCreateProtocolError(
        t[
          "com.myoxus.integration.calendar.event-dialog.protocol.create-error"
        ](),
      );
    } finally {
      creatingProtocolRef.current = false;
      setCreatingProtocol(false);
      setPending(false);
    }
  };

  const submit = async () => {
    if (!canWrite || pending) return;
    if (!form.title.trim()) {
      setSubmitError(
        t["com.myoxus.integration.calendar.event-dialog.missing-title"](),
      );
      return;
    }
    if (!form.startsAt || !form.endsAt) {
      setSubmitError(
        t["com.myoxus.integration.calendar.event-dialog.missing-date"](),
      );
      return;
    }
    if (protocolScheduleDirty && scheduleDraft.mode === "advance") {
      if (
        !scheduleDraft.template ||
        scheduleTemplateValidation.loading ||
        scheduleTemplateValidation.blocked
      ) {
        setSubmitError(
          scheduleTemplateValidation.inputNames.length > 0
            ? t[
                "com.myoxus.assistant-controls.template.manual-inputs-blocked"
              ]()
            : scheduleTemplateValidation.blocked
              ? t["com.myoxus.assistant-controls.template.inspect-error"]()
              : t["com.myoxus.meeting-assistant.validation.missing-template"](),
        );
        return;
      }
      if (
        scheduleDraft.folder.creatingNew &&
        !scheduleDraft.folder.newFolderName.trim()
      ) {
        setScheduleFolderError(
          t["com.myoxus.meeting-assistant.validation.missing-folder-name"](),
        );
        return;
      }
    }
    setScheduleFolderError(null);
    setPending(true);
    setSubmitError(null);
    try {
      const [startsAt, endsAt] = resolvedTimes ?? [];
      if (!startsAt || !endsAt) {
        setSubmitError(
          t["com.myoxus.integration.calendar.event-dialog.time-invalid"](),
        );
        return;
      }
      const recurrence = editRule && form.repeat ? rule?.fixed : undefined;
      const effectiveParticipants = form.allMembers
        ? { selectedUserIds: [], externalGuests: form.externalGuests }
        : {
            selectedUserIds: form.selectedUserIds,
            externalGuests: form.externalGuests,
          };
      const basisParticipants = basis.allMembers
        ? { selectedUserIds: [], externalGuests: basis.externalGuests }
        : {
            selectedUserIds: basis.selectedUserIds,
            externalGuests: basis.externalGuests,
          };
      const input = {
        title: form.title.trim(),
        startsAt,
        endsAt,
        allDay: form.allDay,
        allMembers: form.allMembers,
        tagId: form.tagId || null,
        ...(recurrence ? { recurrence } : {}),
      };
      if (eventId && master) {
        let targetEventId = committedTargetEventIdRef.current ?? master.id;
        const needsSplitForSchedule =
          scope === NativeEventScope.ThisAndFuture &&
          protocolScheduleDirty &&
          !committedTargetEventIdRef.current;
        if (formDirty || needsSplitForSchedule) {
          const updated = await calendar.updateEvent(
            committedTargetEventIdRef.current ?? master.id,
            committedTargetEventIdRef.current &&
              scope === NativeEventScope.ThisAndFuture
              ? NativeEventScope.All
              : scope,
            {
              ...input,
              ...eventLocationPatch(form.location, basis.location),
              ...eventParticipantsPatch(
                effectiveParticipants,
                basisParticipants,
              ),
              ...eventReminderPatch(form.reminders, basis.reminders),
              ...(form.description !== basis.description
                ? {
                    descriptionDelta: form.description
                      ? { text: form.description }
                      : null,
                  }
                : {}),
            },
            committedTargetEventIdRef.current &&
              scope === NativeEventScope.ThisAndFuture
              ? undefined
              : originalKey,
          );
          targetEventId =
            scope === NativeEventScope.ThisAndFuture && updated.id
              ? updated.id
              : targetEventId;
          committedTargetEventIdRef.current = targetEventId;
          setBasis(form);
        }
        if (protocolScheduleDirty && canConfigureProtocolSchedule) {
          const trimmedNewFolder = scheduleDraft.folder.creatingNew
            ? scheduleDraft.folder.newFolderName.trim()
            : "";
          const scheduleInput =
            scheduleDraft.mode === "advance" && scheduleDraft.template
              ? {
                  leadMinutes: scheduleDraft.leadMinutes,
                  templateSourceKind: scheduleDraft.template.sourceKind,
                  templateRevisionId:
                    scheduleDraft.template.sourceKind ===
                    CalendarProtocolTemplateSourceKind.REGISTRY_REVISION
                      ? scheduleDraft.template.revisionId
                      : undefined,
                  templateDocExternalId:
                    scheduleDraft.template.sourceKind ===
                    CalendarProtocolTemplateSourceKind.WORKSPACE_DOC
                      ? scheduleDraft.template.docExternalId
                      : undefined,
                  folderId: trimmedNewFolder
                    ? undefined
                    : (scheduleDraft.folder.folderId ?? undefined),
                  newFolderName: trimmedNewFolder || undefined,
                  locale: t.language,
                }
              : null;
          const updatedEvent = await calendar.configureEventProtocolSchedule({
            eventId: targetEventId,
            schedule: scheduleInput,
          });
          setLiveProtocolSchedule(updatedEvent.protocolSchedule ?? null);
          const nextBasis = initialProtocolScheduleDraft(updatedEvent);
          setScheduleBasis(nextBasis);
          setScheduleDraft(nextBasis);
          if (updatedEvent.protocolSchedule?.folderId) {
            rememberAssistantFolder(
              globalState,
              workspace.id,
              "meeting-protocol",
              updatedEvent.protocolSchedule.folderId,
            );
          }
        }
        refreshNotice();
        close(
          scope === NativeEventScope.ThisAndFuture ? targetEventId : eventId,
        );
      } else {
        const reminders = deduplicateReminders(form.reminders).map((item) => ({
          minutesBefore: item.minutesBefore,
          channel: item.channel,
        }));
        const participants = serializeNativeParticipants(effectiveParticipants);
        const trimmedLocation = form.location.trim();
        const created = await calendar.createEvent({
          ...input,
          ...(trimmedLocation ? { location: trimmedLocation } : {}),
          ...(participants.length > 0 ? { participants } : {}),
          descriptionDelta: form.description
            ? { text: form.description }
            : null,
          reminders,
          sourceExternalId: sourceDocId || undefined,
        });
        refreshNotice();
        close(created.id);
      }
    } catch {
      fail();
    } finally {
      setPending(false);
    }
  };
  const disabled = pending || !canWrite;
  const confirmation =
    command === "skip"
      ? t["com.myoxus.integration.calendar.event-dialog.skip-confirm"]()
      : command === "end"
        ? t["com.myoxus.integration.calendar.event-dialog.end-confirm"]()
        : typeof command === "object"
          ? t[
              "com.myoxus.integration.calendar.event-dialog.scope-change-confirm"
            ]()
          : scope === NativeEventScope.This
            ? t[
                "com.myoxus.integration.calendar.event-dialog.delete-this-confirm"
              ]()
            : scope === NativeEventScope.ThisAndFuture
              ? t[
                  "com.myoxus.integration.calendar.event-dialog.delete-future-confirm"
                ]()
              : t[
                  "com.myoxus.integration.calendar.event-dialog.delete-all-confirm"
                ]();

  const savedParticipants = existingEvent?.participants ?? [];
  const showReadOnlyParticipants =
    external && (existingEvent.allMembers || savedParticipants.length > 0);
  const protocolScheduleBlocked =
    protocolScheduleDirty &&
    scheduleDraft.mode === "advance" &&
    (!scheduleDraft.template ||
      scheduleTemplateValidation.loading ||
      scheduleTemplateValidation.blocked);

  return (
    <Stack
      data-testid="event-edit-dialog"
      data-myoxus-ui-role="calendar-event-edit-form"
    >
      {external || unsupported || !canManage ? (
        <SettingsNotice tone="warning">
          {external
            ? t[
                "com.myoxus.integration.calendar.event-dialog.external-readonly"
              ]()
            : unsupported
              ? t[
                  "com.myoxus.integration.calendar.event-dialog.rule-unsupported"
                ]()
              : t["com.myoxus.no-permission"]()}
        </SettingsNotice>
      ) : null}
      {timing ? (
        <FormSelect
          label={t["com.myoxus.integration.calendar.event-dialog.edit-scope"]()}
          allowDeselect={false}
          disabled={pending}
          value={scope}
          data={[
            ...(originalKey
              ? [
                  {
                    value: NativeEventScope.This,
                    label:
                      t[
                        "com.myoxus.integration.calendar.event-dialog.scope.this"
                      ](),
                  },
                  {
                    value: NativeEventScope.ThisAndFuture,
                    label:
                      t[
                        "com.myoxus.integration.calendar.event-dialog.scope.future"
                      ](),
                  },
                ]
              : []),
            {
              value: NativeEventScope.All,
              label:
                t["com.myoxus.integration.calendar.event-dialog.scope.all"](),
            },
          ]}
          onChange={(value) => {
            const next = value as NativeEventScope;
            if (next === scope) return;
            if (dirty) setCommand({ scope: next });
            else switchScope(next);
          }}
        />
      ) : null}
      {command ? (
        <SettingsNotice tone="warning" role="alert">
          {confirmation}
        </SettingsNotice>
      ) : (
        <>
          <Input
            value={form.title}
            onChange={(title) => change({ title })}
            label={t["com.myoxus.integration.calendar.event-dialog.title"]()}
            placeholder={t[
              "com.myoxus.integration.calendar.event-dialog.title-placeholder"
            ]()}
            autoFocus
            disabled={disabled}
            data-testid="event-title-input"
          />

          <Group align="flex-end" gap="xs" wrap="nowrap">
            <Box flex={1} miw={0}>
              <Input
                value={form.location}
                onChange={(location) => change({ location })}
                label={t["com.myoxus.meeting-assistant.location.label"]()}
                placeholder={t[
                  "com.myoxus.meeting-assistant.location.placeholder"
                ]()}
                disabled={disabled}
                data-testid="event-location-input"
              />
            </Box>
            {safeLocationUrl ? (
              <IconButton
                variant="secondary"
                icon={<OpenInNewIcon />}
                aria-label={t[
                  "com.myoxus.integration.calendar.event-dialog.open-meeting-link"
                ]()}
                tooltip={t[
                  "com.myoxus.integration.calendar.event-dialog.open-meeting-link"
                ]()}
                onClick={() => {
                  window.open(safeLocationUrl, "_blank", "noopener,noreferrer");
                }}
                data-testid="event-location-open-link"
              />
            ) : null}
          </Group>

          <Checkbox
            checked={form.allDay}
            disabled={disabled}
            label={t["com.myoxus.integration.calendar.all-day"]()}
            onChange={(_event, allDay) =>
              change({
                allDay,
                startsAt:
                  !allDay && form.startsAt.length === 10
                    ? `${form.startsAt}T09:00:00`
                    : form.startsAt,
                endsAt:
                  !allDay && form.endsAt.length === 10
                    ? `${form.endsAt}T10:00:00`
                    : form.endsAt,
                rule: {
                  ...form.rule,
                  end: form.rule.end
                    ? allDay
                      ? form.rule.end.slice(0, 10)
                      : `${form.rule.end.slice(0, 10)}T${form.startsAt.slice(11) || "09:00:00"}`
                    : "",
                },
              })
            }
          />
          <ResponsiveGrid
            cols={{ base: 1, sm: 2 }}
            data-myoxus-ui-role="calendar-event-edit-time-grid"
          >
            {form.allDay ? (
              <LocalizedDateInput
                value={form.startsAt.slice(0, 10)}
                locale={t.language}
                label={t[
                  "com.myoxus.integration.calendar.event-dialog.start"
                ]()}
                disabled={disabled}
                data-testid="event-start-date-input"
                onChange={(value) => {
                  if (value) change({ startsAt: value });
                }}
              />
            ) : (
              <LocalizedDateTimeInput
                value={form.startsAt}
                locale={t.language}
                label={t[
                  "com.myoxus.integration.calendar.event-dialog.start"
                ]()}
                disabled={disabled}
                data-testid="event-start-datetime-input"
                onChange={(value) => {
                  if (typeof value === "string" && value)
                    change({ startsAt: value });
                }}
              />
            )}
            {form.allDay ? (
              <LocalizedDateInput
                value={form.endsAt.slice(0, 10)}
                locale={t.language}
                label={t["com.myoxus.integration.calendar.event-dialog.end"]()}
                disabled={disabled}
                data-testid="event-end-date-input"
                onChange={(value) => {
                  if (value) change({ endsAt: value });
                }}
              />
            ) : (
              <LocalizedDateTimeInput
                value={form.endsAt}
                locale={t.language}
                label={t["com.myoxus.integration.calendar.event-dialog.end"]()}
                disabled={disabled}
                data-testid="event-end-datetime-input"
                onChange={(value) => {
                  if (typeof value === "string" && value)
                    change({ endsAt: value });
                }}
              />
            )}
          </ResponsiveGrid>
          {!form.repeat || timing?.readOnly ? (
            <MyoxusText tone="secondary">
              {t["com.myoxus.common.timezone"]()}: {form.rule.zone}
            </MyoxusText>
          ) : null}
          {clock.error ? (
            <SettingsNotice tone="error" role="alert">
              <Stack>
                <MyoxusText>
                  {t["com.myoxus.recurrence.preview-failed"]()}
                </MyoxusText>
                <Button onClick={() => void clock.mutate()}>{t.Retry()}</Button>
              </Stack>
            </SettingsNotice>
          ) : resolvedTimes?.some((value) => !value) ? (
            <SettingsNotice tone="warning">
              {t["com.myoxus.integration.calendar.event-dialog.time-invalid"]()}
            </SettingsNotice>
          ) : null}
          {allDayConflicts.length ? (
            <SettingsNotice tone="warning">
              {t[
                "com.myoxus.integration.calendar.event-dialog.overlaps-with"
              ]()}{" "}
              {allDayConflicts
                .map(
                  (event) =>
                    event.title ??
                    t["com.myoxus.integration.calendar.untitled-event"](),
                )
                .join(", ")}
            </SettingsNotice>
          ) : null}

          {!external || showReadOnlyParticipants ? (
            <PeopleAudiencePicker
              allMembers={form.allMembers}
              selectedUserIds={form.selectedUserIds}
              externalGuests={form.externalGuests}
              savedParticipants={savedParticipants}
              readOnlySummaryOnly={external}
              allowExternalGuests={!external}
              disabled={disabled}
              onAllMembersChange={(allMembers) => change({ allMembers })}
              onSelectedUserIdsChange={(selectedUserIds) =>
                change({ selectedUserIds })
              }
              onExternalGuestsChange={(externalGuests) =>
                change({ externalGuests })
              }
              testId="event-edit-participants"
            />
          ) : null}

          {canWrite && !form.allDay ? (
            <AvailabilitySlotPanel
              startsAtCivil={form.startsAt}
              endsAtCivil={form.endsAt}
              timezone={form.rule.zone}
              allDay={form.allDay}
              allMembers={form.allMembers}
              userIds={form.selectedUserIds}
              excludeEventId={resolveAvailabilityExcludeEventId(
                scope,
                existingEvent?.id,
                master?.id,
              )}
              durationMinutes={durationMinutes}
              disabled={disabled}
              onSelectCivilRange={({ startsAtCivil, endsAtCivil }) =>
                change({ startsAt: startsAtCivil, endsAt: endsAtCivil })
              }
              testId="event-edit-availability"
            />
          ) : null}

          <Switch
            checked={form.repeat}
            disabled={disabled || Boolean(timing)}
            onChange={(repeat) =>
              change({
                repeat,
                rule: {
                  ...form.rule,
                  weekdays:
                    form.rule.weekdays.length > 0
                      ? form.rule.weekdays
                      : [weekdayFromCivilDate(form.startsAt)],
                },
              })
            }
          >
            {t["com.myoxus.recurrence.repeat"]()}
          </Switch>
          {form.repeat ? (
            timing?.readOnly ? (
              <Stack>
                <SettingsNotice tone="info">
                  {t[
                    "com.myoxus.integration.calendar.event-dialog.rule-readonly"
                  ]()}
                </SettingsNotice>
                <Textarea
                  label={t[
                    "com.myoxus.integration.calendar.event-dialog.rule-source"
                  ]()}
                  value={timing.sourceRrule ?? ""}
                  readOnly
                />
                <MyoxusText tone="secondary">
                  {t[
                    "com.myoxus.integration.calendar.event-dialog.preview-imported"
                  ]()}
                </MyoxusText>
              </Stack>
            ) : (
              <>
                {!editRule && !ended && canWrite ? (
                  <SettingsNotice tone="info">
                    {t[
                      "com.myoxus.integration.calendar.event-dialog.rule-scope"
                    ]()}
                  </SettingsNotice>
                ) : null}
                <RecurrenceRuleFields
                  value={effectiveDraft}
                  onChange={(draft) => change({ rule: draft })}
                  disabled={pending || !editRule}
                  allowCompletion={false}
                  boundStart
                />
                {editRule ? (
                  <RecurrencePreview result={preview} conditional={false} />
                ) : null}
              </>
            )
          ) : null}

          {!external ? (
            <ReminderListInput
              reminders={form.reminders}
              defaultMinutes={settings?.defaultReminderOffsetMinutes}
              disabled={disabled}
              onChange={(reminders) => change({ reminders })}
              testId="event-edit-reminders"
            />
          ) : null}

          {tags.length && !external ? (
            <FormSelect
              data={[
                {
                  label:
                    t["com.myoxus.integration.calendar.event-dialog.no-tag"](),
                  value: "",
                },
                ...tags.map((tag) => ({ label: tag.name, value: tag.id })),
              ]}
              label={t["com.myoxus.integration.calendar.event-dialog.tag"]()}
              disabled={disabled}
              value={form.tagId}
              onChange={(tagId) => change({ tagId })}
            />
          ) : null}

          <Textarea
            value={form.description}
            onChange={(description) => change({ description })}
            label={t["com.myoxus.common.description"]()}
            placeholder={t[
              "com.myoxus.integration.calendar.event-dialog.description-placeholder"
            ]()}
            disabled={disabled}
            minRows={3}
          />

          {eventId && existingEvent && !external ? (
            <Card padding="md" data-testid="event-edit-protocol-section">
              <Stack gap="sm">
                <MyoxusText typographySlot="card-title">
                  {t["com.myoxus.meeting-assistant.summary.protocol"]()}
                </MyoxusText>

                {effectiveProtocolExternalId ? (
                  <Group
                    justify="space-between"
                    align="center"
                    gap="sm"
                    wrap="wrap"
                    data-testid="event-edit-protocol-linked"
                  >
                    <Group
                      gap="xs"
                      align="center"
                      flex={1}
                      miw={0}
                      wrap="nowrap"
                    >
                      <PageIcon />
                      <Stack gap={0} flex={1} miw={0}>
                        <MyoxusText typographySlot="dense-label" truncate>
                          {linkedProtocolTitle?.trim() ||
                            t[
                              "com.myoxus.integration.calendar.event-dialog.protocol.linked"
                            ]()}
                        </MyoxusText>
                      </Stack>
                    </Group>
                    <Button
                      variant="secondary"
                      size="compact"
                      onClick={handleOpenProtocol}
                      disabled={!workbench || pending || creatingProtocol}
                      data-testid="event-edit-open-protocol"
                    >
                      {t[
                        "com.myoxus.meeting-assistant.completion.open-protocol"
                      ]()}
                    </Button>
                  </Group>
                ) : (
                  <Stack gap="xs" data-testid="event-edit-protocol-empty">
                    <Group
                      justify="space-between"
                      align="center"
                      gap="sm"
                      wrap="wrap"
                    >
                      <MyoxusText tone="secondary" typographySlot="body-small">
                        {t[
                          "com.myoxus.integration.calendar.event-dialog.protocol.none"
                        ]()}
                      </MyoxusText>
                      {canWrite && !showCreateProtocol ? (
                        <Button
                          variant="secondary"
                          size="compact"
                          prefix={<PlusIcon />}
                          disabled={disabled}
                          onClick={() => {
                            setShowCreateProtocol(true);
                            setCreateProtocolError(null);
                          }}
                          data-testid="event-edit-create-protocol-toggle"
                        >
                          {t[
                            "com.myoxus.integration.calendar.event-dialog.protocol.create-from-template"
                          ]()}
                        </Button>
                      ) : null}
                    </Group>

                    {canWrite && showCreateProtocol ? (
                      <Stack
                        gap="sm"
                        data-testid="event-edit-create-protocol-form"
                      >
                        <TemplateChoicePicker
                          defaultCategory="meeting"
                          value={createProtocolTemplate}
                          onChange={(next) => {
                            setCreateProtocolTemplate(next);
                            setCreateProtocolInputs({});
                            setCreateProtocolError(null);
                          }}
                          extraInputValues={createProtocolInputs}
                          onExtraInputValuesChange={setCreateProtocolInputs}
                          onRequiredInputsChange={({ inputNames, loading }) => {
                            setCreateProtocolRequiredInputs(inputNames);
                            setCreateProtocolInputsLoading(loading);
                          }}
                          disabled={creatingProtocol || disabled}
                          testId="event-edit-create-protocol-template"
                        />
                        <FolderDestinationPicker
                          value={createProtocolFolder}
                          onChange={(next) => {
                            setCreateProtocolFolder(next);
                            setCreateProtocolFolderError(null);
                          }}
                          scopeKey="meeting-protocol"
                          disabled={creatingProtocol || disabled}
                          error={createProtocolFolderError}
                          testId="event-edit-create-protocol-folder"
                        />
                        {createProtocolError ? (
                          <SettingsNotice tone="error" role="alert">
                            {createProtocolError}
                          </SettingsNotice>
                        ) : null}
                        <Group justify="flex-end" gap="xs">
                          <Button
                            variant="plain"
                            size="compact"
                            disabled={creatingProtocol}
                            onClick={() => {
                              setShowCreateProtocol(false);
                              setCreateProtocolError(null);
                            }}
                          >
                            {t.Cancel()}
                          </Button>
                          <Button
                            variant="primary"
                            size="compact"
                            loading={creatingProtocol}
                            disabled={
                              creatingProtocol ||
                              createProtocolInputsLoading ||
                              disabled ||
                              !createProtocolTemplate
                            }
                            onClick={() => void handleCreateProtocol()}
                            data-testid="event-edit-create-protocol-submit"
                          >
                            {t[
                              "com.myoxus.integration.calendar.event-dialog.protocol.create-action"
                            ]()}
                          </Button>
                        </Group>
                      </Stack>
                    ) : null}
                  </Stack>
                )}

                {canConfigureProtocolSchedule ? (
                  <>
                    <Divider space="none" />
                    <SeriesProtocolScheduleControl
                      mode={scheduleDraft.mode}
                      leadMinutes={scheduleDraft.leadMinutes}
                      showSharedOption={false}
                      showNoneOption
                      showFirstImmediatelyToggle={false}
                      existingSchedule={liveProtocolSchedule}
                      timezone={form.rule.zone}
                      disabled={disabled}
                      onModeChange={(mode: SeriesProtocolMode) =>
                        setScheduleDraft((prev) => ({ ...prev, mode }))
                      }
                      onLeadMinutesChange={(leadMinutes) =>
                        setScheduleDraft((prev) => ({ ...prev, leadMinutes }))
                      }
                      testId="event-edit-protocol-schedule"
                    />
                    {scheduleDraft.mode === "advance" ? (
                      <Stack gap="sm">
                        <TemplateChoicePicker
                          defaultCategory="meeting"
                          allowManualInputs={false}
                          autoSelectDefault={scheduleBasis.mode !== "advance"}
                          showPreview={false}
                          value={scheduleDraft.template}
                          onChange={(template) =>
                            setScheduleDraft((prev) => ({ ...prev, template }))
                          }
                          onRequiredInputsChange={setScheduleTemplateValidation}
                          disabled={disabled}
                          testId="event-edit-schedule-template"
                        />
                        <FolderDestinationPicker
                          value={scheduleDraft.folder}
                          onChange={(folder) => {
                            setScheduleDraft((prev) => ({ ...prev, folder }));
                            setScheduleFolderError(null);
                          }}
                          scopeKey="meeting-protocol"
                          restoreRemembered={scheduleBasis.mode !== "advance"}
                          disabled={disabled}
                          error={scheduleFolderError}
                          testId="event-edit-schedule-folder"
                        />
                      </Stack>
                    ) : null}
                  </>
                ) : null}
              </Stack>
            </Card>
          ) : null}

          {timing && !external ? (
            <Stack>
              <MyoxusText>
                {timing.lifecycle === RecurrenceLifecycle.Active
                  ? t["com.myoxus.recurrence.active"]()
                  : timing.lifecycle === RecurrenceLifecycle.Paused
                    ? t["com.myoxus.recurrence.paused"]()
                    : t["com.myoxus.recurrence.ended"]()}
              </MyoxusText>
              {dirty ? (
                <MyoxusText tone="secondary">
                  {t[
                    "com.myoxus.integration.calendar.event-dialog.unsaved-controls"
                  ]()}
                </MyoxusText>
              ) : null}
              <Group>
                {!ended ? (
                  <Button
                    disabled={disabled || dirty}
                    onClick={() =>
                      void control(
                        timing.lifecycle === RecurrenceLifecycle.Paused
                          ? CalendarTimingAction.Resume
                          : CalendarTimingAction.Pause,
                      )
                    }
                  >
                    {timing.lifecycle === RecurrenceLifecycle.Paused
                      ? t["com.myoxus.recurrence.resume"]()
                      : t["com.myoxus.recurrence.pause"]()}
                  </Button>
                ) : null}
                {!ended && originalKey ? (
                  <Button
                    disabled={disabled || dirty}
                    onClick={() => setCommand("skip")}
                  >
                    {t["com.myoxus.integration.calendar.event-dialog.skip"]()}
                  </Button>
                ) : null}
                {!ended ? (
                  <Button
                    disabled={disabled || dirty}
                    onClick={() => setCommand("end")}
                  >
                    {t["com.myoxus.recurrence.end-series"]()}
                  </Button>
                ) : null}
              </Group>
            </Stack>
          ) : null}
        </>
      )}
      {submitError ? (
        <SettingsNotice
          role="alert"
          tone="error"
          data-testid="event-submit-error"
        >
          {submitError}
        </SettingsNotice>
      ) : null}
      <DialogFooterActions data-myoxus-ui-role="calendar-event-edit-actions">
        <Button
          variant="plain"
          disabled={pending}
          onClick={() =>
            command && !(intent === "delete" && command === "delete")
              ? setCommand(null)
              : close(null)
          }
        >
          {t.Cancel()}
        </Button>
        {command ? (
          <Button
            variant="primary"
            loading={pending && !creatingProtocol}
            disabled={pending || (typeof command !== "object" && !canWrite)}
            onClick={() => void confirm()}
          >
            {t.Confirm()}
          </Button>
        ) : (
          <Button
            variant="primary"
            loading={pending && !creatingProtocol}
            disabled={
              disabled ||
              !resolvedTimes?.[0] ||
              !resolvedTimes[1] ||
              protocolScheduleBlocked ||
              (form.repeat &&
                editRule &&
                (!rule ||
                  preview.isLoading ||
                  Boolean(preview.error) ||
                  !preview.data?.workspace?.recurrencePreview?.length))
            }
            data-testid="event-submit-button"
            onClick={() => void submit()}
          >
            {eventId ? t.Save() : t.Create()}
          </Button>
        )}
      </DialogFooterActions>
    </Stack>
  );
}
