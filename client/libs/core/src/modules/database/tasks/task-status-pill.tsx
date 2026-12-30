// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  DatabaseStatusGroup,
  DocumentReviewTaskRole,
  type DatabaseStatusOptionFragment,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { ArrowDownSmallIcon } from "@myoxus/icons/react";
import {
  Badge,
  ColorSwatch,
  Menu,
  MenuItem,
  MenuPanel,
} from "@myoxus/ui-facade";
import { useEffect, useRef, useState } from "react";

import {
  resolveTaskStatusColorRole,
  taskOptionDisplayName,
} from "../presentation/task-labels";
import { openDatabaseDialogAfterMenuClose } from "../view-controls";
import type { WorkspaceTaskPage } from "./use-workspace-task-board";
import type { useTaskStatusAction } from "./use-task-status-action";

type TaskRow = WorkspaceTaskPage["rows"][number];

/**
 * WCAG-compliant 1-Click Status Pill for `/tasks` list rows.
 * Renders a server-themed `Badge` (`tagColorRole` paper with `textPrimaryColor`
 * foreground per `badge.tsx`) wrapped in a controlled Facade `Menu` backed by
 * `statusOptions` and `useTaskStatusAction.change(row, option.id)`.
 * Read-only, trashed, or missing-status rows render a static non-interactive `Badge`.
 */
export function TaskStatusPill({
  row,
  statusOptions,
  statusAction,
}: {
  row: TaskRow;
  statusOptions: readonly DatabaseStatusOptionFragment[];
  statusAction: ReturnType<typeof useTaskStatusAction>;
}) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const pillRef = useRef<HTMLButtonElement>(null);

  const busy = Boolean(statusAction.pending || statusAction.uncertain);
  useEffect(() => {
    if (busy) setOpen(false);
  }, [busy]);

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

  const label = effectiveStatus?.id
    ? taskOptionDisplayName(t, "task.status", effectiveStatus.id)
    : t["com.myoxus.database.tasks.status-unavailable"]();

  const colorRole = effectiveStatus
    ? resolveTaskStatusColorRole(
        effectiveStatus.colorRole,
        effectiveStatus.group,
      )
    : undefined;

  const swatch = colorRole ? (
    <ColorSwatch
      tagColorRole={colorRole}
      shape="circle"
      size="var(--mantine-spacing-sm)"
      outlineColor="transparent"
    />
  ) : undefined;

  const canInteract = Boolean(
    row.canEdit &&
    !row.deletedAt &&
    statusAction.canEdit &&
    row.status &&
    statusOptions.length > 0,
  );

  if (!canInteract) {
    return (
      <Badge
        fixed
        tagColorRole={colorRole}
        tone={colorRole ? undefined : "neutral"}
        prefix={swatch}
        data-testid={`task-status-pill-${row.rowId}`}
        data-interactive="false"
        data-status-color-role={colorRole}
      >
        {label}
      </Badge>
    );
  }

  return (
    <Menu
      rootOptions={{
        open: busy ? false : open,
        onOpenChange: (next) => setOpen(busy ? false : next),
      }}
      contentOptions={{
        align: "start",
        onClick: (event) => event.stopPropagation(),
      }}
      items={
        <MenuPanel data-testid={`task-status-menu-${row.rowId}`}>
          {statusOptions.map((option) => {
            const optionRole = resolveTaskStatusColorRole(
              option.colorRole,
              option.group,
            );
            return (
              <MenuItem
                key={option.id}
                checked={option.id === effectiveStatus?.id}
                disabled={busy}
                prefix={
                  <ColorSwatch
                    tagColorRole={optionRole}
                    shape="circle"
                    size="var(--mantine-spacing-sm)"
                    outlineColor="transparent"
                  />
                }
                onSelect={() => {
                  setOpen(false);
                  if (busy || option.id === effectiveStatus?.id) return;
                  const target = {
                    ...row,
                    targetStatusGroup: option.group,
                    returnFocusRef: pillRef,
                  };
                  const triggersReviewGuard = Boolean(
                    row.documentReviewRole === DocumentReviewTaskRole.REVIEW &&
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
                data-testid={`task-status-option-${option.id}`}
              >
                {taskOptionDisplayName(t, "task.status", option.id)}
              </MenuItem>
            );
          })}
        </MenuPanel>
      }
    >
      <Badge
        ref={pillRef}
        component="button"
        type="button"
        fixed
        disabled={busy}
        aria-busy={busy || undefined}
        tagColorRole={colorRole}
        tone={colorRole ? undefined : "neutral"}
        prefix={swatch}
        suffix={<ArrowDownSmallIcon aria-hidden="true" />}
        aria-label={`${t.Status()}: ${label}`}
        data-testid={`task-status-pill-${row.rowId}`}
        data-interactive="true"
        data-status-color-role={colorRole}
        data-busy={busy ? "true" : undefined}
        onClick={(event) => {
          event.stopPropagation();
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === " ") {
            event.stopPropagation();
          }
        }}
      >
        {label}
      </Badge>
    </Menu>
  );
}
