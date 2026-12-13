// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Git Sync — Activity tab coordinator.
 *
 * Workspace-scoped runtime inspection for status, runs, conflicts, and
 * bindings. Conflict actions call the authoritative server mutations and
 * refresh the runtime state rather than maintaining client-side conflict state.
 */
import {
  getGitSyncBindingsQuery,
  getGitSyncConflictsQuery,
  getGitSyncFileBindingsQuery,
  getGitSyncFileConflictsQuery,
  getGitSyncRunsQuery,
  getGitSyncStatusQuery,
  GitSyncConflictResolution,
  resolveGitSyncConflictMutation,
  resolveGitSyncFileConflictMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { ResetIcon } from "@myoxus/icons/react";
import {
  Button,
  IconButton,
  notify,
  SettingsCollectionToolbar,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsEmptyState,
  SettingsNotice,
  SettingsSectionHeading,
  SettingsStatusText,
  SettingsSummaryGrid,
  Stack,
  StatCell,
} from "@myoxus/ui-facade";
import { useMemo, useRef, useState } from "react";

import { WorkspacePicker } from "../../components/domain-pickers";
import { AdminConfirmModal } from "../../components/shared/admin-confirm-modal";
import { useMutateQueryResource, useMutation } from "../../use-mutation";
import { useQuery } from "../../use-query";
import { BindingsSection } from "./bindings-section";
import { ConflictsSection, resolveLabel } from "./conflicts-section";
import { GitSyncQueryFailure } from "./git-sync-recovery";
import { RunsSection } from "./runs-section";

function formatLabel(value: string): string {
  return value
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/_/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase());
}

type PendingResolution = {
  workspaceId: string;
  conflictId: string;
  repoPath: string;
  kind: "document" | "file";
  resolution: GitSyncConflictResolution;
  mergedContent?: string;
};

const RESOLUTION_CONFIRM_KEYS = {
  [GitSyncConflictResolution.MyoxusWins]:
    "admin.git-sync.activity.confirm.MyoxusWins",
  [GitSyncConflictResolution.GitWins]:
    "admin.git-sync.activity.confirm.GitWins",
  [GitSyncConflictResolution.Dismissed]:
    "admin.git-sync.activity.confirm.Dismissed",
  [GitSyncConflictResolution.ManualMerge]:
    "admin.git-sync.activity.confirm.ManualMerge",
} as const;

export function ActivityTab() {
  const i18n = useI18n();
  const [selectedWorkspaceId, setSelectedWorkspaceId] = useState<string | null>(
    null,
  );
  const [manualMergeByConflict, setManualMergeByConflict] = useState<
    Record<string, string>
  >({});
  const [pickerGeneration, setPickerGeneration] = useState(0);
  const [pendingResolution, setPendingResolution] =
    useState<PendingResolution | null>(null);
  const [discardOpen, setDiscardOpen] = useState(false);
  const [resolving, setResolving] = useState(false);
  const [readbackRequired, setReadbackRequired] = useState(false);
  const resolvingRef = useRef(false);
  const [resolutionError, setResolutionError] = useState<string | null>(null);
  const revalidate = useMutateQueryResource();
  const { trigger: resolveDocConflict, isMutating: resolvingDoc } = useMutation(
    {
      mutation: resolveGitSyncConflictMutation,
    },
  );
  const { trigger: resolveFileConflict, isMutating: resolvingFile } =
    useMutation({
      mutation: resolveGitSyncFileConflictMutation,
    });

  const variables = selectedWorkspaceId
    ? { workspaceId: selectedWorkspaceId }
    : undefined;
  const statusQuery = useQuery(
    variables ? { query: getGitSyncStatusQuery, variables } : undefined,
  );
  const runsQuery = useQuery(
    variables
      ? { query: getGitSyncRunsQuery, variables: { ...variables, take: 10 } }
      : undefined,
  );
  const docConflictsQuery = useQuery(
    variables ? { query: getGitSyncConflictsQuery, variables } : undefined,
  );
  const fileConflictsQuery = useQuery(
    variables
      ? {
          query: getGitSyncFileConflictsQuery,
          variables: { ...variables, resolved: false },
        }
      : undefined,
  );
  const docBindingsQuery = useQuery(
    variables ? { query: getGitSyncBindingsQuery, variables } : undefined,
  );
  const fileBindingsQuery = useQuery(
    variables
      ? {
          query: getGitSyncFileBindingsQuery,
          variables: { ...variables, includeTombstoned: true },
        }
      : undefined,
  );

  const status = statusQuery.data?.workspace?.gitSyncStatus;
  const runs = runsQuery.data?.workspace?.gitSyncRuns ?? [];
  const docConflicts =
    docConflictsQuery.data?.workspace?.gitSyncConflicts ?? [];
  const fileConflicts =
    fileConflictsQuery.data?.workspace?.gitSyncFileConflicts ?? [];
  const docBindings = docBindingsQuery.data?.workspace?.gitSyncBindings ?? [];
  const fileBindings =
    fileBindingsQuery.data?.workspace?.gitSyncFileBindings ?? [];
  const isLoading = Boolean(
    selectedWorkspaceId &&
    (statusQuery.isLoading ||
      runsQuery.isLoading ||
      docConflictsQuery.isLoading ||
      fileConflictsQuery.isLoading ||
      docBindingsQuery.isLoading ||
      fileBindingsQuery.isLoading),
  );
  const hasErrors = Boolean(
    statusQuery.error ||
    runsQuery.error ||
    docConflictsQuery.error ||
    fileConflictsQuery.error ||
    docBindingsQuery.error ||
    fileBindingsQuery.error,
  );
  const failedQuery = [
    { query: statusQuery, operationName: "getGitSyncStatus" },
    { query: runsQuery, operationName: "getGitSyncRuns" },
    { query: docConflictsQuery, operationName: "getGitSyncConflicts" },
    { query: fileConflictsQuery, operationName: "getGitSyncFileConflicts" },
    { query: docBindingsQuery, operationName: "getGitSyncBindings" },
    { query: fileBindingsQuery, operationName: "getGitSyncFileBindings" },
  ].find(({ query }) => query.error)?.operationName;
  const busy = resolving || resolvingDoc || resolvingFile || readbackRequired;
  const hasDraft = Object.values(manualMergeByConflict).some(
    (value) => value.length > 0,
  );

  const totals = useMemo(
    () => ({
      openDocConflicts: status?.openDocConflicts ?? docConflicts.length,
      openFileConflicts: status?.openFileConflicts ?? fileConflicts.length,
      totalDocBindings: status?.totalDocBindings ?? docBindings.length,
      totalFileBindings: status?.totalFileBindings ?? fileBindings.length,
    }),
    [
      docBindings.length,
      docConflicts.length,
      fileBindings.length,
      fileConflicts.length,
      status,
    ],
  );

  async function refreshWorkspaceRuntime(workspaceId: string) {
    const onlySelectedWorkspace = (
      vars: { workspaceId?: string } | undefined,
    ) => vars?.workspaceId === workspaceId;
    await Promise.all([
      revalidate(getGitSyncStatusQuery, onlySelectedWorkspace),
      revalidate(getGitSyncRunsQuery, onlySelectedWorkspace),
      revalidate(getGitSyncConflictsQuery, onlySelectedWorkspace),
      revalidate(getGitSyncFileConflictsQuery, onlySelectedWorkspace),
      revalidate(getGitSyncBindingsQuery, onlySelectedWorkspace),
      revalidate(getGitSyncFileBindingsQuery, onlySelectedWorkspace),
    ]);
  }

  function requestResolution(
    conflictId: string,
    resolution: GitSyncConflictResolution,
    kind: "document" | "file",
    repoPath: string,
  ) {
    if (!selectedWorkspaceId || busy) return;
    const mergedContent =
      resolution === GitSyncConflictResolution.ManualMerge
        ? manualMergeByConflict[conflictId]
        : undefined;
    if (
      resolution === GitSyncConflictResolution.ManualMerge &&
      !mergedContent?.trim()
    ) {
      notify.error({
        title: i18n.t("admin.git-sync.activity.manual-merge-required"),
      });
      return;
    }
    setResolutionError(null);
    setPendingResolution({
      workspaceId: selectedWorkspaceId,
      conflictId,
      repoPath,
      resolution,
      kind,
      mergedContent,
    });
  }

  async function confirmResolution() {
    const pending = pendingResolution;
    if (!pending || resolvingRef.current) return;
    const conflicts =
      pending.kind === "document" ? docConflicts : fileConflicts;
    if (
      pending.workspaceId !== selectedWorkspaceId ||
      !conflicts.some((conflict) => conflict.id === pending.conflictId)
    ) {
      setPendingResolution(null);
      setResolutionError(i18n.t("admin.git-sync.activity.conflict-changed"));
      return;
    }
    resolvingRef.current = true;
    setResolving(true);
    let applied = false;
    try {
      if (pending.kind === "document") {
        const result = await resolveDocConflict({
          input: {
            conflictId: pending.conflictId,
            resolution: pending.resolution,
            mergedContent: pending.mergedContent,
          },
        });
        if (result?.resolveGitSyncConflict !== true) {
          throw new Error("Conflict action not acknowledged");
        }
      } else {
        const result = await resolveFileConflict({
          input: {
            conflictId: pending.conflictId,
            resolution: pending.resolution,
          },
        });
        if (result?.resolveGitSyncFileConflict !== true) {
          throw new Error("Conflict action not acknowledged");
        }
      }
      applied = true;
      setReadbackRequired(true);
      setPendingResolution(null);
      setManualMergeByConflict((previous) => {
        const next = { ...previous };
        delete next[pending.conflictId];
        return next;
      });
      await refreshWorkspaceRuntime(pending.workspaceId);
      setReadbackRequired(false);
      notify.success({
        title: i18n.t("admin.git-sync.activity.resolve-success"),
      });
    } catch {
      setResolutionError(
        i18n.t(
          applied
            ? "admin.git-sync.activity.readback-failed"
            : "admin.git-sync.activity.resolution-failed",
        ),
      );
    } finally {
      resolvingRef.current = false;
      setResolving(false);
    }
  }

  return (
    <Stack>
      <Stack>
        <SettingsSectionHeading level={2}>
          {i18n.t("admin.git-sync.activity.title")}
        </SettingsSectionHeading>
        <SettingsStatusText>
          {i18n.t("admin.git-sync.activity.description")}
        </SettingsStatusText>
        <SettingsCollectionToolbar
          search={
            <WorkspacePicker
              key={pickerGeneration}
              label={i18n.t("admin.git-sync.activity.workspace-picker.label")}
              value={selectedWorkspaceId}
              onChange={setSelectedWorkspaceId}
              disabled={busy || hasDraft || Boolean(pendingResolution)}
              placeholder={i18n.t(
                "admin.git-sync.activity.workspace-picker.placeholder",
              )}
              data-testid="git-sync-activity-workspace-picker"
            />
          }
          actions={
            <IconButton
              type="button"
              icon={<ResetIcon aria-hidden="true" />}
              tooltip={i18n.t("admin.actions.reset")}
              disabled={busy || hasDraft || Boolean(pendingResolution)}
              onClick={() => {
                setSelectedWorkspaceId(null);
                setPickerGeneration((value) => value + 1);
                setResolutionError(null);
              }}
            />
          }
        />
        {hasDraft ? (
          <SettingsNotice
            tone="info"
            title={i18n.t("admin.state.unsaved-changes")}
          >
            <Stack>
              {i18n.t("admin.git-sync.activity.draft-workspace-lock")}
              <Button
                type="button"
                variant="ghost"
                disabled={busy || Boolean(pendingResolution)}
                onClick={() => setDiscardOpen(true)}
              >
                {i18n.t("admin.actions.discard")}
              </Button>
            </Stack>
          </SettingsNotice>
        ) : null}
        {resolutionError && !pendingResolution ? (
          <SettingsNotice tone="error">
            <Stack>
              {resolutionError}
              {readbackRequired && selectedWorkspaceId ? (
                <Button
                  type="button"
                  disabled={resolving}
                  onClick={async () => {
                    if (resolvingRef.current || !selectedWorkspaceId) return;
                    resolvingRef.current = true;
                    setResolving(true);
                    try {
                      await refreshWorkspaceRuntime(selectedWorkspaceId);
                      setReadbackRequired(false);
                      setResolutionError(null);
                    } catch {
                      setResolutionError(
                        i18n.t("admin.git-sync.activity.readback-failed"),
                      );
                    } finally {
                      resolvingRef.current = false;
                      setResolving(false);
                    }
                  }}
                >
                  {i18n.t("admin.git-sync.recovery.reload")}
                </Button>
              ) : null}
            </Stack>
          </SettingsNotice>
        ) : null}

        {!selectedWorkspaceId ? (
          <SettingsEmptyState
            title={i18n.t("admin.git-sync.activity.no-workspace")}
            description={i18n.t("admin.git-sync.activity.no-workspace.desc")}
          />
        ) : hasErrors && !readbackRequired ? (
          <GitSyncQueryFailure
            tab="activity"
            operationName={failedQuery ?? "getGitSyncStatus"}
            onReload={async () => {
              await Promise.all([
                statusQuery.mutate(),
                runsQuery.mutate(),
                docConflictsQuery.mutate(),
                fileConflictsQuery.mutate(),
                docBindingsQuery.mutate(),
                fileBindingsQuery.mutate(),
              ]);
            }}
          />
        ) : isLoading ? (
          <SettingsEmptyState title={i18n.t("admin.common.loading")} />
        ) : null}
      </Stack>

      {selectedWorkspaceId && !isLoading && !hasErrors ? (
        <>
          <SettingsSummaryGrid cols={4}>
            <StatCell
              label={i18n.t("admin.git-sync.activity.open-doc-conflicts")}
              value={totals.openDocConflicts}
            />
            <StatCell
              label={i18n.t("admin.git-sync.activity.open-file-conflicts")}
              value={totals.openFileConflicts}
            />
            <StatCell
              label={i18n.t("admin.git-sync.activity.doc-bindings")}
              value={totals.totalDocBindings}
            />
            <StatCell
              label={i18n.t("admin.git-sync.activity.file-bindings")}
              value={totals.totalFileBindings}
            />
          </SettingsSummaryGrid>

          {status?.partialSessionId ? (
            <SettingsNotice
              tone={status.partialFailedItems ? "warning" : "info"}
            >
              {i18n.t("admin.git-sync.activity.partial-summary", {
                status: formatLabel(status.partialStatus ?? ""),
                processed: String(status.partialProcessedItems ?? 0),
                total: String(status.partialTotalItems ?? 0),
                failed: String(status.partialFailedItems ?? 0),
              })}
              {status.partialHasMore
                ? ` ${i18n.t("admin.git-sync.activity.partial-has-more")}`
                : ""}
            </SettingsNotice>
          ) : null}

          <ConflictsSection
            docConflicts={docConflicts}
            fileConflicts={fileConflicts}
            manualMergeByConflict={manualMergeByConflict}
            onManualMergeChange={(conflictId, value) =>
              setManualMergeByConflict((prev) => ({
                ...prev,
                [conflictId]: value,
              }))
            }
            disabled={busy || Boolean(pendingResolution)}
            onRequestResolution={requestResolution}
          />

          <RunsSection runs={runs} />

          <BindingsSection
            docBindings={docBindings}
            fileBindings={fileBindings}
          />
        </>
      ) : null}

      <AdminConfirmModal
        open={Boolean(pendingResolution)}
        autoFocusConfirm={false}
        title={
          pendingResolution
            ? resolveLabel(i18n, pendingResolution.resolution)
            : i18n.t("admin.common.confirm")
        }
        confirmButtonOptions={{ disabled: busy }}
        cancelButtonOptions={{ disabled: busy }}
        onOpenChange={(open) => {
          if (!open && !busy) setPendingResolution(null);
        }}
        onConfirm={confirmResolution}
      >
        {pendingResolution ? (
          <Stack>
            <SettingsDefinitionList>
              <SettingsDefinitionItem
                label={i18n.t("admin.git-sync.activity.workspace-picker.label")}
                mono
              >
                {pendingResolution.workspaceId}
              </SettingsDefinitionItem>
              <SettingsDefinitionItem
                label={i18n.t("admin.storage.dir.path")}
                mono
              >
                {pendingResolution.repoPath}
              </SettingsDefinitionItem>
            </SettingsDefinitionList>
            {i18n.t(RESOLUTION_CONFIRM_KEYS[pendingResolution.resolution])}
            {resolutionError ? (
              <SettingsNotice tone="error">{resolutionError}</SettingsNotice>
            ) : null}
          </Stack>
        ) : undefined}
      </AdminConfirmModal>
      <AdminConfirmModal
        open={discardOpen}
        title={i18n.t("admin.unsaved.discard-title")}
        description={i18n.t("admin.unsaved.discard-description")}
        confirmText={i18n.t("admin.actions.discard")}
        onOpenChange={setDiscardOpen}
        onConfirm={() => {
          setManualMergeByConflict({});
          setDiscardOpen(false);
        }}
      />
    </Stack>
  );
}
