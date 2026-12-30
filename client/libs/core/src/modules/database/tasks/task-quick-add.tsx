// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { MemberSelector } from "@myoxus/core/components/member-selector";
import {
  DatabaseTaskScope,
  type DatabaseDateTimeCellValueInput,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  CalendarDaysIcon,
  CloseIcon,
  FlagPanelIcon,
  FolderIcon,
  PlusIcon,
  UserIcon,
} from "@myoxus/icons/react";
import {
  Box,
  Button,
  ColorSwatch,
  FilterChipTrigger,
  Group,
  Input,
  Menu,
  MenuItem,
  MenuPanel,
  MenuSeparator,
  MyoxusText,
  Notice,
  Popover,
  PopoverContent,
  PopoverTarget,
  Scrollable,
  Stack,
} from "@myoxus/ui-facade";
import { type RefObject, useEffect, useMemo, useRef, useState } from "react";

import { TaskDueInput } from "../cells/task-due-input";
import {
  resolveTaskPriorityColorRole,
  taskOptionDisplayName,
} from "../presentation/task-labels";
import { databaseZonedDateTime } from "../shared/schedule";
import { scheduleWallTimeToInstant } from "../shared/schedule-values";
import {
  useCreateTask,
  type CreatedTask,
  type TaskCreationCell,
} from "./use-create-task";
import {
  taskDuePresetDateTime,
  useTaskCreationSchema,
  type TaskDuePreset,
} from "./use-task-creation-schema";
import { useTaskIdentity, type TaskDestination } from "./use-workspace-tasks";

export interface TaskQuickAddBarProps {
  /** Ref forwarded to the single-line quick-add title input (also focused by hotkey `N`). */
  inputRef?: RefObject<HTMLInputElement | null>;
  scope?: DatabaseTaskScope;
  projects: readonly TaskDestination[];
  defaultDestination?: TaskDestination;
  destinationsLoading?: boolean;
  initialProjectId?: string;
  onCreated: (task: CreatedTask) => void;
  onOpenTask: (task: CreatedTask) => void;
  onOpenProject: (databaseId: string) => void;
  onRetryDestinations?: () => void;
}

type QuickAddControl = "due" | "due-date" | "project" | "assignee" | "priority";

/**
 * Permanent single-line inline Quick-Add bar above `/tasks` list.
 * Supports immediate title-only Enter creation (`cells: []` when optional
 * metadata is untouched), progressive metadata pills once destination
 * `managedTaskFields` resolve, consecutive focus-retained capture via
 * `creator.prepareNext()`, and non-replayable `uncertain` recovery.
 */
export function TaskQuickAddBar(props: TaskQuickAddBarProps) {
  const { workspace, server, account, availability, identity } =
    useTaskIdentity();
  if (availability.status !== "available" || !server || !account || !identity) {
    return null;
  }
  return (
    <TaskQuickAddSession
      key={identity}
      {...props}
      identity={identity}
      actorId={account.id}
      server={server}
      workspaceId={workspace.id}
    />
  );
}

function TaskQuickAddSession({
  inputRef: externalInputRef,
  scope,
  projects,
  defaultDestination,
  destinationsLoading = false,
  initialProjectId,
  onCreated,
  onOpenTask,
  onOpenProject,
  onRetryDestinations,
  identity,
  actorId,
  server,
  workspaceId,
}: TaskQuickAddBarProps & {
  identity: string;
  actorId: string;
  server: NonNullable<ReturnType<typeof useTaskIdentity>["server"]>;
  workspaceId: string;
}) {
  const t = useI18n();
  const actorTimeZone = useRegionalPreferences().timezone;
  const localInputRef = useRef<HTMLInputElement>(null);
  const inputRef = externalInputRef ?? localInputRef;
  const containerRef = useRef<HTMLFormElement>(null);

  const [title, setTitle] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [openControl, setOpenControl] = useState<QuickAddControl | null>(null);
  const [projectOverride, setProjectOverride] = useState<string | null>(null);
  const [assigneeOverride, setAssigneeOverride] = useState<string[] | null>(
    null,
  );
  const [due, setDue] = useState<DatabaseDateTimeCellValueInput | null>(null);
  const [customWallTime, setCustomWallTime] = useState<string | null>(null);
  const [customAllDay, setCustomAllDay] = useState(true);
  const [dueInvalid, setDueInvalid] = useState(false);
  const [priorityId, setPriorityId] = useState<string | null>(null);

  const defaultReady =
    defaultDestination?.managedSchema.readiness === "Ready"
      ? defaultDestination
      : undefined;
  const filteredDestination = useMemo(
    () =>
      initialProjectId
        ? projects.find(
            (project) =>
              project.id === initialProjectId &&
              project.managedSchema.readiness === "Ready",
          )
        : undefined,
    [initialProjectId, projects],
  );
  const defaultTargetDestination = filteredDestination ?? defaultReady;
  const activeProject = useMemo(() => {
    if (projectOverride) {
      const explicit = projects.find(
        (project) =>
          project.id === projectOverride &&
          project.managedSchema.readiness === "Ready",
      );
      if (explicit) return explicit;
    }
    return defaultTargetDestination;
  }, [projectOverride, projects, defaultTargetDestination]);

  const targetProjectId = activeProject?.id ?? "";
  const hasReadyDestination = Boolean(activeProject);

  // Sync manual project override cleanly when the route single-project filter changes.
  useEffect(() => {
    setProjectOverride(null);
  }, [initialProjectId]);

  // Clear destination-specific priority choice whenever target destination changes.
  useEffect(() => {
    setPriorityId(null);
  }, [targetProjectId]);

  const {
    ready: schemaReady,
    assigneesField,
    dueField,
    priorityField,
    priorityOptions,
  } = useTaskCreationSchema({
    server,
    identity,
    workspaceId,
    projectId: targetProjectId,
    enabled: hasReadyDestination,
  });

  const dueTimeZone =
    dueField?.config.dateTime?.defaultTimeZone ?? actorTimeZone;
  const effectiveAssignees = useMemo(
    () =>
      assigneeOverride ?? (scope === DatabaseTaskScope.Mine ? [actorId] : []),
    [assigneeOverride, scope, actorId],
  );

  const creator = useCreateTask({
    server,
    identity,
    workspaceId,
    databaseId: targetProjectId,
    timeZone: dueTimeZone,
    onCreated,
  });

  const pending = creator.phase === "pending";
  const locked =
    pending || creator.phase === "uncertain" || creator.phase === "confirmed";

  const hasNonDefaultMeta = Boolean(
    due || priorityId || projectOverride || assigneeOverride !== null,
  );
  const isExpanded =
    expanded ||
    Boolean(openControl) ||
    locked ||
    title.trim().length > 0 ||
    hasNonDefaultMeta ||
    Boolean(creator.failure);

  // Collapse the metadata pill row only on genuine outside clicks when idle,
  // avoiding portaled Menu/Popover blur-unmount and consecutive-submit flicker.
  useEffect(() => {
    if (
      !expanded ||
      openControl ||
      locked ||
      title.trim().length > 0 ||
      hasNonDefaultMeta ||
      creator.failure
    ) {
      return;
    }
    const handlePointerDown = (event: PointerEvent) => {
      const target = event.target as HTMLElement | null;
      if (!target) return;
      if (containerRef.current?.contains(target)) return;
      if (
        target.closest(
          '[data-myoxus-ui-role="menu-panel"], [data-myoxus-ui-role="popover-content"]',
        )
      ) {
        return;
      }
      setExpanded(false);
    };
    document.addEventListener("pointerdown", handlePointerDown);
    return () => document.removeEventListener("pointerdown", handlePointerDown);
  }, [
    expanded,
    openControl,
    locked,
    title,
    hasNonDefaultMeta,
    creator.failure,
  ]);

  const selectPresetDue = (preset: TaskDuePreset) => {
    const value = taskDuePresetDateTime(preset, dueTimeZone);
    if (value) {
      setDue(value);
      setCustomWallTime(databaseZonedDateTime(value.start, value.timeZone));
      setCustomAllDay(true);
      setDueInvalid(false);
    }
    setOpenControl(null);
  };

  const applyCustomDue = (next: {
    wallTime: string | null;
    allDay: boolean;
  }) => {
    setCustomWallTime(next.wallTime);
    setCustomAllDay(next.allDay);
    if (!next.wallTime) {
      setDue(null);
      setDueInvalid(false);
      return;
    }
    const start = scheduleWallTimeToInstant(
      next.allDay ? `${next.wallTime.slice(0, 10)} 00:00:00` : next.wallTime,
      dueTimeZone,
    );
    if (start) {
      setDue({
        start,
        end: null,
        allDay: next.allDay,
        timeZone: dueTimeZone,
      });
      setDueInvalid(false);
    } else {
      setDue(null);
      setDueInvalid(true);
    }
  };

  const closeCustomDuePopover = () => {
    if (dueInvalid) {
      setCustomWallTime(null);
      setCustomAllDay(true);
      setDueInvalid(false);
    }
    setOpenControl(null);
  };

  const dueDisplayLabel = useMemo(() => {
    if (!due) return t["com.myoxus.database.property.due"]();
    return new Intl.DateTimeFormat(t.language, {
      dateStyle: "medium",
      ...(due.allDay ? {} : { timeStyle: "short" as const }),
      timeZone: due.allDay ? due.timeZone : actorTimeZone,
    }).format(new Date(due.start));
  }, [due, t, actorTimeZone]);

  const projectDisplayLabel = activeProject
    ? activeProject.workspaceTasks
      ? t["com.myoxus.common.without-project"]()
      : activeProject.title
    : t["com.myoxus.database.template.profile.project"]();

  const priorityDisplayLabel = priorityId
    ? taskOptionDisplayName(t, "task.priority", priorityId)
    : t["com.myoxus.database.property.priority"]();

  const handleSubmit = async () => {
    if (locked || !hasReadyDestination || !title.trim() || dueInvalid) return;
    const cells: TaskCreationCell[] = [];
    // Keep title-only Enter fast: only attach field cells when the destination
    // schema has resolved their canonical field IDs.
    if (schemaReady) {
      if (assigneesField && effectiveAssignees.length > 0) {
        cells.push({
          fieldId: assigneesField.id,
          value: { users: effectiveAssignees },
        });
      }
      if (dueField && due) {
        cells.push({
          fieldId: dueField.id,
          value: { dateTime: due },
        });
      }
      if (priorityField && priorityId) {
        cells.push({
          fieldId: priorityField.id,
          value: { select: priorityId },
        });
      }
    }
    const created = await creator.submit({
      title,
      templateId: "",
      cells,
    });
    if (created) {
      creator.prepareNext();
      setTitle("");
      setDue(null);
      setCustomWallTime(null);
      setCustomAllDay(true);
      setDueInvalid(false);
      setPriorityId(null);
      setOpenControl(null);
      setExpanded(true);
      requestAnimationFrame(() => {
        inputRef.current?.focus();
      });
    }
  };

  if (!hasReadyDestination) {
    if (destinationsLoading) {
      return (
        <Box data-testid="task-quick-add">
          <Input
            ref={inputRef}
            block
            preFix={<PlusIcon />}
            aria-label={t["com.myoxus.database.tasks.quick-add-placeholder"]()}
            placeholder={t["com.myoxus.database.tasks.quick-add-placeholder"]()}
            value=""
            disabled
            data-testid="task-quick-add-input"
          />
        </Box>
      );
    }
    return (
      <Notice tone="warning" data-testid="task-quick-add-unavailable">
        <Group justify="space-between" align="center" gap="xs" wrap="wrap">
          <MyoxusText typographySlot="body-small">
            {t["com.myoxus.database.tasks.default-unavailable"]()}
          </MyoxusText>
          {onRetryDestinations ? (
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={onRetryDestinations}
            >
              {t.Retry()}
            </Button>
          ) : null}
        </Group>
      </Notice>
    );
  }

  const readyProjects = projects.filter(
    (project) => project.managedSchema.readiness === "Ready",
  );

  return (
    <Box
      component="form"
      ref={containerRef}
      data-testid="task-quick-add"
      onSubmit={(event) => {
        event.preventDefault();
        void handleSubmit();
      }}
      onFocusCapture={() => setExpanded(true)}
    >
      <Stack gap="xs">
        <Input
          ref={inputRef}
          block
          preFix={<PlusIcon />}
          aria-label={t["com.myoxus.database.tasks.quick-add-placeholder"]()}
          placeholder={t["com.myoxus.database.tasks.quick-add-placeholder"]()}
          value={title}
          disabled={locked}
          data-testid="task-quick-add-input"
          onChange={(next) => setTitle(next)}
          onKeyDown={(event) => {
            if (event.key === "Escape" && !openControl && !locked) {
              setExpanded(false);
              event.currentTarget.blur();
            }
          }}
        />

        {isExpanded ? (
          <Group
            justify="space-between"
            align="center"
            gap="xs"
            wrap="wrap"
            data-testid="task-quick-add-meta"
          >
            <Group gap="xs" wrap="wrap">
              {/* Due date preset + custom date picker */}
              {openControl === "due-date" ? (
                <Popover
                  opened
                  onChange={(opened) => {
                    if (!opened) closeCustomDuePopover();
                  }}
                  position="bottom-start"
                  clickOutsideCapture
                  closeOnEscape
                  closeOnClickOutside
                  returnFocus
                  trapFocus
                  fitViewport
                >
                  <PopoverTarget>
                    <FilterChipTrigger
                      prefix={<CalendarDaysIcon />}
                      tone={due ? "primary" : "secondary"}
                      disabled={locked || !schemaReady || !dueField}
                      onClick={closeCustomDuePopover}
                      data-testid="task-quick-add-due"
                    >
                      {dueDisplayLabel}
                    </FilterChipTrigger>
                  </PopoverTarget>
                  <PopoverContent>
                    <Stack gap="xs" p="xs">
                      <TaskDueInput
                        value={{
                          wallTime: customWallTime,
                          allDay: customAllDay,
                        }}
                        onChange={applyCustomDue}
                        timeZone={dueTimeZone}
                        label={t["com.myoxus.database.property.due"]()}
                        disabled={locked}
                        popoverProps={{
                          withinPortal: false,
                          position: "right-start",
                        }}
                      />
                      {dueInvalid ? (
                        <MyoxusText tone="danger" typographySlot="caption">
                          {t["com.myoxus.database.tasks.invalid-date"]()}
                        </MyoxusText>
                      ) : null}
                      <Group justify="flex-end">
                        <Button
                          type="button"
                          variant="secondary"
                          size="sm"
                          onClick={closeCustomDuePopover}
                          data-testid="task-quick-add-due-close"
                        >
                          {t["com.myoxus.peek-view-controls.close"]()}
                        </Button>
                      </Group>
                    </Stack>
                  </PopoverContent>
                </Popover>
              ) : (
                <Menu
                  rootOptions={{
                    open: openControl === "due",
                    onOpenChange: (opened) =>
                      setOpenControl((current) =>
                        opened ? "due" : current === "due" ? null : current,
                      ),
                  }}
                  items={
                    <MenuPanel>
                      <MenuItem
                        prefixIcon={<CalendarDaysIcon />}
                        onSelect={() => selectPresetDue("today")}
                        data-testid="task-quick-add-due-today"
                      >
                        {t["com.myoxus.common.calendar.today"]()}
                      </MenuItem>
                      <MenuItem
                        prefixIcon={<CalendarDaysIcon />}
                        onSelect={() => selectPresetDue("tomorrow")}
                        data-testid="task-quick-add-due-tomorrow"
                      >
                        {t["com.myoxus.tomorrow"]()}
                      </MenuItem>
                      <MenuItem
                        prefixIcon={<CalendarDaysIcon />}
                        onSelect={() => selectPresetDue("next-week")}
                        data-testid="task-quick-add-due-next-week"
                      >
                        {t["com.myoxus.nextWeek"]()}
                      </MenuItem>
                      <MenuItem
                        prefixIcon={<CalendarDaysIcon />}
                        closeMenuOnClick={false}
                        onSelect={() => setOpenControl("due-date")}
                        data-testid="task-quick-add-due-custom"
                      >
                        {t["com.myoxus.database.tasks.choose-date"]()}
                      </MenuItem>
                      {due ? (
                        <>
                          <MenuSeparator />
                          <MenuItem
                            prefixIcon={<CloseIcon />}
                            onSelect={() => {
                              setDue(null);
                              setCustomWallTime(null);
                              setCustomAllDay(true);
                              setDueInvalid(false);
                              setOpenControl(null);
                            }}
                            data-testid="task-quick-add-due-clear"
                          >
                            {t["com.myoxus.editor.field.clear"]()}
                          </MenuItem>
                        </>
                      ) : null}
                    </MenuPanel>
                  }
                >
                  <FilterChipTrigger
                    prefix={<CalendarDaysIcon />}
                    tone={due ? "primary" : "secondary"}
                    disabled={locked || !schemaReady || !dueField}
                    data-testid="task-quick-add-due"
                  >
                    {dueDisplayLabel}
                  </FilterChipTrigger>
                </Menu>
              )}

              {/* Destination project selector */}
              {readyProjects.length > 0 ? (
                <Menu
                  rootOptions={{
                    open: openControl === "project",
                    onOpenChange: (opened) =>
                      setOpenControl((current) =>
                        opened
                          ? "project"
                          : current === "project"
                            ? null
                            : current,
                      ),
                  }}
                  items={
                    <MenuPanel>
                      {readyProjects.map((project) => (
                        <MenuItem
                          key={project.id}
                          prefixIcon={<FolderIcon />}
                          checked={project.id === targetProjectId}
                          onSelect={() => {
                            setProjectOverride(
                              project.id === defaultTargetDestination?.id
                                ? null
                                : project.id,
                            );
                            setOpenControl(null);
                          }}
                          data-testid={`task-quick-add-project-${project.id}`}
                        >
                          {project.workspaceTasks
                            ? t["com.myoxus.common.without-project"]()
                            : project.title}
                        </MenuItem>
                      ))}
                    </MenuPanel>
                  }
                >
                  <FilterChipTrigger
                    prefix={<FolderIcon />}
                    tone={
                      activeProject && !activeProject.workspaceTasks
                        ? "primary"
                        : "secondary"
                    }
                    disabled={locked}
                    data-testid="task-quick-add-project"
                  >
                    {projectDisplayLabel}
                  </FilterChipTrigger>
                </Menu>
              ) : null}

              {/* Assignees selector */}
              <Popover
                opened={openControl === "assignee"}
                onChange={(opened) =>
                  setOpenControl((current) =>
                    opened
                      ? "assignee"
                      : current === "assignee"
                        ? null
                        : current,
                  )
                }
                position="bottom-start"
                contentMeasure="reading"
                clickOutsideCapture
                closeOnEscape
                closeOnClickOutside
                returnFocus
                trapFocus
                fitViewport
              >
                <PopoverTarget>
                  <FilterChipTrigger
                    prefix={<UserIcon />}
                    tone={
                      effectiveAssignees.length > 0 ? "primary" : "secondary"
                    }
                    disabled={locked || !schemaReady || !assigneesField}
                    onClick={() =>
                      setOpenControl((current) =>
                        current === "assignee" ? null : "assignee",
                      )
                    }
                    data-testid="task-quick-add-assignees"
                  >
                    {effectiveAssignees.length > 0
                      ? `${t["com.myoxus.database.property.assignees"]()} (${effectiveAssignees.length})`
                      : t["com.myoxus.database.property.assignees"]()}
                  </FilterChipTrigger>
                </PopoverTarget>
                <PopoverContent>
                  <Scrollable.Viewport
                    autosize
                    maxHeight="floating"
                    scrollbars="y"
                  >
                    <Stack gap="xs" p="xs">
                      <MemberSelector
                        embedded
                        selected={effectiveAssignees}
                        onChange={(ids) => setAssigneeOverride(ids)}
                      />
                    </Stack>
                  </Scrollable.Viewport>
                </PopoverContent>
              </Popover>

              {/* Priority selector (shown only when destination exposes task.priority) */}
              {priorityField && priorityOptions.length > 0 ? (
                <Menu
                  rootOptions={{
                    open: openControl === "priority",
                    onOpenChange: (opened) =>
                      setOpenControl((current) =>
                        opened
                          ? "priority"
                          : current === "priority"
                            ? null
                            : current,
                      ),
                  }}
                  items={
                    <MenuPanel>
                      {priorityOptions.map((option) => (
                        <MenuItem
                          key={option.id}
                          prefix={
                            <ColorSwatch
                              tagColorRole={resolveTaskPriorityColorRole(
                                option.colorRole,
                                option.id,
                              )}
                              shape="circle"
                              size="var(--mantine-spacing-sm)"
                              outlineColor="transparent"
                            />
                          }
                          checked={priorityId === option.id}
                          onSelect={() => {
                            setPriorityId(option.id);
                            setOpenControl(null);
                          }}
                          data-testid={`task-quick-add-priority-${option.id}`}
                        >
                          {taskOptionDisplayName(t, "task.priority", option.id)}
                        </MenuItem>
                      ))}
                      {priorityId ? (
                        <>
                          <MenuSeparator />
                          <MenuItem
                            prefixIcon={<CloseIcon />}
                            onSelect={() => {
                              setPriorityId(null);
                              setOpenControl(null);
                            }}
                            data-testid="task-quick-add-priority-clear"
                          >
                            {t["com.myoxus.editor.field.clear"]()}
                          </MenuItem>
                        </>
                      ) : null}
                    </MenuPanel>
                  }
                >
                  <FilterChipTrigger
                    prefix={<FlagPanelIcon />}
                    tone={priorityId ? "primary" : "secondary"}
                    disabled={locked || !schemaReady}
                    data-testid="task-quick-add-priority"
                  >
                    {priorityDisplayLabel}
                  </FilterChipTrigger>
                </Menu>
              ) : null}
            </Group>

            <Button
              type="submit"
              size="sm"
              variant="primary"
              loading={pending}
              disabled={locked || !title.trim() || dueInvalid}
              data-testid="task-quick-add-submit"
            >
              {t["com.myoxus.database.kanban.add-task"]()}
            </Button>
          </Group>
        ) : null}

        {creator.failure && creator.phase !== "uncertain" ? (
          <Notice tone="error" data-testid="task-quick-add-error">
            <Group justify="space-between" align="center" gap="xs" wrap="wrap">
              <MyoxusText typographySlot="body-small">
                {creator.failure === "required"
                  ? t["com.myoxus.database.tasks.create-required"]()
                  : t["com.myoxus.database.tasks.create-invalid"]()}
              </MyoxusText>
              <Button
                type="button"
                variant="secondary"
                size="sm"
                onClick={() => onOpenProject(targetProjectId)}
              >
                {activeProject?.workspaceTasks
                  ? t["com.myoxus.database.tasks.open-overview"]()
                  : t["com.myoxus.database.tasks.open-project"]()}
              </Button>
            </Group>
          </Notice>
        ) : null}

        {creator.phase === "uncertain" ? (
          <Notice tone="warning" data-testid="task-quick-add-uncertain">
            <Stack gap="xs">
              <MyoxusText typographySlot="body-small">
                {t["com.myoxus.database.tasks.create-uncertain"]()}
              </MyoxusText>
              <Group gap="xs" wrap="wrap">
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  disabled={creator.checking}
                  onClick={() => void creator.review()}
                  data-testid="task-quick-add-check"
                >
                  {t["com.myoxus.database.tasks.check-created"]()}
                </Button>
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  onClick={() => onOpenProject(targetProjectId)}
                >
                  {activeProject?.workspaceTasks
                    ? t["com.myoxus.database.tasks.open-overview"]()
                    : t["com.myoxus.database.tasks.open-project"]()}
                </Button>
                {creator.checked ? (
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    onClick={creator.allowAnotherAttempt}
                    data-testid="task-quick-add-allow-retry"
                  >
                    {t["com.myoxus.database.tasks.prepare-another"]()}
                  </Button>
                ) : null}
              </Group>
              {creator.reviewFailed ? (
                <MyoxusText typographySlot="body-small">
                  {t["com.myoxus.database.embed.unavailable"]()}
                </MyoxusText>
              ) : null}
              {creator.candidates.length > 0 ? (
                <Group gap="xs" wrap="wrap">
                  {creator.candidates.map((task) => (
                    <Button
                      key={task.rowId}
                      type="button"
                      variant="secondary"
                      size="sm"
                      onClick={() => onOpenTask(task)}
                    >
                      {task.title}
                    </Button>
                  ))}
                </Group>
              ) : null}
              {creator.checked ? (
                <MyoxusText tone="secondary" typographySlot="caption">
                  {t["com.myoxus.database.tasks.review-count"]({
                    shown: creator.candidates.length.toLocaleString(t.language),
                    total: creator.reviewCount.toLocaleString(t.language),
                  })}{" "}
                  {t["com.myoxus.database.tasks.review-before-retry"]()}
                </MyoxusText>
              ) : null}
            </Stack>
          </Notice>
        ) : null}
      </Stack>
    </Box>
  );
}
