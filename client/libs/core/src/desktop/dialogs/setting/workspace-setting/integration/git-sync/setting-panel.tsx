// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import {
  useMutateQueryResource,
  useMutation,
} from "@myoxus/core/components/hooks/use-mutation";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import { GitContentPendingNotice } from "@myoxus/core/components/workspace-content-operation/git-pending";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { WorkspaceContentOperationService } from "@myoxus/core/modules/workspace-content-operation";
import { UserFriendlyError } from "@myoxus/error";
import {
  deleteGitSyncProfileMutation,
  getGitSyncBindingsQuery,
  getGitSyncConflictsQuery,
  getGitSyncFileBindingsQuery,
  getGitSyncFileConflictsQuery,
  getGitSyncPoliciesQuery,
  type GetGitSyncProfileDeleteImpactMutation,
  getGitSyncProfileDeleteImpactMutation,
  getGitSyncProfileQuery,
  getGitSyncRunsQuery,
  getGitSyncStatusQuery,
  GitSyncCronMisfirePolicy,
  GitSyncTriggerMode,
  triggerGitSyncMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { GithubIcon } from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import { ConfirmModal, Loading } from "@myoxus/ui-facade";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Button,
  EmptyState,
  Group,
  notify,
  SettingsControlEmpty,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsListItemMeta,
  SettingsNotice,
  SettingsSection,
  SettingsStatusText,
  Stack,
} from "../../../primitives";
import { IntegrationSettingHeader } from "../setting";
import { BindingPanel } from "./binding-panel";
import { ConflictPanel } from "./conflict-panel";
import {
  ProfileFileHandlingReadOnlyRows,
  ProfileFileHandlingRows,
} from "./file-handling-rows";
import { ProfileForm } from "./profile-form";
import {
  RunCountersMeta,
  RunFileDiagnostics,
  RunHistory,
  StatusBadge,
} from "./run-history";
import { ProfileTriggerEditor } from "./trigger-editor";
import {
  authMethodLabel,
  formatDate,
  type GitSyncPolicies,
  type GitSyncProfile,
  syncDirectionLabel,
  triggerModeLabel,
} from "./types";

const GitSyncSettingHeader = ({ action }: { action?: ReactNode }) => {
  const t = useI18n();
  return (
    <IntegrationSettingHeader
      icon={<GithubIcon />}
      name={t["com.myoxus.integration.git-sync.name"]()}
      desc={t["com.myoxus.integration.git-sync.desc"]()}
      action={action}
    />
  );
};

type DeleteImpact =
  GetGitSyncProfileDeleteImpactMutation["gitSyncProfileDeleteImpact"];

/**
 * Destructive Git Sync profile removal trigger backed by server delete-impact
 * preview and a non-autofocused confirmation modal matching Admin dialogs.
 */
function DeleteProfileButton({
  profileId,
  onDeleted,
}: {
  profileId: string;
  onDeleted: () => Promise<unknown>;
}) {
  const t = useI18n();
  const { trigger: deleteProfile, isMutating: deleting } = useMutation({
    mutation: deleteGitSyncProfileMutation,
  });
  const { trigger: loadDeleteImpact, isMutating: loadingImpact } = useMutation({
    mutation: getGitSyncProfileDeleteImpactMutation,
  });
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [impact, setImpact] = useState<DeleteImpact | null>(null);
  const [impactError, setImpactError] = useState<string | null>(null);
  const impactRequestIdRef = useRef(0);

  useEffect(() => {
    return () => {
      impactRequestIdRef.current += 1;
    };
  }, []);

  const fetchImpact = useAsyncCallback(async () => {
    const requestId = ++impactRequestIdRef.current;
    setImpact(null);
    setImpactError(null);
    try {
      const result = await loadDeleteImpact({ profileId });
      if (impactRequestIdRef.current !== requestId) return;
      setImpact(result.gitSyncProfileDeleteImpact);
    } catch (err) {
      if (impactRequestIdRef.current !== requestId) return;
      setImpactError(
        UserFriendlyError.fromAny(err).message ||
          t["com.myoxus.integration.git-sync.delete-confirm.impact-error"](),
      );
    }
  }, [loadDeleteImpact, profileId, t]);

  const handleOpenConfirm = useCallback(() => {
    setConfirmOpen(true);
    void fetchImpact();
  }, [fetchImpact]);

  const handleOpenChange = useCallback(
    (open: boolean) => {
      if (deleting) return;
      setConfirmOpen(open);
      if (!open) {
        impactRequestIdRef.current += 1;
        setImpact(null);
        setImpactError(null);
      }
    },
    [deleting],
  );

  const handleDeleteProfile = useAsyncCallback(async () => {
    if (!impact) return;
    try {
      await deleteProfile({ profileId });
      setConfirmOpen(false);
      notify.success({
        title: t["com.myoxus.integration.git-sync.profile-deleted"](),
      });
      await onDeleted();
    } catch (err) {
      notify.error({
        error: UserFriendlyError.fromAny(err),
      });
    }
  }, [deleteProfile, impact, onDeleted, profileId, t]);

  return (
    <>
      <Button
        variant="error"
        onClick={handleOpenConfirm}
        disabled={deleting}
        loading={deleting}
      >
        {t["com.myoxus.integration.git-sync.delete-profile"]()}
      </Button>
      <ConfirmModal
        open={confirmOpen}
        onOpenChange={handleOpenChange}
        closeOnConfirm={false}
        danger
        autoFocusConfirm={false}
        title={t["com.myoxus.integration.git-sync.delete-confirm.title"]()}
        description={t[
          "com.myoxus.integration.git-sync.delete-confirm.description"
        ]()}
        confirmText={t["com.myoxus.integration.git-sync.delete-profile"]()}
        cancelText={t["Cancel"]()}
        confirmButtonOptions={{
          variant: "error",
          loading: deleting,
          disabled: deleting || loadingImpact || !impact,
        }}
        cancelButtonOptions={{
          disabled: deleting,
        }}
        onConfirm={handleDeleteProfile}
      >
        {loadingImpact ? (
          <SettingsStatusText>
            {t["com.myoxus.integration.git-sync.delete-confirm.loading"]()}
          </SettingsStatusText>
        ) : impactError ? (
          <Stack>
            <SettingsNotice tone="error">{impactError}</SettingsNotice>
            <Group justify="flex-start">
              <Button variant="secondary" onClick={() => void fetchImpact()}>
                {t["Retry"]()}
              </Button>
            </Group>
          </Stack>
        ) : impact ? (
          <SettingsDefinitionList data-testid="git-sync-delete-impact">
            <SettingsDefinitionItem
              label={t["com.myoxus.integration.git-sync.delete-confirm.runs"]()}
            >
              {impact.runs}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={t["com.myoxus.integration.git-sync.section.bindings"]()}
            >
              {impact.documentBindings}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={t["com.myoxus.integration.git-sync.bindings.files"]()}
            >
              {impact.fileBindings}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={t[
                "com.myoxus.integration.git-sync.delete-confirm.open-conflicts"
              ]()}
            >
              {impact.openConflicts}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={t[
                "com.myoxus.integration.git-sync.delete-confirm.credentials"
              ]()}
            >
              {impact.credentials}
            </SettingsDefinitionItem>
          </SettingsDefinitionList>
        ) : null}
      </ConfirmModal>
    </>
  );
}

export const GitSyncSettingPanel = () => {
  const t = useI18n();
  const {
    data: policiesData,
    error: policiesError,
    mutate: mutatePolicies,
  } = useQuery({ query: getGitSyncPoliciesQuery }, { suspense: false });
  const policies = policiesData?.serverConfig?.gitSync;

  if (policiesError && !policiesData) {
    return (
      <Stack>
        <GitSyncSettingHeader />
        <SettingsNotice tone="error">
          {t["com.myoxus.error.unexpected-error.title"]()}
        </SettingsNotice>
        <Group justify="flex-start">
          <Button variant="secondary" onClick={() => void mutatePolicies()}>
            {t["Retry"]()}
          </Button>
        </Group>
      </Stack>
    );
  }

  if (!policiesData) return <Loading />;
  return (
    <GitSyncSettingPanelContent
      gitSyncEnabled={policies?.enabled ?? false}
      policies={policies}
    />
  );
};

const GitSyncSettingPanelContent = ({
  gitSyncEnabled,
  policies,
}: {
  gitSyncEnabled: boolean;
  policies?: GitSyncPolicies;
}) => {
  const t = useI18n();
  const workspaceService = useService(WorkspaceService);
  const workspaceId = workspaceService.workspace.id;
  const operations = useService(WorkspaceContentOperationService);
  const dialogs = useService(WorkspaceDialogService);

  const {
    data: statusData,
    error: statusError,
    mutate: mutateStatus,
  } = useQuery(
    {
      query: getGitSyncStatusQuery,
      variables: { workspaceId },
    },
    { suspense: false },
  );
  const {
    data: profileData,
    error: profileError,
    mutate: mutateProfile,
  } = useQuery(
    {
      query: getGitSyncProfileQuery,
      variables: { workspaceId },
    },
    { suspense: false },
  );

  const { trigger: triggerSync, isMutating: syncing } = useMutation({
    mutation: triggerGitSyncMutation,
  });
  const revalidateQuery = useMutateQueryResource();
  const mountedRef = useRef(true);
  const syncRefreshTimerRef = useRef<ReturnType<typeof setTimeout> | null>(
    null,
  );

  const [showForm, setShowForm] = useState(false);
  const [retrying, setRetrying] = useState(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (syncRefreshTimerRef.current !== null) {
        clearTimeout(syncRefreshTimerRef.current);
        syncRefreshTimerRef.current = null;
      }
    };
  }, [workspaceId]);

  const profile: GitSyncProfile | null =
    profileData?.workspace?.gitSyncProfile ?? null;
  const status = statusData?.workspace?.gitSyncStatus ?? null;
  const lastRun = status?.lastRun ?? null;
  const pendingOperations =
    statusData?.workspace?.pendingGitContentOperations ?? [];
  const pollPending = pendingOperations.some(
    (operation) => !operation.gitSyncRetryExhausted,
  );

  useEffect(() => {
    if (!pollPending) return;
    const timer = setInterval(() => {
      void mutateStatus();
      void mutateProfile();
    }, 1500);
    return () => clearInterval(timer);
  }, [pollPending, mutateStatus, mutateProfile]);

  const pendingNotice = pendingOperations.map((operation) => (
    <Stack key={operation.id}>
      <GitContentPendingNotice operation={operation} />
      <Group>
        <Button
          variant="secondary"
          onClick={() =>
            dialogs.open("workspace-content-operation", {
              resumeOperationId: operation.id,
            })
          }
        >
          {t["Continue"]()}
        </Button>
        <Button
          variant="secondary"
          disabled={retrying || !gitSyncEnabled}
          loading={retrying}
          onClick={() =>
            void (async () => {
              setRetrying(true);
              try {
                await operations.retry(operation.id);
                await mutateStatus();
              } catch {
                notify.error({
                  title:
                    t["com.myoxus.workspace-content-operation.error.retry"](),
                });
              } finally {
                setRetrying(false);
              }
            })()
          }
        >
          {t["Retry"]()}
        </Button>
      </Group>
    </Stack>
  ));

  const revalidateRuntimePanels = useCallback(() => {
    const onlyWorkspace = (vars: { workspaceId?: string } | undefined) =>
      vars?.workspaceId === workspaceId;
    return Promise.all([
      mutateStatus(),
      revalidateQuery(getGitSyncRunsQuery, onlyWorkspace),
      revalidateQuery(getGitSyncConflictsQuery, onlyWorkspace),
      revalidateQuery(getGitSyncFileConflictsQuery, onlyWorkspace),
      revalidateQuery(getGitSyncBindingsQuery, onlyWorkspace),
      revalidateQuery(getGitSyncFileBindingsQuery, onlyWorkspace),
    ]);
  }, [mutateStatus, revalidateQuery, workspaceId]);

  const handleTriggerSync = useAsyncCallback(async () => {
    try {
      await triggerSync({ workspaceId });
      if (!mountedRef.current) return;
      notify.success({
        title: t["com.myoxus.integration.git-sync.sync-triggered"](),
      });
      if (syncRefreshTimerRef.current !== null) {
        clearTimeout(syncRefreshTimerRef.current);
      }
      syncRefreshTimerRef.current = setTimeout(() => {
        syncRefreshTimerRef.current = null;
        if (!mountedRef.current) return;
        void revalidateRuntimePanels();
      }, 2000);
    } catch (err) {
      notify.error({
        error: UserFriendlyError.fromAny(err),
      });
    }
  }, [triggerSync, workspaceId, revalidateRuntimePanels, t]);

  const handleProfileCreated = useCallback(() => {
    setShowForm(false);
    void mutateProfile();
    void mutateStatus();
  }, [mutateProfile, mutateStatus]);

  const handleProfileUpdated = useCallback(
    () => Promise.all([mutateProfile(), mutateStatus()]),
    [mutateProfile, mutateStatus],
  );

  if ((profileError && !profileData) || (statusError && !statusData)) {
    return (
      <Stack>
        <GitSyncSettingHeader />
        <SettingsNotice tone="error">
          {t["com.myoxus.error.unexpected-error.title"]()}
        </SettingsNotice>
        <Group justify="flex-start">
          <Button
            variant="secondary"
            onClick={() => {
              void mutateProfile();
              void mutateStatus();
            }}
          >
            {t["Retry"]()}
          </Button>
        </Group>
      </Stack>
    );
  }

  if (!profileData || !statusData) return <Loading />;

  if (!profile && (!showForm || !gitSyncEnabled)) {
    return (
      <Stack>
        <GitSyncSettingHeader />
        {pendingNotice}
        <EmptyState
          title={
            gitSyncEnabled
              ? t["com.myoxus.integration.git-sync.no-profile"]()
              : t["com.myoxus.integration.git-sync.disabled-by-admin"]()
          }
          cta={
            gitSyncEnabled ? (
              <Button
                variant="primary"
                onClick={() => setShowForm(true)}
                data-testid="git-sync-create-profile"
                disabled={pendingOperations.length > 0}
              >
                {t["com.myoxus.integration.git-sync.create-profile"]()}
              </Button>
            ) : undefined
          }
        />
      </Stack>
    );
  }

  if (!profile && showForm && gitSyncEnabled) {
    return (
      <Stack>
        <GitSyncSettingHeader />
        {pendingNotice}
        <SettingsSection
          title={t["com.myoxus.integration.git-sync.setup-title"]()}
        >
          <ProfileForm policies={policies} onCreated={handleProfileCreated} />
        </SettingsSection>
      </Stack>
    );
  }

  return (
    <Stack>
      <GitSyncSettingHeader />
      {pendingNotice}
      {!gitSyncEnabled ? (
        <SettingsStatusText>
          {t["com.myoxus.integration.git-sync.disabled-by-admin"]()}
        </SettingsStatusText>
      ) : null}
      {profile && !profile.enabled ? (
        <Badge tone="warning">
          {t["com.myoxus.integration.git-sync.paused"]()}
        </Badge>
      ) : null}

      <SettingsSection
        title={t["com.myoxus.integration.git-sync.section.profile"]()}
        actions={
          !profile ||
          profile.triggerMode === GitSyncTriggerMode.Cron ? undefined : (
            <DeleteProfileButton
              profileId={profile.id}
              onDeleted={handleProfileUpdated}
            />
          )
        }
      >
        <SettingsDefinitionList>
          <SettingsDefinitionItem
            label={t["com.myoxus.integration.git-sync.field.repo-url"]()}
            mono
          >
            {profile?.repoUrl}
          </SettingsDefinitionItem>
          <SettingsDefinitionItem
            label={t["com.myoxus.integration.git-sync.field.branch"]()}
            mono
          >
            {profile?.branch}
          </SettingsDefinitionItem>
          <SettingsDefinitionItem
            label={t["com.myoxus.integration.git-sync.field.direction"]()}
          >
            {profile ? syncDirectionLabel(t, profile.syncDirection) : null}
          </SettingsDefinitionItem>
          <SettingsDefinitionItem
            label={t["com.myoxus.integration.git-sync.field.root-path"]()}
            mono
          >
            {profile?.rootPath}
          </SettingsDefinitionItem>
          <SettingsDefinitionItem
            label={t["com.myoxus.integration.git-sync.field.manifest-path"]()}
            mono
          >
            {profile?.manifestPath}
          </SettingsDefinitionItem>
          <SettingsDefinitionItem
            label={t["com.myoxus.integration.git-sync.field.trigger"]()}
          >
            {profile?.triggerMode === GitSyncTriggerMode.Cron ? (
              triggerModeLabel(t, profile.triggerMode)
            ) : profile ? (
              <ProfileTriggerEditor
                profile={profile}
                policies={policies}
                onSaved={handleProfileUpdated}
              />
            ) : null}
          </SettingsDefinitionItem>
          {profile?.triggerMode === GitSyncTriggerMode.Cron ? (
            <>
              <SettingsDefinitionItem
                label={t[
                  "com.myoxus.integration.git-sync.field.cron-expression"
                ]()}
                mono
              >
                {profile.cronExpression}
              </SettingsDefinitionItem>
              <SettingsDefinitionItem label={t["com.myoxus.common.timezone"]()}>
                {profile.cronTimezone}
              </SettingsDefinitionItem>
              <SettingsDefinitionItem
                label={t[
                  "com.myoxus.integration.git-sync.field.misfire-policy"
                ]()}
              >
                {profile.cronMisfirePolicy === GitSyncCronMisfirePolicy.RunOnce
                  ? t["com.myoxus.integration.git-sync.misfire.run-once"]()
                  : t["com.myoxus.integration.git-sync.misfire.skip"]()}
              </SettingsDefinitionItem>
              <SettingsDefinitionItem
                label={t["com.myoxus.integration.git-sync.field.next-run"]()}
              >
                {formatDate(t.language, profile.cronNextScheduledAt)}
              </SettingsDefinitionItem>
              {profile.cronPendingMisfireScheduledFor ? (
                <SettingsDefinitionItem
                  label={t[
                    "com.myoxus.integration.git-sync.field.pending-catch-up"
                  ]()}
                >
                  {formatDate(
                    t.language,
                    profile.cronPendingMisfireScheduledFor,
                  )}
                </SettingsDefinitionItem>
              ) : null}
            </>
          ) : null}
          {profile ? (
            profile.triggerMode === GitSyncTriggerMode.Cron ? (
              <ProfileFileHandlingReadOnlyRows
                profile={profile}
                policies={policies}
              />
            ) : (
              <ProfileFileHandlingRows
                profile={profile}
                policies={policies}
                onSaved={handleProfileUpdated}
              />
            )
          ) : null}
          <SettingsDefinitionItem
            label={t["com.myoxus.integration.git-sync.field.auth-method"]()}
          >
            {profile ? authMethodLabel(t, profile.authMethod) : null}
          </SettingsDefinitionItem>
        </SettingsDefinitionList>
        {profile?.credentialInherited ? (
          <SettingsStatusText>
            {t["com.myoxus.integration.git-sync.credential-inherited"]()}
          </SettingsStatusText>
        ) : null}
        {profile?.triggerMode === GitSyncTriggerMode.Cron ? (
          <SettingsStatusText>
            {t["com.myoxus.integration.git-sync.cron-admin-managed"]()}
          </SettingsStatusText>
        ) : null}
      </SettingsSection>

      <SettingsSection
        title={t["com.myoxus.integration.git-sync.section.status"]()}
        actions={
          <Button
            variant="primary"
            onClick={handleTriggerSync}
            disabled={syncing || !profile?.enabled || !gitSyncEnabled}
            loading={syncing}
          >
            {t["com.myoxus.integration.git-sync.trigger-sync"]()}
          </Button>
        }
      >
        {lastRun ? (
          <Stack>
            <SettingsStatusText>
              {t["com.myoxus.integration.git-sync.last-run"]()}:{" "}
              {formatDate(t.language, lastRun.startedAt)}{" "}
              <StatusBadge status={lastRun.status} />
            </SettingsStatusText>
            <RunCountersMeta run={lastRun} />
            {status?.openConflicts || status?.totalBindings ? (
              <SettingsListItemMeta>
                {status.openConflicts
                  ? `${status.openConflicts} ${t["com.myoxus.integration.git-sync.open-conflicts"]()}`
                  : ""}
                {status.openConflicts && status.totalBindings ? " | " : ""}
                {status.totalBindings
                  ? `${status.totalBindings} ${t["com.myoxus.integration.git-sync.total-bindings"]()}`
                  : ""}
              </SettingsListItemMeta>
            ) : null}
            <RunFileDiagnostics
              runId={lastRun.id}
              diagnostics={lastRun.fileDiagnostics ?? []}
            />
          </Stack>
        ) : (
          <SettingsControlEmpty>
            {t["com.myoxus.integration.git-sync.no-runs"]()}
          </SettingsControlEmpty>
        )}
      </SettingsSection>

      <Accordion multiple>
        <AccordionItem value="history">
          <AccordionControl>
            {t["com.myoxus.integration.git-sync.section.history"]()}
          </AccordionControl>
          <AccordionPanel flushHorizontal>
            <RunHistory workspaceId={workspaceId} />
          </AccordionPanel>
        </AccordionItem>
        <AccordionItem value="conflicts">
          <AccordionControl>
            {t["com.myoxus.integration.git-sync.section.conflicts"]()}
          </AccordionControl>
          <AccordionPanel flushHorizontal>
            <ConflictPanel
              workspaceId={workspaceId}
              onResolved={mutateStatus}
            />
          </AccordionPanel>
        </AccordionItem>
        <AccordionItem value="bindings">
          <AccordionControl>
            {t["com.myoxus.integration.git-sync.section.bindings"]()}
          </AccordionControl>
          <AccordionPanel flushHorizontal>
            <BindingPanel workspaceId={workspaceId} />
          </AccordionPanel>
        </AccordionItem>
      </Accordion>
    </Stack>
  );
};
