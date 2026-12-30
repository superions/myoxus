// SPDX-License-Identifier: AGPL-3.0-or-later

import { PublicUserService } from "@myoxus/core/modules/server";
import type { Server } from "@myoxus/core/modules/server/entities/server";
import {
  DatabaseStatusGroup,
  DatabaseTaskLifecycle,
  DatabaseTaskScope,
  DocumentReviewTaskRole,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { FileClockIcon, LinkIcon, PlusIcon } from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Avatar,
  AvatarStack,
  Badge,
  Box,
  Button,
  Group,
  Input,
  MyoxusText,
  Notice,
  Stack,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  KanbanBoard,
  type KanbanBoardProps,
  type KanbanColumnModel,
  type KanbanCardModel,
} from "@myoxus/ui-facade/data-views";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  resolveTaskPriorityColorRole,
  resolveTaskStatusColorRole,
  taskOptionDisplayName,
} from "../presentation/task-labels";
import { presentTaskDue } from "./due";
import { TaskRowActionMenu } from "./task-row-action-menu";
import {
  useCreateTask,
  type CreatedTask,
  type TaskCreationCell,
} from "./use-create-task";
import { useTaskCreationSchema } from "./use-task-creation-schema";
import type { useTaskDueAction } from "./use-task-due-action";
import type { useTaskRowLifecycleAction } from "./use-task-row-lifecycle-action";
import type { TaskDestination } from "./use-workspace-tasks";
import type { WorkspaceTaskPage } from "./use-workspace-task-board";
import type { useTaskStatusAction } from "./use-task-status-action";

export const taskCardId = (databaseId: string, rowId: string) =>
  JSON.stringify([databaseId, rowId]);
type Task = WorkspaceTaskPage["rows"][number];
type TaskColumn = Omit<KanbanColumnModel, "cards"> & {
  cards: KanbanCardModel[];
  statusGroup?: DatabaseStatusGroup;
  colorRole?: ReturnType<typeof resolveTaskStatusColorRole>;
};

function TaskKanbanAssigneeAvatar({
  userId,
  name,
}: {
  userId: string;
  name: string;
}) {
  const publicUsers = useServiceOptional(PublicUserService);
  const profile = useLiveData(publicUsers?.publicUser$(userId));
  useEffect(() => {
    if (userId) publicUsers?.revalidate(userId);
  }, [publicUsers, userId]);
  const avatarUrl =
    profile && !("removed" in profile && profile.removed)
      ? profile.avatarUrl
      : undefined;
  const resolvedName =
    (profile && !("removed" in profile && profile.removed) && profile.name) ||
    name;
  return (
    <Avatar
      name={resolvedName}
      url={avatarUrl}
      size="xs"
      avatarTooltipOptions={{ content: resolvedName }}
    />
  );
}

export interface TaskKanbanQuickAddConfig {
  server: Server;
  identity: string;
  workspaceId: string;
  actorId: string;
  scope?: DatabaseTaskScope;
  projects: readonly TaskDestination[];
  defaultDestination?: TaskDestination;
  initialProjectId?: string;
  /** Incrementing token (e.g. hotkey `N`) that opens the first editable column composer. */
  requestCount?: number;
  onCreated: (task: CreatedTask) => void;
  onOpenCreatedTask: (task: CreatedTask) => void;
  onOpenProject: (databaseId: string) => void;
}

/** Compact inline column composer mounted in `column.footerContent`. */
function KanbanColumnQuickAdd({
  config,
  projectId,
  workspaceTasksDestination,
  statusOptionId,
  statusFieldId,
  assigneesFieldId,
  timeZone,
  columnLabel,
  onClose,
}: {
  config: TaskKanbanQuickAddConfig;
  projectId: string;
  workspaceTasksDestination: boolean;
  statusOptionId: string;
  statusFieldId: string;
  assigneesFieldId?: string;
  timeZone: string;
  columnLabel: string;
  onClose: () => void;
}) {
  const t = useI18n();
  const inputRef = useRef<HTMLInputElement>(null);
  const [title, setTitle] = useState("");
  const creator = useCreateTask({
    server: config.server,
    identity: config.identity,
    workspaceId: config.workspaceId,
    databaseId: projectId,
    timeZone,
    creationScope: `kanban:${statusOptionId}`,
    onCreated: config.onCreated,
  });
  const pending = creator.phase === "pending";
  const locked =
    pending || creator.phase === "uncertain" || creator.phase === "confirmed";

  useEffect(() => {
    inputRef.current?.focus();
  }, [statusOptionId]);

  const handleSubmit = async () => {
    if (locked || !title.trim()) return;
    const cells: TaskCreationCell[] = [
      { fieldId: statusFieldId, value: { status: statusOptionId } },
    ];
    if (config.scope === DatabaseTaskScope.Mine && assigneesFieldId) {
      cells.push({
        fieldId: assigneesFieldId,
        value: { users: [config.actorId] },
      });
    }
    const created = await creator.submit({
      title,
      templateId: "",
      cells,
    });
    if (created) {
      creator.prepareNext();
      setTitle("");
      requestAnimationFrame(() => {
        inputRef.current?.focus();
      });
    }
  };

  return (
    <Box
      component="form"
      data-myoxus-kanban-composer="true"
      data-testid={`kanban-quick-add-${statusOptionId}`}
      onSubmit={(event) => {
        event.preventDefault();
        void handleSubmit();
      }}
    >
      <Stack gap="xs">
        <Input
          ref={inputRef}
          block
          preFix={<PlusIcon />}
          aria-label={t["com.myoxus.database.kanban.add-task-to-column"]({
            column: columnLabel,
          })}
          placeholder={t["com.myoxus.database.tasks.title-placeholder"]()}
          value={title}
          disabled={locked}
          data-testid={`kanban-quick-add-input-${statusOptionId}`}
          onChange={setTitle}
          onKeyDown={(event) => {
            if (event.key === "Escape" && !locked) {
              event.preventDefault();
              onClose();
            }
          }}
        />
        <Group justify="flex-end" gap="xs">
          <Button
            type="button"
            variant="plain"
            size="sm"
            disabled={locked}
            onClick={onClose}
            data-testid={`kanban-quick-add-cancel-${statusOptionId}`}
          >
            {t.Cancel()}
          </Button>
          <Button
            type="submit"
            variant="primary"
            size="sm"
            loading={pending}
            disabled={locked || !title.trim()}
            data-testid={`kanban-quick-add-submit-${statusOptionId}`}
          >
            {t["com.myoxus.database.kanban.add-task"]()}
          </Button>
        </Group>
        {creator.failure && creator.phase !== "uncertain" ? (
          <Notice tone="error">
            <Stack gap="xs">
              <MyoxusText typographySlot="body-small">
                {creator.failure === "required"
                  ? t["com.myoxus.database.tasks.create-required"]()
                  : t["com.myoxus.database.tasks.create-invalid"]()}
              </MyoxusText>
              <Button
                type="button"
                variant="secondary"
                size="sm"
                onClick={() => config.onOpenProject(projectId)}
              >
                {workspaceTasksDestination
                  ? t["com.myoxus.database.tasks.open-overview"]()
                  : t["com.myoxus.database.tasks.open-project"]()}
              </Button>
            </Stack>
          </Notice>
        ) : null}
        {creator.phase === "uncertain" ? (
          <Notice tone="warning" data-testid="kanban-quick-add-uncertain">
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
                  data-testid="kanban-quick-add-check"
                >
                  {t["com.myoxus.database.tasks.check-created"]()}
                </Button>
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  onClick={() => config.onOpenProject(projectId)}
                >
                  {workspaceTasksDestination
                    ? t["com.myoxus.database.tasks.open-overview"]()
                    : t["com.myoxus.database.tasks.open-project"]()}
                </Button>
                {creator.checked ? (
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    onClick={creator.allowAnotherAttempt}
                    data-testid="kanban-quick-add-allow-retry"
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
              {creator.candidates.map((task) => (
                <Button
                  key={task.rowId}
                  type="button"
                  variant="secondary"
                  size="sm"
                  onClick={() => config.onOpenCreatedTask(task)}
                >
                  {task.title}
                </Button>
              ))}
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

/** Content and native identities only; the shared board owns all interaction,
 * framing, scrolling and focus. No Task status is inferred from a status group.
 */
export function TaskKanban({
  page,
  timeZone,
  lifecycle,
  defaultDatabaseId,
  display,
  selected,
  focusRequest,
  onOpenTask,
  onOpenDueEditor,
  onOpenProject,
  onSelectionTargetChange,
  statusAction,
  dueAction,
  lifecycleAction,
  showRowActions = true,
  quickAdd,
}: {
  page: WorkspaceTaskPage;
  timeZone: string;
  lifecycle?: DatabaseTaskLifecycle;
  defaultDatabaseId?: string;
  display: {
    project: boolean;
    description: boolean;
    assignees: boolean;
    priority: boolean;
  };
  selected?: string;
  focusRequest?: KanbanBoardProps["focusRequest"];
  onOpenTask: (task: Task, trigger: HTMLElement) => void;
  onOpenDueEditor?: (task: Task, trigger: HTMLElement) => void;
  onOpenProject?: (databaseId: string, rowId: string) => void;
  onSelectionTargetChange?: KanbanBoardProps["onSelectionTargetChange"];
  statusAction: ReturnType<typeof useTaskStatusAction>;
  dueAction?: ReturnType<typeof useTaskDueAction>;
  lifecycleAction?: ReturnType<typeof useTaskRowLifecycleAction>;
  showRowActions?: boolean;
  quickAdd?: TaskKanbanQuickAddConfig;
}) {
  const t = useI18n();
  const [composingColumnId, setComposingColumnId] = useState<string | null>(
    null,
  );
  const targetDestination = useMemo(() => {
    if (!quickAdd) return undefined;
    if (quickAdd.initialProjectId) {
      const explicit = quickAdd.projects.find(
        (project) =>
          project.id === quickAdd.initialProjectId &&
          project.managedSchema.readiness === "Ready",
      );
      if (explicit) return explicit;
    }
    return quickAdd.defaultDestination?.managedSchema.readiness === "Ready"
      ? quickAdd.defaultDestination
      : undefined;
  }, [quickAdd]);
  const targetProjectId = targetDestination?.id ?? "";
  const {
    ready: schemaReady,
    statusField,
    assigneesField,
    dueField,
  } = useTaskCreationSchema({
    server: quickAdd?.server,
    identity: quickAdd?.identity ?? null,
    workspaceId: quickAdd?.workspaceId ?? "",
    projectId: targetProjectId,
    enabled: Boolean(quickAdd && targetProjectId),
  });
  const hasReadyDestination = Boolean(
    quickAdd && targetProjectId && schemaReady && statusField,
  );
  const composerTimeZone =
    dueField?.config.dateTime?.defaultTimeZone ?? timeZone;
  const destinationStatusIds = useMemo(
    () =>
      new Set(
        (statusField?.config.status?.options ?? []).map((option) => option.id),
      ),
    [statusField],
  );
  const firstEditableColumnId = useMemo(() => {
    if (!hasReadyDestination) return null;
    const first = page.statusOptions.find(
      (option) =>
        option.group !== DatabaseStatusGroup.Archived &&
        destinationStatusIds.has(option.id),
    );
    return first ? `status:${first.id}` : null;
  }, [hasReadyDestination, page.statusOptions, destinationStatusIds]);

  const lastQuickAddRequest = useRef(quickAdd?.requestCount ?? 0);
  useEffect(() => {
    const next = quickAdd?.requestCount ?? 0;
    if (next > lastQuickAddRequest.current && firstEditableColumnId) {
      setComposingColumnId(firstEditableColumnId);
      lastQuickAddRequest.current = next;
    }
  }, [quickAdd?.requestCount, firstEditableColumnId]);

  useEffect(() => {
    if (!hasReadyDestination) setComposingColumnId(null);
  }, [hasReadyDestination]);

  const closeComposerAndRestoreFocus = (columnId: string) => {
    setComposingColumnId(null);
    requestAnimationFrame(() => {
      const escaped =
        typeof CSS !== "undefined" && typeof CSS.escape === "function"
          ? CSS.escape(columnId)
          : columnId.replace(/"/g, '\\"');
      document
        .querySelector<HTMLElement>(
          `[data-column-id="${escaped}"] [data-myoxus-kanban-interaction="add"]`,
        )
        ?.focus();
    });
  };

  const renderNow = new Date();
  const movementReady =
    statusAction.canEdit && !statusAction.pending && !statusAction.uncertain;
  const byId = new Map(
    page.rows.map((row) => [taskCardId(row.databaseId, row.rowId), row]),
  );
  const columns: TaskColumn[] = page.statusOptions.map((option) => {
    const columnId = `status:${option.id}`;
    const label = taskOptionDisplayName(t, "task.status", option.id);
    const colorRole = resolveTaskStatusColorRole(
      option.colorRole,
      option.group,
    );
    const canAddToColumn = Boolean(
      hasReadyDestination &&
      option.group !== DatabaseStatusGroup.Archived &&
      destinationStatusIds.has(option.id),
    );
    return {
      id: columnId,
      label,
      accentRole: colorRole,
      statusGroup: option.group,
      colorRole,
      cards: [],
      receive: { enabled: Boolean(movementReady) },
      add: canAddToColumn ? { enabled: true } : undefined,
      rename: { enabled: false },
      reorder: { enabled: false },
      remove: { enabled: false },
      footerContent:
        canAddToColumn &&
        composingColumnId === columnId &&
        quickAdd &&
        statusField ? (
          <KanbanColumnQuickAdd
            key={`${quickAdd.identity}:${targetProjectId}:${option.id}`}
            config={quickAdd}
            projectId={targetProjectId}
            workspaceTasksDestination={Boolean(
              targetDestination?.workspaceTasks,
            )}
            statusOptionId={option.id}
            statusFieldId={statusField.id}
            assigneesFieldId={assigneesField?.id}
            timeZone={composerTimeZone}
            columnLabel={label}
            onClose={() => closeComposerAndRestoreFocus(columnId)}
          />
        ) : undefined,
    };
  });
  const unknown: TaskColumn = {
    id: "status-unavailable",
    label: t["com.myoxus.database.tasks.status-unavailable"](),
    cards: [],
    receive: { enabled: false },
    add: undefined,
    rename: { enabled: false },
    reorder: { enabled: false },
    remove: { enabled: false },
  };
  const optimisticTarget = statusAction.pending
    ? statusAction.optimisticTarget
    : null;
  for (const row of page.rows) {
    const optimisticSelection =
      optimisticTarget &&
      optimisticTarget.databaseId === row.databaseId &&
      optimisticTarget.rowId === row.rowId
        ? optimisticTarget.selection
        : null;
    const projectedStatusId = (() => {
      if (typeof optimisticSelection === "string") return optimisticSelection;
      if (typeof optimisticSelection === "boolean") {
        const targetGroup = optimisticSelection
          ? DatabaseStatusGroup.Complete
          : DatabaseStatusGroup.NotStarted;
        const matches = page.statusOptions.filter(
          (option) => option.group === targetGroup,
        );
        if (matches.length === 1) return matches[0]!.id;
      }
      return row.status?.id;
    })();
    const column =
      columns.find(
        (column) =>
          projectedStatusId && column.id === `status:${projectedStatusId}`,
      ) ?? unknown;
    const effectiveStatusGroup = column.statusGroup ?? row.status?.group;
    const suppressDueUrgency =
      Boolean(row.deletedAt) ||
      effectiveStatusGroup === DatabaseStatusGroup.Complete ||
      effectiveStatusGroup === DatabaseStatusGroup.Archived;
    const due = presentTaskDue(row.due, t.language, timeZone, renderNow);
    const dueTone =
      !due || suppressDueUrgency
        ? ("neutral" as const)
        : due.bucket === "overdue"
          ? ("error" as const)
          : due.bucket === "today"
            ? ("info" as const)
            : ("neutral" as const);
    const priorityColorRole = row.priority
      ? resolveTaskPriorityColorRole(row.priority.colorRole, row.priority.id)
      : undefined;
    const visibleAssignees = display.assignees ? row.assignees.slice(0, 3) : [];
    const hiddenAssignees = display.assignees ? row.assignees.slice(3) : [];
    const overflowAssigneeNames = hiddenAssignees
      .map((user) => user.name)
      .filter(Boolean)
      .join(", ");
    const subtask = row.isSubtask
      ? t["com.myoxus.database.tasks.subtask"]()
      : undefined;
    const blocking =
      (row.blockers?.activeCount ?? 0) > 0 ||
      (row.blockers?.unresolvedCount ?? 0) > 0;
    const link = blocking
      ? t["com.myoxus.database.task-blocking.blocked-by"]()
      : row.hasDependencies
        ? t["com.myoxus.database.tasks.related"]()
        : undefined;
    const project =
      display.project &&
      defaultDatabaseId &&
      row.databaseId !== defaultDatabaseId
        ? row.projectTitle
        : undefined;
    const descriptionPreview = display.description
      ? row.descriptionPreview
      : undefined;
    const isFormalReviewTask =
      row.documentReviewRole === DocumentReviewTaskRole.REVIEW;
    const hasMetaBadges = Boolean(
      isFormalReviewTask ||
      project ||
      due ||
      (display.priority && row.priority) ||
      visibleAssignees.length > 0,
    );
    const hasCardContent = Boolean(
      subtask || link || descriptionPreview || hasMetaBadges,
    );
    column.cards.push({
      id: taskCardId(row.databaseId, row.rowId),
      columnId: column.id,
      label: row.title,
      accentRoles: column.colorRole ? [column.colorRole] : undefined,
      description: [
        row.title,
        subtask,
        link,
        descriptionPreview,
        project,
        due?.label,
      ]
        .filter(Boolean)
        .join("; "),
      defaultActions: false,
      actions: showRowActions ? (
        <TaskRowActionMenu
          row={row}
          statusOptions={page.statusOptions}
          defaultDatabaseId={defaultDatabaseId}
          statusAction={statusAction}
          dueAction={dueAction}
          lifecycleAction={lifecycleAction}
          onOpenDetails={(trigger) =>
            onOpenTask(row, trigger ?? (document.activeElement as HTMLElement))
          }
          onOpenDueEditor={
            onOpenDueEditor
              ? (trigger) =>
                  onOpenDueEditor(
                    row,
                    trigger ?? (document.activeElement as HTMLElement),
                  )
              : undefined
          }
          onOpenProject={
            onOpenProject
              ? (databaseId) => onOpenProject(databaseId, row.rowId)
              : undefined
          }
        />
      ) : undefined,
      open: { enabled: true },
      move: {
        enabled: Boolean(
          movementReady &&
          row.canEdit &&
          !row.deletedAt &&
          column !== unknown &&
          row.status,
        ),
      },
      rename: { enabled: false },
      remove: { enabled: false },
      density: "default",
      testId: "task-kanban-card",
      dataAttributes: {
        "data-row-id": row.rowId,
        "data-database-id": row.databaseId,
      },
      content: hasCardContent ? (
        <Stack gap="xs" mt="xs">
          {subtask || link ? (
            <Group gap="xs" wrap="nowrap">
              {subtask ? (
                <Tooltip content={subtask}>
                  <Badge fixed title={subtask}>
                    {t["com.myoxus.database.tasks.subtask-short"]()}
                  </Badge>
                </Tooltip>
              ) : null}
              {link ? (
                <Tooltip content={link}>
                  <MyoxusText
                    component="span"
                    tone={blocking ? "warning" : "secondary"}
                    title={link}
                  >
                    <LinkIcon aria-hidden />
                  </MyoxusText>
                </Tooltip>
              ) : null}
            </Group>
          ) : null}
          {descriptionPreview ? (
            <MyoxusText
              tone="secondary"
              typographySlot="body-small"
              lineClamp={2}
            >
              {descriptionPreview}
            </MyoxusText>
          ) : null}
          {hasMetaBadges ? (
            <Group gap="xs" wrap="wrap" align="center">
              {isFormalReviewTask ? (
                <Badge
                  fixed
                  tone={row.activeDocumentReviewRunId ? "info" : "neutral"}
                  prefix={<FileClockIcon aria-hidden="true" />}
                  data-testid={`task-kanban-review-badge-${row.rowId}`}
                >
                  {t["com.myoxus.database.review.hub.badge"]()}
                </Badge>
              ) : null}
              {project ? (
                <Badge
                  truncate
                  title={project}
                  data-testid={`task-kanban-project-${row.rowId}`}
                >
                  {project}
                </Badge>
              ) : null}
              {display.priority && row.priority ? (
                <Badge
                  fixed
                  tagColorRole={priorityColorRole}
                  tone={priorityColorRole ? undefined : "neutral"}
                  data-testid={`task-kanban-priority-${row.rowId}`}
                  data-priority-color-role={priorityColorRole}
                >
                  {taskOptionDisplayName(t, "task.priority", row.priority.id)}
                </Badge>
              ) : null}
              {due ? (
                <Badge
                  fixed
                  tone={dueTone}
                  data-testid={`task-kanban-due-${row.rowId}`}
                  data-due-tone={dueTone}
                >
                  {due.label}
                </Badge>
              ) : null}
              {visibleAssignees.length > 0 ? (
                <Group
                  gap="2xs"
                  wrap="nowrap"
                  data-testid={`task-kanban-assignees-${row.rowId}`}
                >
                  <AvatarStack>
                    {visibleAssignees.map((user) => (
                      <TaskKanbanAssigneeAvatar
                        key={user.id}
                        userId={user.id}
                        name={user.name}
                      />
                    ))}
                  </AvatarStack>
                  {hiddenAssignees.length > 0 ? (
                    <Tooltip content={overflowAssigneeNames || undefined}>
                      <Badge
                        fixed
                        aria-label={overflowAssigneeNames || undefined}
                      >
                        +{hiddenAssignees.length.toLocaleString(t.language)}
                      </Badge>
                    </Tooltip>
                  ) : null}
                </Group>
              ) : null}
            </Group>
          ) : null}
        </Stack>
      ) : undefined,
    });
  }
  const visibleColumns: KanbanColumnModel[] = columns.filter(
    (column) =>
      !(
        lifecycle === DatabaseTaskLifecycle.Open &&
        column.statusGroup === DatabaseStatusGroup.Archived &&
        column.cards.length === 0
      ),
  );
  if (unknown.cards.length) visibleColumns.push(unknown);
  return (
    <KanbanBoard
      aria-label={t["com.myoxus.database.view.kanban"]()}
      data-testid="tasks-kanban"
      appearance="surface"
      activation="open"
      order="external"
      keyboardMovement="adjacent-column"
      columns={visibleColumns}
      selection={selected ? { cardId: selected } : undefined}
      focusRequest={focusRequest}
      onSelectionTargetChange={onSelectionTargetChange}
      readonly={!statusAction.canEdit}
      onMoveCard={async (move) => {
        const row = byId.get(move.cardId);
        const option = page.statusOptions.find(
          (option) => `status:${option.id}` === move.toColumnId,
        );
        if (
          move.fromColumnId === move.toColumnId ||
          !movementReady ||
          !row?.canEdit ||
          row.deletedAt ||
          !row.status ||
          !option ||
          !page.statusOptions.some((option) => option.id === row.status?.id)
        )
          return false;
        return (
          (await statusAction.change(
            { ...row, targetStatusGroup: option.group },
            option.id,
          )) === "applied"
        );
      }}
      onOpenCard={(id, trigger) => {
        const row = byId.get(id);
        if (row) onOpenTask(row, trigger);
      }}
      onAddCard={
        hasReadyDestination
          ? (columnId) => setComposingColumnId(columnId)
          : undefined
      }
      labels={{
        actions: t["com.myoxus.database.row.menu"](),
        addCard: (column) =>
          t["com.myoxus.database.kanban.add-task-to-column"]({ column }),
        addCardText: t["com.myoxus.database.kanban.add-task"](),
        addColumn: t["com.myoxus.database.kanban.add-column"](),
        cardCount: (count) => count.toLocaleString(t.language),
        dragCard: () => t["com.myoxus.database.kanban.drag-row"](),
        dragColumn: (label) => label,
        deleteCard: (label) => label,
        deleteColumn: (label) => label,
        emptyColumn: "",
        openCard: () => t["com.myoxus.database.row.open-details"](),
        movedCard: (label, _from, to) => `${label}: ${to}`,
        movedColumn: (label, to) => `${label}: ${to}`,
      }}
    />
  );
}
