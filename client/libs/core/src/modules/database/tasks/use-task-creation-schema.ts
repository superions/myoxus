// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { Server } from "@myoxus/core/modules/server/entities/server";
import {
  databaseSchemaQuery,
  type DatabaseDateTimeCellValueInput,
} from "@myoxus/graphql";
import useSWR from "swr";

import { managedTaskFields } from "../managed";
import { databaseZonedDate } from "../shared/schedule";
import { scheduleWallTimeToInstant } from "../shared/schedule-values";

export type TaskDuePreset = "today" | "tomorrow" | "next-week";

/**
 * Shared SWR read for task-creation field bindings (`task.description`,
 * `task.assignees`, `task.dueDate`, `task.priority`, `task.status`).
 * Shares the canonical `["task-create-schema", identity, projectId]` key
 * across `NewTaskModal`, `TaskQuickAddBar`, and Kanban column quick-add.
 */
export function useTaskCreationSchema({
  server,
  identity,
  workspaceId,
  projectId,
  enabled = true,
}: {
  server: Server | undefined;
  identity: string | null;
  workspaceId: string;
  projectId: string;
  enabled?: boolean;
}) {
  const canRead = Boolean(enabled && server && identity && projectId);
  const schema = useSWR(
    canRead ? ["task-create-schema", identity, projectId] : null,
    () =>
      server!.gql({
        query: databaseSchemaQuery,
        variables: { workspaceId, databaseId: projectId },
      }),
    { suspense: false, keepPreviousData: false },
  );
  const record = schema.data?.workspace?.database;
  const bindings = managedTaskFields(record);
  const ready = Boolean(
    canRead && bindings && !record?.database.deletedAt && !schema.error,
  );
  const descriptionField = bindings?.get("task.description");
  const assigneesField = bindings?.get("task.assignees");
  const dueField = bindings?.get("task.dueDate");
  const priorityField = bindings?.get("task.priority");
  const statusField = bindings?.get("task.status");
  const priorityOptions = priorityField?.config.select?.options ?? [];

  return {
    schema,
    record,
    bindings,
    ready,
    descriptionField,
    assigneesField,
    dueField,
    priorityField,
    statusField,
    priorityOptions,
  };
}

/**
 * Computes a canonical all-day zoned `DatabaseDateTimeCellValueInput` for a
 * quick-due preset (`today`, `tomorrow`, `next-week`) in `timeZone`.
 */
export function taskDuePresetDateTime(
  preset: TaskDuePreset,
  timeZone: string,
  now = new Date(),
): DatabaseDateTimeCellValueInput | null {
  const todayYmd = databaseZonedDate(now.toISOString(), timeZone);
  const match = todayYmd.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  if (!match) return null;
  const base = new Date(
    Date.UTC(Number(match[1]), Number(match[2]) - 1, Number(match[3])),
  );
  const offsetDays = preset === "today" ? 0 : preset === "tomorrow" ? 1 : 7;
  base.setUTCDate(base.getUTCDate() + offsetDays);
  const targetYmd = base.toISOString().slice(0, 10);
  const start = scheduleWallTimeToInstant(`${targetYmd} 00:00:00`, timeZone);
  if (!start) return null;
  return {
    start,
    end: null,
    allDay: true,
    timeZone,
  };
}
