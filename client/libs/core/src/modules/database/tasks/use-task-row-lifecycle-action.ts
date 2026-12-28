// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server/services/workspace-server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  type DatabaseSchemaRecordFragment,
  databaseRowQuery,
  databaseSchemaQuery,
  deleteDatabaseRowMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import { notify, useConfirmModal } from "@myoxus/ui-facade";
import {
  createElement,
  type ReactNode,
  type RefObject,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";

import { databaseManagedCapabilities } from "../managed";
import { useDatabaseConflictController } from "../presence";
import { executeRevisionMutation } from "../presence/execute-revision-mutation";
import type { DatabaseChangeHandler } from "../shared";
import type { DatabaseRowRecord } from "../types";
import { openDatabaseDialogAfterMenuClose } from "../view-controls";
import type { TaskMoveRetentionSlot } from "./task-move-controller";
import { TaskMoveModal } from "./task-move-modal";
import { useTaskIdentity } from "./use-workspace-tasks";

type Target = { databaseId: string; rowId: string; title?: string };

export interface TaskRowLifecycleOptions {
  /** Guard against discarding unsaved `TaskDetail` edits before navigating or trashing the selected task. */
  requestLeave?: (proceed: () => void) => void;
  /** Identifies whether `target` is currently open in `TaskDetail`. */
  isSelectedTask?: (target: Target) => boolean;
  /** Restores focus to a durable page control after ConfirmModal exits following an acknowledged deletion. */
  onDeletedFocusFallback?: () => void;
}

/**
 * On-demand canonical row-lifecycle owner for `/tasks` List & Kanban menus.
 * Inventory rows lack `DatabaseRowRecord.editRevision`, so move and trash
 * actions fetch canonical `databaseSchemaQuery` + `databaseRowQuery` on demand
 * fenced by `useTaskIdentity`, mount `TaskMoveModal` outside every dropdown
 * (`LRN-20261015-MODAL-UNMOUNT`), honor `TaskDetail` unsaved-edit leave guards,
 * and execute revision-checked trash through `useConfirmModal` +
 * `executeRevisionMutation`.
 */
export function useTaskRowLifecycleAction(
  onChanged: DatabaseChangeHandler,
  onRowDeleted?: (databaseId: string, rowId: string) => void,
  enabled = true,
  options?: TaskRowLifecycleOptions,
) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const servers = useService(WorkspaceServerService);
  const workspaces = useService(WorkspaceService);
  const guard = useService(GuardService);
  const canWrite = useLiveData(guard.can$("Workspace_CreateDoc"));
  const canEdit = Boolean(canWrite && enabled);
  const conflicts = useDatabaseConflictController();
  const { openConfirmModal, closeConfirmModal } = useConfirmModal();
  const deleteMutation = useMutation(
    { mutation: deleteDatabaseRowMutation },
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
  const scope = `task-lifecycle:${owner.identity}:${instance}`;
  const latest = useRef({
    onChanged,
    onRowDeleted,
    canEdit,
    requestLeave: options?.requestLeave,
    isSelectedTask: options?.isSelectedTask,
    onDeletedFocusFallback: options?.onDeletedFocusFallback,
  });
  latest.current = {
    onChanged,
    onRowDeleted,
    canEdit,
    requestLeave: options?.requestLeave,
    isSelectedTask: options?.isSelectedTask,
    onDeletedFocusFallback: options?.onDeletedFocusFallback,
  };
  const locked = useRef(false);
  const schedulingLeave = useRef(false);
  const confirmActive = useRef(false);
  const moveRetention = useRef<TaskMoveRetentionSlot["current"]>(undefined);

  const [sessionState, setSessionState] = useState<{
    session: typeof session;
    pending: Target | null;
  }>({
    session,
    pending: null,
  });
  const [moveState, setMoveState] = useState<{
    session: typeof session;
    record: DatabaseSchemaRecordFragment;
    row: DatabaseRowRecord;
    returnFocusRef: RefObject<HTMLButtonElement | null>;
  } | null>(null);

  const setPending = (pending: Target | null) => {
    setSessionState({ session, pending });
  };

  const activePending =
    sessionState.session === session ? sessionState.pending : null;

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
      if (confirmActive.current) {
        confirmActive.current = false;
        closeConfirmModal();
      }
    };
  }, [session, conflicts, scope, closeConfirmModal]);

  useEffect(() => {
    locked.current = false;
    schedulingLeave.current = false;
    moveRetention.current = undefined;
    setSessionState({ session, pending: null });
    setMoveState(null);
    if (confirmActive.current) {
      confirmActive.current = false;
      closeConfirmModal();
    }
  }, [session, closeConfirmModal]);

  const loadCanonical = async (target: Target) => {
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
    if (
      !current() ||
      !record ||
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
      throw new Error("Task unavailable");
    }
    return { record, row };
  };

  const executeOpenMove = async (
    target: Target,
    returnFocusRef: RefObject<HTMLButtonElement | null>,
  ) => {
    if (!current() || locked.current) return false;
    locked.current = true;
    setPending(target);
    let scheduledModal = false;
    try {
      const { record, row } = await loadCanonical(target);
      const capabilities = databaseManagedCapabilities(record);
      if (!capabilities.workspaceTasks || !capabilities.ready) {
        throw new Error("Task move unavailable");
      }
      if (!current()) return false;
      scheduledModal = true;
      openDatabaseDialogAfterMenuClose(() => {
        if (lifetime.current === session) locked.current = false;
        if (!current()) return;
        setPending(null);
        setMoveState({ session, record, row, returnFocusRef });
      });
      return true;
    } catch {
      if (current()) {
        notify.error({
          title: t["com.myoxus.database.tasks.move-to-project"](),
          message: t["com.myoxus.database.row_detail.unavailable"](),
        });
        returnFocusRef.current?.focus();
      }
      return false;
    } finally {
      if (!scheduledModal) {
        if (lifetime.current === session) locked.current = false;
        if (current()) setPending(null);
      }
    }
  };

  const openMove = async (
    target: Target,
    returnFocusRef: RefObject<HTMLButtonElement | null>,
  ) => {
    if (!current() || locked.current || schedulingLeave.current) return false;
    const requestLeave = latest.current.requestLeave;
    if (requestLeave) {
      schedulingLeave.current = true;
      openDatabaseDialogAfterMenuClose(() => {
        if (lifetime.current === session) schedulingLeave.current = false;
        if (!current()) return;
        requestLeave(() => {
          void executeOpenMove(target, returnFocusRef);
        });
      });
      return true;
    }
    return executeOpenMove(target, returnFocusRef);
  };

  const executeRequestTrash = async (
    target: Target,
    returnFocusRef: RefObject<HTMLButtonElement | null>,
  ) => {
    if (!current() || locked.current) return false;
    locked.current = true;
    setPending(target);
    let scheduledConfirm = false;
    try {
      const { row } = await loadCanonical(target);
      if (!current()) return false;
      scheduledConfirm = true;
      openDatabaseDialogAfterMenuClose(() => {
        if (lifetime.current === session) locked.current = false;
        if (!current()) return;
        setPending(null);
        confirmActive.current = true;
        let exitOutcome: "cancel" | "conflict" | "deleted" = "cancel";

        openConfirmModal({
          danger: true,
          returnFocus: false,
          title: t["com.myoxus.moveToTrash.title"](),
          description: t["com.myoxus.moveToTrash.confirmModal.description"]({
            title: row.row.title,
          }),
          confirmText: t["com.myoxus.moveToTrash.title"](),
          cancelText: t.Cancel(),
          onCancel: () => {
            confirmActive.current = false;
          },
          onExitTransitionEnd: () => {
            // Runs after ConfirmModal's FocusTrap unmounts: preserve focus in
            // DatabaseConflictModal on conflict, restore trigger on cancel, and
            // move focus to a durable page control after acknowledged deletion.
            if (exitOutcome === "cancel") {
              returnFocusRef.current?.focus();
            } else if (exitOutcome === "deleted") {
              latest.current.onDeletedFocusFallback?.();
            }
          },
          onConfirm: async () => {
            confirmActive.current = false;
            if (!current() || locked.current) return;
            locked.current = true;
            setPending(target);
            let applied = false;
            try {
              const result = await executeRevisionMutation(
                conflicts,
                async (variables) => {
                  if (variables.input.force) {
                    if (!current() || locked.current) {
                      throw new Error("Task trash unavailable");
                    }
                    locked.current = true;
                    setPending(target);
                    try {
                      await loadCanonical(target);
                      if (!current()) {
                        throw new Error("Task trash owner changed");
                      }
                      return await deleteMutation.trigger(variables);
                    } finally {
                      if (lifetime.current === session) locked.current = false;
                      if (current()) setPending(null);
                    }
                  }
                  if (!current()) throw new Error("Task trash owner changed");
                  return deleteMutation.trigger(variables);
                },
                {
                  databaseId: target.databaseId,
                  rowId: row.row.id,
                  expectedEditRevision: row.row.editRevision,
                },
                {
                  scope,
                  canOverwrite: current,
                  attemptedAction: t["com.myoxus.moveToTrash.title"](),
                  localValue: row.row.title,
                  readServerValue: async () => {
                    if (!current() || !owner.server) return null;
                    const res = await owner.server.gql({
                      query: databaseRowQuery,
                      variables: {
                        workspaceId: owner.workspace.id,
                        databaseId: target.databaseId,
                        rowId: row.row.id,
                        includeTrashed: true,
                      },
                      context: { signal: AbortSignal.timeout(15000) },
                    });
                    if (!current()) return null;
                    const dbRow = res.workspace?.databaseRow;
                    if (
                      !dbRow ||
                      dbRow.redacted ||
                      dbRow.row.id !== row.row.id ||
                      dbRow.row.databaseId !== target.databaseId
                    ) {
                      return null;
                    }
                    return dbRow.row.title;
                  },
                  reloadLatest: async () => {
                    await latest.current.onChanged();
                  },
                  afterSuccess: async () => {
                    if (!current()) return;
                    applied = true;
                    exitOutcome = "deleted";
                    latest.current.onRowDeleted?.(
                      target.databaseId,
                      row.row.id,
                    );
                    try {
                      await latest.current.onChanged({
                        kind: "row_deleted",
                        target: { rowId: row.row.id },
                      });
                    } catch {
                      // Delete already committed; avoid misleading failure toast.
                    }
                  },
                },
              );
              if (result === undefined && current() && !applied) {
                exitOutcome = "conflict";
              }
            } catch {
              if (current() && !applied) {
                notify.error({
                  title: t["com.myoxus.moveToTrash.title"](),
                  message: t["com.myoxus.common.operation-failed"](),
                });
              }
            } finally {
              if (lifetime.current === session) locked.current = false;
              if (current()) setPending(null);
            }
          },
        });
      });
      return true;
    } catch {
      if (current()) {
        notify.error({
          title: t["com.myoxus.moveToTrash.title"](),
          message: t["com.myoxus.database.row_detail.unavailable"](),
        });
        returnFocusRef.current?.focus();
      }
      return false;
    } finally {
      if (!scheduledConfirm) {
        if (lifetime.current === session) locked.current = false;
        if (current()) setPending(null);
      }
    }
  };

  const requestTrash = async (
    target: Target,
    returnFocusRef: RefObject<HTMLButtonElement | null>,
  ) => {
    if (!current() || locked.current || schedulingLeave.current) return false;
    const requestLeave = latest.current.requestLeave;
    const isSelected = latest.current.isSelectedTask?.(target) ?? false;
    if (requestLeave && isSelected) {
      schedulingLeave.current = true;
      openDatabaseDialogAfterMenuClose(() => {
        if (lifetime.current === session) schedulingLeave.current = false;
        if (!current()) return;
        requestLeave(() => {
          void executeRequestTrash(target, returnFocusRef);
        });
      });
      return true;
    }
    return executeRequestTrash(target, returnFocusRef);
  };

  const activeMove =
    moveState && moveState.session === session ? moveState : null;

  const modal: ReactNode = activeMove
    ? createElement(TaskMoveModal, {
        retention: moveRetention,
        record: activeMove.record,
        row: activeMove.row,
        returnFocusRef: activeMove.returnFocusRef,
        onChanged: (change) => latest.current.onChanged(change),
        onClose: () => setMoveState(null),
      })
    : null;

  return {
    canEdit,
    busy: Boolean(activePending),
    pending: activePending,
    openMove,
    requestTrash,
    modal,
  };
}
