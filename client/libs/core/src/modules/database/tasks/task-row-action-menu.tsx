// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { getTasksPath } from "@myoxus/core/desktop/route-paths";
import { copyTextToClipboard } from "@myoxus/core/utils/clipboard";
import {
  DatabaseStatusGroup,
  DocumentReviewTaskRole,
  type DatabaseStatusOptionFragment,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  CalendarClockIcon,
  CalendarDaysIcon,
  CalendarXmarkIcon,
  CheckCircle2Icon,
  ExternalLinkIcon,
  LinkIcon,
  ListChecksIcon,
  MoreHorizontalIcon,
  MoveToIcon,
  OpenInNewIcon,
  ResetIcon,
  TrashIcon,
} from "@myoxus/icons/react";
import {
  ColorSwatch,
  IconButton,
  Menu,
  MenuItem,
  MenuPanel,
  MenuSeparator,
  MenuSub,
  notify,
} from "@myoxus/ui-facade";
import { useRef, useState } from "react";

import { ContextDocumentAssistanceSubmenu } from "../assistance/context-documents";
import {
  resolveTaskStatusColorRole,
  taskOptionDisplayName,
} from "../presentation/task-labels";
import { openDatabaseDialogAfterMenuClose } from "../view-controls";
import type { useTaskDueAction } from "./use-task-due-action";
import type { useTaskRowLifecycleAction } from "./use-task-row-lifecycle-action";
import type { useTaskStatusAction } from "./use-task-status-action";
import type { WorkspaceTaskPage } from "./use-workspace-task-board";
import { useTaskIdentity } from "./use-workspace-tasks";

type TaskRow = WorkspaceTaskPage["rows"][number];

/**
 * Unified `⋯` action menu shared by `/tasks` `SurfaceListItem` rows and
 * `TaskKanban` cards. Every item carries a canonical `@myoxus/icons/react`
 * `prefixIcon`, mutating items gate strictly on ACL + lifecycle, contextual
 * document assistants fold into one conditional `Assistenten ▸` submenu, and
 * move/trash delegate to the out-of-menu `useTaskRowLifecycleAction` owner.
 */
export function TaskRowActionMenu({
  row,
  statusOptions,
  defaultDatabaseId,
  statusAction,
  dueAction,
  lifecycleAction,
  onOpenDetails,
  onOpenDueEditor,
  onOpenProject,
}: {
  row: TaskRow;
  statusOptions: readonly DatabaseStatusOptionFragment[];
  defaultDatabaseId?: string;
  statusAction: ReturnType<typeof useTaskStatusAction>;
  dueAction?: ReturnType<typeof useTaskDueAction>;
  lifecycleAction?: ReturnType<typeof useTaskRowLifecycleAction>;
  onOpenDetails: (trigger: HTMLElement | null) => void;
  onOpenDueEditor?: (trigger: HTMLElement | null) => void;
  onOpenProject?: (databaseId: string) => void;
}) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const [menuOpen, setMenuOpen] = useState(false);

  const canEditRow = Boolean(row.canEdit && !row.deletedAt);
  const statusBusy = Boolean(statusAction.pending || statusAction.uncertain);
  const dueBusy = Boolean(dueAction?.pending || dueAction?.uncertain);
  const lifecycleBusy = Boolean(lifecycleAction?.busy);

  const optimisticMatch =
    statusAction.pending &&
    statusAction.optimisticTarget?.databaseId === row.databaseId &&
    statusAction.optimisticTarget?.rowId === row.rowId
      ? statusAction.optimisticTarget
      : null;

  const effectiveStatus = (() => {
    if (optimisticMatch) {
      if (typeof optimisticMatch.selection === "string") {
        return (
          statusOptions.find(
            (option) => option.id === optimisticMatch.selection,
          ) ?? row.status
        );
      }
      const targetGroup = optimisticMatch.selection
        ? DatabaseStatusGroup.Complete
        : DatabaseStatusGroup.NotStarted;
      return (
        statusOptions.find((option) => option.group === targetGroup) ??
        row.status
      );
    }
    return row.status;
  })();

  const complete = effectiveStatus?.group === DatabaseStatusGroup.Complete;
  const toggleGroup = complete
    ? DatabaseStatusGroup.NotStarted
    : DatabaseStatusGroup.Complete;
  const canToggleComplete = Boolean(
    canEditRow &&
    statusAction.canEdit &&
    row.status &&
    statusOptions.filter((option) => option.group === toggleGroup).length === 1,
  );
  const canChangeStatus = Boolean(
    canEditRow && statusAction.canEdit && row.status && statusOptions.length,
  );
  const canChangeDue = Boolean(canEditRow && dueAction?.canEdit);
  const isWorkspaceTask = Boolean(
    defaultDatabaseId && row.databaseId === defaultDatabaseId,
  );
  const isProjectTask = Boolean(
    defaultDatabaseId && row.databaseId !== defaultDatabaseId,
  );
  const canMove = Boolean(
    canEditRow && lifecycleAction?.canEdit && isWorkspaceTask,
  );
  const canTrash = Boolean(canEditRow && lifecycleAction?.canEdit);

  const copyTaskLink = async () => {
    try {
      const base = new URL(
        owner.server?.baseUrl || window.location.origin,
        window.location.origin,
      );
      const prefix = base.pathname.replace(/\/+$/, "");
      const url = new URL(
        `${prefix}${getTasksPath(owner.workspace.id)}`,
        base.origin,
      );
      url.searchParams.set("databaseId", row.databaseId);
      url.searchParams.set("rowId", row.rowId);
      const copied = await copyTextToClipboard(url.toString());
      if (copied) {
        notify.success({ title: t["Copied link to clipboard"]() });
      } else {
        notify.error({ title: t["com.myoxus.common.operation-failed"]() });
      }
    } catch {
      notify.error({ title: t["com.myoxus.common.operation-failed"]() });
    }
  };

  return (
    <Menu
      rootOptions={{ open: menuOpen, onOpenChange: setMenuOpen }}
      contentOptions={{
        align: "end",
        onClick: (event) => event.stopPropagation(),
      }}
      items={
        <MenuPanel data-testid={`task-row-action-panel-${row.rowId}`}>
          <MenuItem
            prefixIcon={<OpenInNewIcon />}
            data-testid={`task-action-open-details-${row.rowId}`}
            onSelect={() =>
              openDatabaseDialogAfterMenuClose(() =>
                onOpenDetails(triggerRef.current),
              )
            }
          >
            {t["com.myoxus.database.row.open-details"]()}
          </MenuItem>
          {canToggleComplete ? (
            <MenuItem
              prefixIcon={complete ? <ResetIcon /> : <CheckCircle2Icon />}
              disabled={statusBusy}
              data-testid={`task-action-toggle-complete-${row.rowId}`}
              onSelect={() => {
                if (statusBusy) return;
                const triggersReviewGuard = Boolean(
                  !complete &&
                  row.documentReviewRole === DocumentReviewTaskRole.REVIEW &&
                  row.activeDocumentReviewRunId,
                );
                const target = { ...row, returnFocusRef: triggerRef };
                if (triggersReviewGuard) {
                  openDatabaseDialogAfterMenuClose(() => {
                    void statusAction.change(target, !complete);
                  });
                } else {
                  void statusAction.change(target, !complete);
                }
              }}
            >
              {complete
                ? t["com.myoxus.database.tasks.reopen"]()
                : t["com.myoxus.database.tasks.mark-complete"]()}
            </MenuItem>
          ) : null}
          {canChangeStatus ? (
            <MenuSub
              triggerOptions={{
                prefixIcon: <ListChecksIcon />,
                disabled: statusBusy,
                "data-testid": `task-action-status-sub-${row.rowId}`,
              }}
              items={
                <MenuPanel data-testid={`task-action-status-menu-${row.rowId}`}>
                  {statusOptions.map((option) => {
                    const optionRole = resolveTaskStatusColorRole(
                      option.colorRole,
                      option.group,
                    );
                    return (
                      <MenuItem
                        key={option.id}
                        checked={option.id === effectiveStatus?.id}
                        disabled={statusBusy}
                        prefix={
                          <ColorSwatch
                            tagColorRole={optionRole}
                            shape="circle"
                            size="var(--mantine-spacing-sm)"
                            outlineColor="transparent"
                          />
                        }
                        data-testid={`task-action-status-option-${option.id}`}
                        onSelect={() => {
                          if (statusBusy || option.id === effectiveStatus?.id)
                            return;
                          const target = {
                            ...row,
                            targetStatusGroup: option.group,
                            returnFocusRef: triggerRef,
                          };
                          const triggersReviewGuard = Boolean(
                            row.documentReviewRole ===
                              DocumentReviewTaskRole.REVIEW &&
                            row.activeDocumentReviewRunId &&
                            (option.group === DatabaseStatusGroup.Complete ||
                              option.group === DatabaseStatusGroup.Archived),
                          );
                          if (triggersReviewGuard) {
                            openDatabaseDialogAfterMenuClose(() => {
                              void statusAction.change(target, option.id);
                            });
                          } else {
                            void statusAction.change(target, option.id);
                          }
                        }}
                      >
                        {taskOptionDisplayName(t, "task.status", option.id)}
                      </MenuItem>
                    );
                  })}
                </MenuPanel>
              }
            >
              {t["com.myoxus.database.tasks.change-status"]()}
            </MenuSub>
          ) : null}
          {canChangeDue && dueAction ? (
            <MenuSub
              triggerOptions={{
                prefixIcon: <CalendarDaysIcon />,
                disabled: dueBusy,
                "data-testid": `task-action-due-sub-${row.rowId}`,
              }}
              items={
                <MenuPanel data-testid={`task-action-due-menu-${row.rowId}`}>
                  <MenuItem
                    prefixIcon={<CalendarDaysIcon />}
                    disabled={dueBusy}
                    data-testid={`task-action-due-today-${row.rowId}`}
                    onSelect={() => {
                      if (!dueBusy) void dueAction.change(row, "today");
                    }}
                  >
                    {t["com.myoxus.common.calendar.today"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<CalendarDaysIcon />}
                    disabled={dueBusy}
                    data-testid={`task-action-due-tomorrow-${row.rowId}`}
                    onSelect={() => {
                      if (!dueBusy) void dueAction.change(row, "tomorrow");
                    }}
                  >
                    {t["com.myoxus.tomorrow"]()}
                  </MenuItem>
                  <MenuItem
                    prefixIcon={<CalendarDaysIcon />}
                    disabled={dueBusy}
                    data-testid={`task-action-due-next-week-${row.rowId}`}
                    onSelect={() => {
                      if (!dueBusy) void dueAction.change(row, "next-week");
                    }}
                  >
                    {t["com.myoxus.nextWeek"]()}
                  </MenuItem>
                  {onOpenDueEditor || row.due ? <MenuSeparator /> : null}
                  {onOpenDueEditor ? (
                    <MenuItem
                      prefixIcon={<CalendarClockIcon />}
                      data-testid={`task-action-due-choose-${row.rowId}`}
                      onSelect={() =>
                        openDatabaseDialogAfterMenuClose(() =>
                          onOpenDueEditor(triggerRef.current),
                        )
                      }
                    >
                      {t["com.myoxus.database.tasks.choose-date"]()}
                    </MenuItem>
                  ) : null}
                  {row.due ? (
                    <MenuItem
                      prefixIcon={<CalendarXmarkIcon />}
                      disabled={dueBusy}
                      data-testid={`task-action-due-clear-${row.rowId}`}
                      onSelect={() => {
                        if (!dueBusy) void dueAction.change(row, "clear");
                      }}
                    >
                      {t["com.myoxus.common.remove"]()}
                    </MenuItem>
                  ) : null}
                </MenuPanel>
              }
            >
              {t["com.myoxus.database.tasks.change-due"]()}
            </MenuSub>
          ) : null}
          {canMove && lifecycleAction ? (
            <MenuItem
              prefixIcon={<MoveToIcon />}
              disabled={lifecycleBusy}
              data-testid={`task-action-move-${row.rowId}`}
              onSelect={() => {
                if (!lifecycleBusy)
                  void lifecycleAction.openMove(row, triggerRef);
              }}
            >
              {t["com.myoxus.database.tasks.move-to-project"]()}
            </MenuItem>
          ) : null}
          <MenuItem
            prefixIcon={<LinkIcon />}
            data-testid={`task-action-copy-link-${row.rowId}`}
            onSelect={() => void copyTaskLink()}
          >
            {t["com.myoxus.database.view.copy-link"]()}
          </MenuItem>
          {isProjectTask && onOpenProject ? (
            <MenuItem
              prefixIcon={<ExternalLinkIcon />}
              data-testid={`task-action-open-project-${row.rowId}`}
              onSelect={() => onOpenProject(row.databaseId)}
            >
              {t["com.myoxus.database.tasks.open-project"]()}
            </MenuItem>
          ) : null}
          {!row.deletedAt ? (
            <ContextDocumentAssistanceSubmenu
              separatorBefore
              target={{
                databaseId: row.databaseId,
                taskId: row.rowId,
                title: row.title,
                projectId: isProjectTask ? row.databaseId : undefined,
                returnFocusRef: triggerRef,
              }}
              label={t["com.myoxus.assistance.assistants"]()}
              testId={`task-action-assistants-${row.rowId}`}
            />
          ) : null}
          {canTrash && lifecycleAction ? (
            <>
              <MenuSeparator />
              <MenuItem
                type="danger"
                prefixIcon={<TrashIcon />}
                disabled={lifecycleBusy}
                data-testid={`task-action-trash-${row.rowId}`}
                onSelect={() => {
                  if (!lifecycleBusy)
                    void lifecycleAction.requestTrash(row, triggerRef);
                }}
              >
                {t["com.myoxus.moveToTrash.title"]()}
              </MenuItem>
            </>
          ) : null}
        </MenuPanel>
      }
    >
      <IconButton
        ref={triggerRef}
        aria-label={`${t["com.myoxus.common.task-actions"]()}: ${row.title}`}
        tooltip={t["com.myoxus.common.task-actions"]()}
        tooltipOptions={{ opened: menuOpen ? false : undefined }}
        data-testid={`task-row-action-menu-${row.rowId}`}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === " ") {
            event.stopPropagation();
          }
        }}
      >
        <MoreHorizontalIcon />
      </IconButton>
    </Menu>
  );
}
