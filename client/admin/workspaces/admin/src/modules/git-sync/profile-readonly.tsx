// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  getGitSyncPoliciesQuery,
  getGitSyncStatusQuery,
  GitSyncAuthMethod,
  GitSyncOfficeSyncMode,
  GitSyncStandaloneFileMode,
  GitSyncTriggerMode,
  triggerGitSyncMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  Button,
  Group,
  notify,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsNotice,
  SettingsSectionHeading,
  SettingsToolbar,
  Stack,
} from "@myoxus/ui-facade";
import { useEffect, useState } from "react";

import { useMutation } from "../../use-mutation";
import { useQuery } from "../../use-query";
import {
  GIT_SYNC_AUTH_LABELS,
  GIT_SYNC_DIRECTION_LABELS,
  GIT_SYNC_MISFIRE_LABELS,
  GIT_SYNC_OFFICE_MODE_LABELS,
  GIT_SYNC_RUN_SOURCE_LABELS,
  GIT_SYNC_STANDALONE_FILE_MODE_LABELS,
  GIT_SYNC_TRIGGER_LABELS,
} from "./git-sync-labels";
import {
  type AdminGitSyncProfile,
  type EditorLifecycle,
  profileDate,
} from "./profile-types";
import { TokenRotationEditor } from "./token-rotation-editor";

/**
 * Read-only summary of one workspace's Git Sync profile, displaying server-
 * resolved effective file-handling modes with inheritance badges.
 */
export function ProfileReadOnly({
  profile,
  workspaceId,
  onEdit,
  onChanged,
  onDirtyChange,
  onBusyChange,
}: {
  profile: AdminGitSyncProfile;
  workspaceId: string;
  onEdit: () => void;
  onChanged: () => Promise<void>;
} & EditorLifecycle) {
  const i18n = useI18n();
  const statusQuery = useQuery({
    query: getGitSyncStatusQuery,
    variables: { workspaceId },
  });
  const policyQuery = useQuery({ query: getGitSyncPoliciesQuery });
  const { trigger: triggerSync, isMutating } = useMutation({
    mutation: triggerGitSyncMutation,
  });
  const lastRun = statusQuery.data?.workspace?.gitSyncStatus?.lastRun;
  const policies = policyQuery.data?.serverConfig?.gitSync;
  const policiesReady =
    Boolean(policies) && !policyQuery.isLoading && !policyQuery.error;
  const allowOverride =
    policiesReady && policies?.allowWorkspaceFileHandlingOverride === true;
  const overrideLocked =
    policiesReady && policies?.allowWorkspaceFileHandlingOverride === false;
  const effectiveOfficeMode =
    profile.effectiveOfficeSyncMode ??
    policies?.defaultOfficeSyncMode ??
    GitSyncOfficeSyncMode.ConvertDocumentsOnly;
  const effectiveStandaloneMode =
    profile.effectiveStandaloneFileMode ??
    policies?.defaultStandaloneFileMode ??
    GitSyncStandaloneFileMode.AttachmentPages;

  const [rotationBusy, setRotationBusy] = useState(false);
  const [syncBusy, setSyncBusy] = useState(false);

  useEffect(() => {
    onBusyChange?.(isMutating || rotationBusy || syncBusy);
  }, [isMutating, rotationBusy, syncBusy, onBusyChange]);
  useEffect(() => {
    if (profile.authMethod !== GitSyncAuthMethod.HttpsToken) {
      onDirtyChange?.(false);
    }
  }, [profile.authMethod, onDirtyChange]);

  const notScheduled = i18n.t("com.myoxus.integration.git-sync.not-scheduled");

  async function runTestSync() {
    if (syncBusy || rotationBusy) return;
    setSyncBusy(true);
    try {
      await triggerSync({ workspaceId });
      notify.success({
        title: i18n.t("com.myoxus.integration.git-sync.sync-triggered"),
      });
      await statusQuery.mutate();
    } catch {
      notify.error({
        title: i18n.t("admin.git-sync.recovery.title"),
      });
    } finally {
      setSyncBusy(false);
    }
  }

  return (
    <Stack>
      <Group justify="space-between">
        <SettingsSectionHeading level={3}>
          {i18n.t("com.myoxus.integration.git-sync.section.profile")}
        </SettingsSectionHeading>
        <SettingsToolbar>
          <Button
            type="button"
            variant="secondary"
            onClick={() => void runTestSync()}
            loading={isMutating}
            disabled={syncBusy || rotationBusy}
          >
            {i18n.t("com.myoxus.integration.git-sync.test-sync")}
          </Button>
          <Button
            type="button"
            variant="primary"
            onClick={onEdit}
            disabled={isMutating || rotationBusy || syncBusy}
          >
            {i18n.t("admin.actions.edit")}
          </Button>
        </SettingsToolbar>
      </Group>
      {policyQuery.error || statusQuery.error ? (
        <SettingsNotice tone="error">
          {i18n.t("admin.git-sync.recovery.description")}
        </SettingsNotice>
      ) : null}
      {overrideLocked ? (
        <SettingsNotice
          tone="info"
          data-testid="admin-profile-file-handling-locked"
        >
          {i18n.t(
            "com.myoxus.integration.git-sync.file-handling.locked-notice",
          )}
        </SettingsNotice>
      ) : null}
      <SettingsDefinitionList>
        <SettingsDefinitionItem
          label={i18n.t("com.myoxus.integration.git-sync.field.repo-url")}
          mono
        >
          {profile.repoUrl}
        </SettingsDefinitionItem>
        <SettingsDefinitionItem
          label={i18n.t("com.myoxus.integration.git-sync.field.branch")}
          mono
        >
          {profile.branch}
        </SettingsDefinitionItem>
        <SettingsDefinitionItem
          label={i18n.t("com.myoxus.integration.git-sync.field.root-path")}
          mono
        >
          {profile.rootPath}
        </SettingsDefinitionItem>
        <SettingsDefinitionItem
          label={i18n.t("com.myoxus.integration.git-sync.field.direction")}
        >
          {i18n.t(GIT_SYNC_DIRECTION_LABELS[profile.syncDirection])}
        </SettingsDefinitionItem>
        <SettingsDefinitionItem
          label={i18n.t("com.myoxus.integration.git-sync.field.trigger")}
        >
          {i18n.t(GIT_SYNC_TRIGGER_LABELS[profile.triggerMode])}
        </SettingsDefinitionItem>
        {profile.triggerMode === GitSyncTriggerMode.Polling ? (
          <SettingsDefinitionItem
            label={i18n.t("com.myoxus.integration.git-sync.trigger.polling")}
          >
            {profile.pollingIntervalSecs != null
              ? `${profile.pollingIntervalSecs} s`
              : notScheduled}
          </SettingsDefinitionItem>
        ) : null}
        {profile.triggerMode === GitSyncTriggerMode.Cron ? (
          <>
            <SettingsDefinitionItem
              label={i18n.t(
                "com.myoxus.integration.git-sync.field.cron-expression",
              )}
              mono
            >
              {profile.cronExpression}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("com.myoxus.common.timezone")}
            >
              {profile.cronTimezone}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t(
                "com.myoxus.integration.git-sync.field.misfire-policy",
              )}
            >
              {profile.cronMisfirePolicy
                ? i18n.t(GIT_SYNC_MISFIRE_LABELS[profile.cronMisfirePolicy])
                : notScheduled}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("com.myoxus.integration.git-sync.field.next-run")}
            >
              {profileDate(
                i18n.language,
                profile.cronNextScheduledAt,
                notScheduled,
              )}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t(
                "com.myoxus.integration.git-sync.field.pending-catch-up",
              )}
            >
              {profileDate(
                i18n.language,
                profile.cronPendingMisfireScheduledFor,
                notScheduled,
              )}
            </SettingsDefinitionItem>
          </>
        ) : null}
        <SettingsDefinitionItem
          label={i18n.t(
            "com.myoxus.integration.git-sync.field.office-sync-mode",
          )}
        >
          <Group gap="xs" align="center">
            <span>
              {i18n.t(GIT_SYNC_OFFICE_MODE_LABELS[effectiveOfficeMode])}
            </span>
            <Badge
              tone={
                allowOverride && profile.officeSyncMode != null
                  ? "info"
                  : "neutral"
              }
            >
              {allowOverride && profile.officeSyncMode != null
                ? i18n.t(
                    "com.myoxus.integration.git-sync.file-handling.overridden",
                  )
                : i18n.t(
                    "com.myoxus.integration.git-sync.file-handling.inherited",
                  )}
            </Badge>
          </Group>
        </SettingsDefinitionItem>
        <SettingsDefinitionItem
          label={i18n.t(
            "com.myoxus.integration.git-sync.field.standalone-file-mode",
          )}
        >
          <Group gap="xs" align="center">
            <span>
              {i18n.t(
                GIT_SYNC_STANDALONE_FILE_MODE_LABELS[effectiveStandaloneMode],
              )}
            </span>
            <Badge
              tone={
                allowOverride && profile.standaloneFileMode != null
                  ? "info"
                  : "neutral"
              }
            >
              {allowOverride && profile.standaloneFileMode != null
                ? i18n.t(
                    "com.myoxus.integration.git-sync.file-handling.overridden",
                  )
                : i18n.t(
                    "com.myoxus.integration.git-sync.file-handling.inherited",
                  )}
            </Badge>
          </Group>
        </SettingsDefinitionItem>
        <SettingsDefinitionItem
          label={i18n.t("com.myoxus.integration.git-sync.field.auth-method")}
        >
          {i18n.t(GIT_SYNC_AUTH_LABELS[profile.authMethod])}
        </SettingsDefinitionItem>
        <SettingsDefinitionItem
          label={i18n.t("com.myoxus.integration.git-sync.last-run")}
        >
          {profileDate(
            i18n.language,
            lastRun?.scheduledFor ?? lastRun?.startedAt,
            notScheduled,
          )}
          {lastRun?.triggerSource
            ? ` · ${i18n.t(GIT_SYNC_RUN_SOURCE_LABELS[lastRun.triggerSource])}`
            : ""}
        </SettingsDefinitionItem>
      </SettingsDefinitionList>
      {profile.authMethod === GitSyncAuthMethod.HttpsToken ? (
        <TokenRotationEditor
          profileId={profile.id}
          onChanged={onChanged}
          onDirtyChange={onDirtyChange}
          onBusyChange={setRotationBusy}
        />
      ) : null}
    </Stack>
  );
}
