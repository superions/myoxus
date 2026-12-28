// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server/services/workspace-server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  clearDatabaseCellValueMutation,
  databaseRowQuery,
  databaseSchemaQuery,
  updateDatabaseCellValueMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import { useEffect, useId, useRef, useState } from "react";

import { managedTaskFields } from "../managed";
import { getDatabaseCellEditRevision } from "../model";
import { useDatabaseConflictController } from "../presence";
import { executeRevisionMutation } from "../presence/execute-revision-mutation";
import { classifyDatabaseError } from "../route-state";
import { presentTaskDue } from "./due";
import {
  taskDuePresetDateTime,
  type TaskDuePreset,
} from "./use-task-creation-schema";
import { useTaskIdentity } from "./use-workspace-tasks";

type Target = { databaseId: string; rowId: string; title?: string };
export type TaskDueSelection = TaskDuePreset | "clear";
export type TaskDueOutcome = "applied" | "rejected" | "uncertain";

/**
 * Canonical revision-checked quick-due controller mounted above `/tasks`
 * inventory membership. Reads the canonical `task.dueDate` schema & Cell
 * revision before writing an all-day zoned date in `actorTimeZone` (or clearing
 * an optional due cell) through `executeRevisionMutation` and
 * `useDatabaseConflictController`, fenced synchronously by `useTaskIdentity`.
 */
export function useTaskDueAction(
  onChanged: () => Promise<unknown>,
  actorTimeZone: string,
  enabled = true,
) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const servers = useService(WorkspaceServerService);
  const workspaces = useService(WorkspaceService);
  const guard = useService(GuardService);
  const canWrite = useLiveData(guard.can$("Workspace_CreateDoc"));
  const canEdit = Boolean(canWrite && enabled);
  const conflicts = useDatabaseConflictController();
  const updateMutation = useMutation(
    { mutation: updateDatabaseCellValueMutation },
    { suppressErrorNotification: true },
  );
  const clearMutation = useMutation(
    { mutation: clearDatabaseCellValueMutation },
    { suppressErrorNotification: true },
  );

  const lifetime = useRef({ identity: owner.identity, canEdit, alive: true });
  if (
    lifetime.current.identity !== owner.identity ||
    lifetime.current.canEdit !== canEdit
  ) {
    lifetime.current.alive = false;
    lifetime.current = { identity: owner.identity, canEdit, alive: true };
  }
  const session = lifetime.current;
  const instance = useId();
  const scope = `task-due:${owner.identity}:${instance}`;
  const latest = useRef({ onChanged, canEdit, actorTimeZone });
  latest.current = { onChanged, canEdit, actorTimeZone };
  const locked = useRef(false);

  const [sessionState, setSessionState] = useState<{
    session: typeof session;
    pending: Target | null;
    uncertain: Target | null;
    failed: boolean;
    refreshFailed: boolean;
  }>({
    session,
    pending: null,
    uncertain: null,
    failed: false,
    refreshFailed: false,
  });

  const patchState = (
    patch: Partial<{
      pending: Target | null;
      uncertain: Target | null;
      failed: boolean;
      refreshFailed: boolean;
    }>,
  ) => {
    setSessionState((prev) =>
      prev.session === session
        ? { ...prev, ...patch }
        : {
            session,
            pending: null,
            uncertain: null,
            failed: false,
            refreshFailed: false,
            ...patch,
          },
    );
  };

  // Synchronously fence UI state to the active actor/workspace session.
  const activeState =
    sessionState.session === session
      ? sessionState
      : {
          session,
          pending: null,
          uncertain: null,
          failed: false,
          refreshFailed: false,
        };

  const current = () => {
    const server = servers.server$.value;
    return Boolean(
      session.alive &&
      lifetime.current === session &&
      server &&
      JSON.stringify([
        server.id,
        server.baseUrl,
        server.account$.value?.id,
        workspaces.workspace.id,
      ]) === session.identity &&
      latest.current.canEdit,
    );
  };

  useEffect(() => {
    session.alive = true;
    return () => {
      session.alive = false;
      conflicts.dismiss?.(scope);
    };
  }, [session, conflicts, scope]);

  useEffect(() => {
    locked.current = false;
    setSessionState({
      session,
      pending: null,
      uncertain: null,
      failed: false,
      refreshFailed: false,
    });
  }, [session]);

  const canonical = async (target: Target) => {
    if (!current() || !owner.server) throw new Error("Task owner unavailable");
    const variables = {
      workspaceId: owner.workspace.id,
      databaseId: target.databaseId,
    };
    const context = { signal: AbortSignal.timeout(15000) };
    const [schema, result] = await Promise.all([
      owner.server.gql({ query: databaseSchemaQuery, variables, context }),
      owner.server.gql({
        query: databaseRowQuery,
        variables: { ...variables, rowId: target.rowId },
        context,
      }),
    ]);
    const record = schema.workspace?.database;
    const row = result.workspace?.databaseRow;
    const field = record && managedTaskFields(record)?.get("task.dueDate");
    if (
      !current() ||
      !record ||
      !field ||
      record.database.deletedAt ||
      record.database.workspaceId !== owner.workspace.id ||
      record.database.id !== target.databaseId ||
      !row ||
      row.redacted ||
      row.row.id !== target.rowId ||
      row.row.databaseId !== target.databaseId ||
      row.row.deletedAt ||
      row.row.rowKind !== "task"
    ) {
      throw new Error("Task due date unavailable");
    }
    const value = row.cells.find((cell) => cell.fieldId === field.id)?.value
      .dateTime;
    return {
      field,
      value: value ?? null,
      revision: getDatabaseCellEditRevision(row, field.id),
    };
  };

  const recover = async () => {
    const target = activeState.uncertain;
    if (!target || locked.current || !current()) return;
    locked.current = true;
    patchState({ pending: target });
    try {
      await canonical(target);
      conflicts.dismiss?.(scope);
      await latest.current.onChanged();
      if (current()) {
        patchState({ uncertain: null, failed: false, refreshFailed: false });
      }
    } catch {
      if (current()) patchState({ failed: true });
    } finally {
      if (lifetime.current === session) locked.current = false;
      if (current()) patchState({ pending: null });
    }
  };

  const change = async (
    target: Target,
    selection: TaskDueSelection,
  ): Promise<TaskDueOutcome> => {
    if (!current() || locked.current) return "rejected";
    if (activeState.uncertain) return "uncertain";
    locked.current = true;
    patchState({ pending: target, failed: false, refreshFailed: false });
    let dispatched = false;
    let acknowledged = false;
    let outcome: TaskDueOutcome = "rejected";
    let applied = false;

    try {
      const basis = await canonical(target);
      const effectiveTimeZone =
        latest.current.actorTimeZone ||
        basis.field.config.dateTime?.defaultTimeZone ||
        "UTC";

      const readServerValue = async () => {
        const read = await canonical(target);
        return (
          presentTaskDue(read.value, t.language, effectiveTimeZone)?.label ??
          null
        );
      };

      const reloadLatest = async () => {
        await canonical(target);
        await latest.current.onChanged();
        if (current()) {
          patchState({ uncertain: null, failed: false, refreshFailed: false });
        }
      };

      const refreshAfterAck = async () => {
        // An inventory refresh failure after a server ACK must never be
        // misreported as an unconfirmed write or invite a blind replay.
        applied = true;
        patchState({ refreshFailed: false });
        try {
          await latest.current.onChanged();
          if (current()) patchState({ uncertain: null, failed: false });
        } catch {
          if (current()) {
            patchState({
              uncertain: target,
              failed: true,
              refreshFailed: true,
            });
          }
        }
      };

      let result: unknown;
      if (selection === "clear") {
        if (basis.field.required) {
          throw new Error("Task due date is required");
        }
        result = await executeRevisionMutation(
          conflicts,
          async (variables) => {
            if (variables.input.force) {
              const refreshed = await canonical(target);
              if (refreshed.field.required) {
                throw new Error("Task due date is required");
              }
            }
            if (!current()) throw new Error("Task due owner changed");
            dispatched = true;
            const res = await clearMutation.trigger(variables);
            acknowledged = true;
            return res;
          },
          {
            databaseId: target.databaseId,
            rowId: target.rowId,
            fieldId: basis.field.id,
            expectedEditRevision: basis.revision,
          },
          {
            scope,
            canOverwrite: current,
            attemptedAction: t["com.myoxus.database.property.due"](),
            localValue: t["com.myoxus.common.remove"](),
            readServerValue,
            reloadLatest,
            afterSuccess: async (res) => {
              if (!current()) return;
              const cleared = res.clearDatabaseCellValue;
              if (cleared?.editRevision == null || cleared.hasValue !== false) {
                throw new Error("Task due clear unconfirmed");
              }
              await refreshAfterAck();
            },
          },
        );
      } else {
        const dateTime = taskDuePresetDateTime(selection, effectiveTimeZone);
        if (!dateTime) throw new Error("Task due preset unavailable");
        const localDueLabel =
          presentTaskDue(
            {
              start: dateTime.start,
              end: dateTime.end ?? null,
              allDay: Boolean(dateTime.allDay),
              timeZone: dateTime.timeZone ?? effectiveTimeZone,
            },
            t.language,
            effectiveTimeZone,
          )?.label ?? "";
        result = await executeRevisionMutation(
          conflicts,
          async (variables) => {
            if (variables.input.force) await canonical(target);
            if (!current()) throw new Error("Task due owner changed");
            dispatched = true;
            const res = await updateMutation.trigger(variables);
            acknowledged = true;
            return res;
          },
          {
            databaseId: target.databaseId,
            rowId: target.rowId,
            fieldId: basis.field.id,
            expectedEditRevision: basis.revision,
            value: { dateTime },
          },
          {
            scope,
            canOverwrite: current,
            attemptedAction: t["com.myoxus.database.property.due"](),
            localValue: localDueLabel,
            readServerValue,
            reloadLatest,
            afterSuccess: async (res) => {
              if (!current()) return;
              const revision = res.updateDatabaseCellValue?.editRevision;
              if (revision == null) throw new Error("Task due unconfirmed");
              await refreshAfterAck();
            },
          },
        );
      }

      if (result === undefined && current() && !applied) {
        outcome = "uncertain";
        patchState({ uncertain: target });
      }
    } catch (error) {
      if (current()) {
        const rejected =
          !acknowledged &&
          ["forbidden", "missing"].includes(classifyDatabaseError(error));
        if (dispatched && !rejected) {
          patchState({
            failed: true,
            uncertain: target,
            refreshFailed: applied,
          });
          if (!applied) outcome = "uncertain";
        } else {
          patchState({ failed: true });
        }
      }
    } finally {
      if (lifetime.current === session) locked.current = false;
      if (current()) patchState({ pending: null });
    }

    return current() ? (applied ? "applied" : outcome) : "rejected";
  };

  return {
    canEdit,
    pending: activeState.pending,
    uncertain: activeState.uncertain,
    failed: activeState.failed,
    refreshFailed: activeState.refreshFailed,
    change,
    recover,
  };
}
