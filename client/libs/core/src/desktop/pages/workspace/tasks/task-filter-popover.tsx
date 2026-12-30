// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { MemberSelector } from "@myoxus/core/components/member-selector";
import type { TaskDestination } from "@myoxus/core/modules/database/tasks/use-workspace-tasks";
import {
  AssistantTaskFilter,
  DatabaseStatusGroup,
  DatabaseTaskDuePreset,
  DatabaseTaskLifecycle,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { FilterIcon } from "@myoxus/icons/react";
import {
  Button,
  Checkbox,
  CountIndicator,
  Divider,
  FilterChipTrigger,
  Group,
  Loading,
  MenuOptionButton,
  MenuScrollableSection,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Scrollable,
  Stack,
} from "@myoxus/ui-facade";
import { useState } from "react";

export type TaskFilterChoice<T extends string = string> = {
  value: T;
  label: string;
  testId?: string;
};

export interface TaskFilterPopoverProps {
  /** Server-descriptor-admitted filters for the current taskInventory step. */
  activeFilters: ReadonlySet<string>;
  /** Number of active non-default filter values shown on the trigger CountIndicator. */
  activeCount: number;
  lifecycle: DatabaseTaskLifecycle | undefined;
  lifecycleChoices: readonly TaskFilterChoice<DatabaseTaskLifecycle>[];
  onChangeLifecycle: (next: DatabaseTaskLifecycle) => void;
  due: DatabaseTaskDuePreset | undefined;
  onChangeDue: (next?: DatabaseTaskDuePreset) => void;
  projectIds: readonly string[];
  projects: readonly TaskDestination[];
  destinationsLoading: boolean;
  destinationsLoadingMore: boolean;
  destinationsError: boolean;
  destinationsNextCursor: string | null | undefined;
  onToggleProject: (projectId: string) => void;
  onClearProjects: () => void;
  onLoadMoreProjects: () => void;
  onRetryProjects: () => void;
  assigneeId: string | undefined;
  onChangeAssignee: (next?: string) => void;
  statusGroup: DatabaseStatusGroup | undefined;
  onChangeStatusGroup: (next?: DatabaseStatusGroup) => void;
  blockedOnly: boolean;
  onChangeBlockedOnly: (next: boolean) => void;
  hasActiveFilters: boolean;
  onReset: () => void;
}

/**
 * Single flat 1-click Filter Popover for `/tasks`.
 * Exposes only server-admitted `DatabaseTasksInput` filters without cascading
 * submenus or local CSS/pixel sizing.
 */
export function TaskFilterPopover({
  activeFilters,
  activeCount,
  lifecycle,
  lifecycleChoices,
  onChangeLifecycle,
  due,
  onChangeDue,
  projectIds,
  projects,
  destinationsLoading,
  destinationsLoadingMore,
  destinationsError,
  destinationsNextCursor,
  onToggleProject,
  onClearProjects,
  onLoadMoreProjects,
  onRetryProjects,
  assigneeId,
  onChangeAssignee,
  statusGroup,
  onChangeStatusGroup,
  blockedOnly,
  onChangeBlockedOnly,
  hasActiveFilters,
  onReset,
}: TaskFilterPopoverProps) {
  const t = useI18n();
  const [open, setOpen] = useState(false);

  const showLifecycle =
    activeFilters.has(AssistantTaskFilter.Lifecycle) &&
    lifecycleChoices.length > 0;
  const showDue = activeFilters.has(AssistantTaskFilter.DuePreset);
  const showDestination = activeFilters.has(AssistantTaskFilter.Destination);
  const showAssignee = activeFilters.has(AssistantTaskFilter.Assignee);
  // Workflow phase applies only to Open or All lifecycles; Closed/Trash already
  // constrain workflow groups on the server.
  const showStatusGroup =
    activeFilters.has(AssistantTaskFilter.StatusGroup) &&
    (!lifecycle ||
      lifecycle === DatabaseTaskLifecycle.Open ||
      lifecycle === DatabaseTaskLifecycle.All);
  const showBlockedOnly = activeFilters.has(AssistantTaskFilter.BlockedOnly);

  const hasAnySection =
    showLifecycle ||
    showDue ||
    showDestination ||
    showAssignee ||
    showStatusGroup ||
    showBlockedOnly;

  if (!hasAnySection) return null;

  const dueOptions: readonly TaskFilterChoice<DatabaseTaskDuePreset>[] = [
    {
      value: DatabaseTaskDuePreset.Overdue,
      label: t["com.myoxus.database.progress.overdue"](),
    },
    {
      value: DatabaseTaskDuePreset.Today,
      label: t["com.myoxus.common.calendar.today"](),
    },
    {
      value: DatabaseTaskDuePreset.NextSevenDays,
      label: t["com.myoxus.database.tasks.next-seven-days"](),
    },
    {
      value: DatabaseTaskDuePreset.Unscheduled,
      label: t["com.myoxus.database.tasks.unscheduled"](),
    },
  ];

  // Under Open lifecycle only NotStarted and Active phases can match; offering
  // Complete/Archived there would guarantee an empty contradictory filter.
  const openOnlyLifecycle =
    !lifecycle || lifecycle === DatabaseTaskLifecycle.Open;
  const statusGroupOptions: readonly TaskFilterChoice<DatabaseStatusGroup>[] = [
    {
      value: DatabaseStatusGroup.NotStarted,
      label: t["com.myoxus.database.progress.group.not-started"](),
    },
    {
      value: DatabaseStatusGroup.Active,
      label: t["com.myoxus.database.progress.group.active"](),
    },
    ...(openOnlyLifecycle
      ? []
      : [
          {
            value: DatabaseStatusGroup.Complete,
            label: t["com.myoxus.database.progress.group.complete"](),
          },
          {
            value: DatabaseStatusGroup.Archived,
            label: t["com.myoxus.database.progress.group.archived"](),
          },
        ]),
  ];

  const projectButtons = (
    <Group gap="xs" wrap="wrap">
      <MenuOptionButton
        active={projectIds.length === 0}
        onClick={onClearProjects}
        data-testid="tasks-filter-project-all"
      >
        {t["com.myoxus.database.filter.all"]()}
      </MenuOptionButton>
      {projects.map((project) => (
        <MenuOptionButton
          key={project.id}
          active={projectIds.includes(project.id)}
          onClick={() => onToggleProject(project.id)}
          data-testid={`tasks-filter-project-${project.id}`}
        >
          {project.workspaceTasks
            ? t["com.myoxus.common.without-project"]()
            : project.title}
        </MenuOptionButton>
      ))}
    </Group>
  );

  return (
    <CountIndicator count={activeCount}>
      <Popover
        opened={open}
        onChange={setOpen}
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
            prefix={<FilterIcon />}
            tone={activeCount > 0 ? "primary" : "secondary"}
            onClick={() => setOpen((current) => !current)}
            data-testid="tasks-filter-trigger"
          >
            {t["com.myoxus.filter"]()}
          </FilterChipTrigger>
        </PopoverTarget>
        <PopoverContent>
          <Scrollable.Viewport autosize maxHeight="floating" scrollbars="y">
            <Stack gap="sm" p="xs" data-testid="tasks-filter-popover">
              {showLifecycle ? (
                <Stack gap="xs">
                  <MyoxusText
                    component="div"
                    tone="secondary"
                    typographySlot="label-compact"
                  >
                    {t["com.myoxus.database.tasks.lifecycle"]()}
                  </MyoxusText>
                  <Group gap="xs" wrap="wrap">
                    {lifecycleChoices.map((choice) => (
                      <MenuOptionButton
                        key={choice.value}
                        active={lifecycle === choice.value}
                        onClick={() => onChangeLifecycle(choice.value)}
                        data-testid={choice.testId}
                      >
                        {choice.label}
                      </MenuOptionButton>
                    ))}
                  </Group>
                </Stack>
              ) : null}

              {showDue ? (
                <Stack gap="xs">
                  <MyoxusText
                    component="div"
                    tone="secondary"
                    typographySlot="label-compact"
                  >
                    {t["com.myoxus.database.property.due"]()}
                  </MyoxusText>
                  <Group gap="xs" wrap="wrap">
                    <MenuOptionButton
                      active={!due}
                      onClick={() => onChangeDue(undefined)}
                      data-testid="tasks-filter-due-all"
                    >
                      {t["com.myoxus.database.filter.all"]()}
                    </MenuOptionButton>
                    {dueOptions.map((option) => (
                      <MenuOptionButton
                        key={option.value}
                        active={due === option.value}
                        onClick={() =>
                          onChangeDue(
                            due === option.value ? undefined : option.value,
                          )
                        }
                        data-testid={`tasks-filter-due-${option.value.toLowerCase()}`}
                      >
                        {option.label}
                      </MenuOptionButton>
                    ))}
                  </Group>
                </Stack>
              ) : null}

              {showDestination ? (
                <Stack gap="xs">
                  <MyoxusText
                    component="div"
                    tone="secondary"
                    typographySlot="label-compact"
                  >
                    {t["com.myoxus.database.template.profile.project"]()}
                  </MyoxusText>
                  {projects.length > 6 ? (
                    <MenuScrollableSection maxHeight="compact">
                      {projectButtons}
                    </MenuScrollableSection>
                  ) : (
                    projectButtons
                  )}
                  {destinationsLoading || destinationsLoadingMore ? (
                    <Group gap="xs" align="center">
                      <Loading />
                      <MyoxusText tone="secondary" typographySlot="body-small">
                        {t.Loading()}
                      </MyoxusText>
                    </Group>
                  ) : null}
                  {destinationsError ? (
                    <Group gap="xs" align="center">
                      <MyoxusText tone="secondary" typographySlot="body-small">
                        {t["com.myoxus.database.embed.unavailable"]()}
                      </MyoxusText>
                      <Button
                        variant="plain"
                        size="sm"
                        disabled={
                          destinationsLoading || destinationsLoadingMore
                        }
                        onClick={onRetryProjects}
                      >
                        {t.Retry()}
                      </Button>
                    </Group>
                  ) : null}
                  {destinationsNextCursor ? (
                    <Group>
                      <Button
                        variant="plain"
                        size="sm"
                        disabled={
                          destinationsLoading ||
                          destinationsLoadingMore ||
                          destinationsError
                        }
                        onClick={onLoadMoreProjects}
                      >
                        {t["com.myoxus.database.load-more"]()}
                      </Button>
                    </Group>
                  ) : null}
                </Stack>
              ) : null}

              {showAssignee ? (
                <Stack gap="xs">
                  <Group justify="space-between" align="center">
                    <MyoxusText
                      component="div"
                      tone="secondary"
                      typographySlot="label-compact"
                    >
                      {t["com.myoxus.database.property.assignees"]()}
                    </MyoxusText>
                    {assigneeId ? (
                      <Button
                        variant="plain"
                        size="sm"
                        onClick={() => onChangeAssignee(undefined)}
                      >
                        {t["com.myoxus.database.filter.all"]()}
                      </Button>
                    ) : null}
                  </Group>
                  <MemberSelector
                    embedded
                    selected={assigneeId ? [assigneeId] : []}
                    selectionMode="single"
                    onChange={(value) => onChangeAssignee(value.at(-1))}
                  />
                </Stack>
              ) : null}

              {showStatusGroup ? (
                <Stack gap="xs">
                  <MyoxusText
                    component="div"
                    tone="secondary"
                    typographySlot="label-compact"
                  >
                    {t["com.myoxus.database.tasks.workflow-phase"]()}
                  </MyoxusText>
                  <Group gap="xs" wrap="wrap">
                    <MenuOptionButton
                      active={!statusGroup}
                      onClick={() => onChangeStatusGroup(undefined)}
                      data-testid="tasks-filter-status-all"
                    >
                      {t["com.myoxus.database.filter.all"]()}
                    </MenuOptionButton>
                    {statusGroupOptions.map((option) => (
                      <MenuOptionButton
                        key={option.value}
                        active={statusGroup === option.value}
                        onClick={() =>
                          onChangeStatusGroup(
                            statusGroup === option.value
                              ? undefined
                              : option.value,
                          )
                        }
                        data-testid={`tasks-filter-status-${option.value.toLowerCase()}`}
                      >
                        {option.label}
                      </MenuOptionButton>
                    ))}
                  </Group>
                </Stack>
              ) : null}

              {showBlockedOnly ? (
                <Checkbox
                  checked={blockedOnly}
                  label={t["com.myoxus.database.tasks.blocked-only"]()}
                  onChange={(event) =>
                    onChangeBlockedOnly(event.currentTarget.checked)
                  }
                  data-testid="tasks-filter-blocked-only"
                />
              ) : null}

              {hasActiveFilters ? (
                <>
                  <Divider />
                  <Group justify="flex-end">
                    <Button
                      variant="plain"
                      size="sm"
                      onClick={() => {
                        onReset();
                        setOpen(false);
                      }}
                      data-testid="tasks-filter-reset"
                    >
                      {t["com.myoxus.database.view.clear-filters"]()}
                    </Button>
                  </Group>
                </>
              ) : null}
            </Stack>
          </Scrollable.Viewport>
        </PopoverContent>
      </Popover>
    </CountIndicator>
  );
}
