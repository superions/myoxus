// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalFormatters } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useJournalRouteHelper } from "@myoxus/core/components/hooks/use-journal";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { IntegrationService } from "@myoxus/core/modules/integration";
import { JOURNAL_DATE_FORMAT } from "@myoxus/core/modules/journal";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import {
  CalendarClockIcon,
  JournalIcon,
  PageIcon,
  TodayIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  Box,
  Button,
  Grid,
  Group,
  Loading,
  MyoxusText,
  NavigationLink,
  Notice,
  Stack,
} from "@myoxus/ui-facade";
import dayjs from "dayjs";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { DashboardSection } from "./section";

type CalendarState = "error" | "loading" | "ready" | "unavailable";

export const TodaySection = () => {
  const t = useI18n();
  const { formatCalendarDate, formatDate, formatTime } =
    useRegionalFormatters();
  const workspace = useService(WorkspaceService).workspace;
  const calendar = useService(IntegrationService).calendar;
  const workspaceDialogService = useServiceOptional(WorkspaceDialogService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const guardService = useServiceOptional(GuardService);
  const canCreateDoc$ = useMemo(
    () => guardService?.can$("Workspace_CreateDoc") ?? null,
    [guardService],
  );
  const canCreateDoc = useLiveData(canCreateDoc$);
  useEffect(() => {
    guardService?.revalidateWorkspacePermissionIfMissing("Workspace_CreateDoc");
  }, [guardService]);
  const canScheduleMeeting =
    workspace.flavour !== "local" &&
    Boolean(workspaceDialogService) &&
    (guardService ? Boolean(canCreateDoc) : true);
  const { openJournal } = useJournalRouteHelper();
  const [calendarState, setCalendarState] = useState<CalendarState>(
    workspace.flavour === "local" ? "unavailable" : "loading",
  );
  const [calendarError, setCalendarError] = useState<string | null>(null);
  const [calendarReload, setCalendarReload] = useState(0);
  const calendarRequestGeneration = useRef(0);
  const [todayDate, setTodayDate] = useState(() =>
    dayjs().format(JOURNAL_DATE_FORMAT),
  );
  const today = useMemo(() => dayjs(todayDate), [todayDate]);
  const rangeEnd = useMemo(() => today.add(6, "day"), [today]);
  const upcoming = useLiveData(
    useMemo(() => calendar.upcomingEvents$(3), [calendar]),
  );

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    const refreshDay = () => {
      const now = dayjs();
      // Journals use local calendar days, not instants in the account timezone.
      setTodayDate(now.format(JOURNAL_DATE_FORMAT));
      clearTimeout(timer);
      timer = setTimeout(
        refreshDay,
        now.add(1, "day").startOf("day").diff(now),
      );
    };
    refreshDay();
    window.addEventListener("focus", refreshDay);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", refreshDay);
    };
  }, []);

  const loadCalendar = useCallback(
    async (signal: AbortSignal, generation: number) => {
      if (workspace.flavour === "local") {
        setCalendarState("unavailable");
        return;
      }
      setCalendarError(null);
      setCalendarState("loading");
      try {
        const [, calendars] = await Promise.all([
          calendar.loadAccountCalendars(),
          calendar.revalidateWorkspaceCalendars(),
        ]);
        if (
          signal.aborted ||
          generation !== calendarRequestGeneration.current
        ) {
          return;
        }
        if (calendars.length === 0) {
          setCalendarState("unavailable");
          return;
        }
        await calendar.revalidateEventsRange(today, rangeEnd, signal);
        if (
          !signal.aborted &&
          generation === calendarRequestGeneration.current
        ) {
          setCalendarState("ready");
        }
      } catch (error) {
        if (
          signal.aborted ||
          generation !== calendarRequestGeneration.current
        ) {
          return;
        }
        setCalendarError(UserFriendlyError.fromAny(error).message);
        setCalendarState("error");
      }
    },
    [calendar, rangeEnd, today, workspace.flavour],
  );

  useEffect(() => {
    const controller = new AbortController();
    const generation = calendarRequestGeneration.current + 1;
    calendarRequestGeneration.current = generation;
    void loadCalendar(controller.signal, generation);
    return () => controller.abort();
  }, [calendarReload, loadCalendar]);

  const retryCalendar = useCallback(() => {
    setCalendarReload((value) => value + 1);
  }, []);

  const handleScheduleMeeting = useCallback(() => {
    workspaceDialogService?.open("meeting-scheduling", {
      defaultDate: todayDate,
    });
  }, [todayDate, workspaceDialogService]);

  const handleOpenEvent = useCallback(
    (event: (typeof upcoming)[number]) => {
      workspaceDialogService?.open("event-edit", {
        eventId: event.id,
        occurrence: event.recurrenceId
          ? {
              instanceStart: event.recurrenceId,
              startsAt: event.startAtUtc,
              endsAt: event.endAtUtc,
              title: event.title ?? "",
              protocolExternalId: event.protocolExternalId ?? null,
            }
          : undefined,
      });
    },
    [workspaceDialogService],
  );

  return (
    <DashboardSection
      action={
        canScheduleMeeting
          ? {
              label: t["com.myoxus.meeting-assistant.submit.event-only"](),
              onClick: handleScheduleMeeting,
            }
          : undefined
      }
      icon={<TodayIcon aria-hidden />}
      scope={formatCalendarDate(todayDate)}
      title={t["com.myoxus.today"]()}
      uiRole="workspace-home-today"
    >
      <Grid align="center" columns={12}>
        <Grid.Col span={{ base: 12, md: 6 }}>
          <NavigationLink
            component="button"
            type="button"
            label={t["com.myoxus.command-center.today-journal"]()}
            description={formatCalendarDate(todayDate)}
            leftSection={<JournalIcon />}
            onClick={() => openJournal(todayDate, { at: "active" })}
            data-myoxus-ui-role="workspace-home-today-journal"
          />
        </Grid.Col>
        <Grid.Col span={{ base: 12, md: 6 }}>
          {calendarState === "loading" ? (
            <Group justify="center" py="xs">
              <Loading />
            </Group>
          ) : calendarState === "error" ? (
            <Notice
              title={t["com.myoxus.integration.calendar.account.load-error"]()}
              tone="error"
            >
              <Stack gap="xs">
                {calendarError ? (
                  <MyoxusText tone="secondary">{calendarError}</MyoxusText>
                ) : null}
                <Button variant="plain" onClick={retryCalendar}>
                  {t["Retry"]()}
                </Button>
              </Stack>
            </Notice>
          ) : calendarState === "unavailable" ? (
            <Group align="center" px="sm" py="xs" wrap="nowrap">
              <CalendarClockIcon aria-hidden />
              <Stack gap={0}>
                <MyoxusText typographySlot="nav">
                  {t["com.myoxus.integration.calendar.account.linked-empty"]()}
                </MyoxusText>
                <MyoxusText tone="secondary" typographySlot="body-small">
                  {t["com.myoxus.workspace-home.calendar-optional"]()}
                </MyoxusText>
              </Stack>
            </Group>
          ) : upcoming.length === 0 ? (
            <Group align="center" px="sm" py="xs" wrap="nowrap">
              <CalendarClockIcon aria-hidden />
              <MyoxusText tone="secondary">
                {t["com.myoxus.integration.calendar.section.empty"]()}
              </MyoxusText>
            </Group>
          ) : (
            <Stack gap={0}>
              {upcoming.map((event) => (
                <Group
                  key={`${event.id}:${event.recurrenceId ?? ""}`}
                  align="center"
                  gap="xs"
                  wrap="nowrap"
                >
                  <Box flex={1} miw={0}>
                    <NavigationLink
                      component={workspaceDialogService ? "button" : "div"}
                      type={workspaceDialogService ? "button" : undefined}
                      label={
                        event.title ||
                        t["com.myoxus.integration.calendar.untitled-event"]()
                      }
                      description={
                        event.allDay
                          ? formatDate(event.startAtUtc)
                          : `${formatDate(event.startAtUtc)} · ${formatTime(
                              event.startAtUtc,
                            )}`
                      }
                      leftSection={<CalendarClockIcon />}
                      onClick={
                        workspaceDialogService
                          ? () => handleOpenEvent(event)
                          : undefined
                      }
                      data-myoxus-ui-role="workspace-home-calendar-event"
                    />
                  </Box>
                  {event.protocolExternalId && workbench ? (
                    <Button
                      variant="plain"
                      prefix={<PageIcon />}
                      onClick={() =>
                        workbench.openDoc(event.protocolExternalId!, {
                          at: "active",
                        })
                      }
                      data-testid="workspace-home-open-protocol"
                    >
                      {t[
                        "com.myoxus.meeting-assistant.completion.open-protocol"
                      ]()}
                    </Button>
                  ) : null}
                </Group>
              ))}
            </Stack>
          )}
        </Grid.Col>
      </Grid>
    </DashboardSection>
  );
};
