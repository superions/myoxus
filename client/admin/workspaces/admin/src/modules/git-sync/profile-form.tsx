// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  createGitSyncProfileMutation,
  getGitSyncPoliciesQuery,
  GitSyncAuthMethod,
  GitSyncCronMisfirePolicy,
  GitSyncDirection,
  GitSyncOfficeSyncMode,
  gitSyncSchedulePreviewQuery,
  GitSyncStandaloneFileMode,
  gitSyncTimezonesQuery,
  GitSyncTriggerMode,
  testGitConnectionMutation,
  updateGitSyncProfileMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Button,
  FormFieldset,
  FormRow,
  FormSelect,
  Input,
  notify,
  SettingsControlList,
  SettingsNotice,
  SettingsSectionHeading,
  SettingsToolbar,
  Stack,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useMutation } from "../../use-mutation";
import { useQuery } from "../../use-query";
import {
  GIT_SYNC_AUTH_LABELS,
  GIT_SYNC_DIRECTION_LABELS,
  GIT_SYNC_OFFICE_MODE_LABELS,
  GIT_SYNC_STANDALONE_FILE_MODE_LABELS,
  GIT_SYNC_TRIGGER_LABELS,
  INHERIT_MODE_VALUE,
} from "./git-sync-labels";
import { ProfileCredentialSection } from "./profile-credential-section";
import {
  ProfileScheduleSection,
  type SelectOption,
} from "./profile-schedule-section";
import {
  type AdminGitSyncProfile,
  type AdminScheduleOccurrence,
  type EditorLifecycle,
  type ProfileErrorField,
  serverErrorField,
  serverErrorMessage,
} from "./profile-types";

const DIRECTION_POLICY_MAP: Record<string, GitSyncDirection> = {
  bidirectional: GitSyncDirection.Bidirectional,
  myoxus_to_git: GitSyncDirection.MyoxusToGit,
  git_to_myoxus: GitSyncDirection.GitToMyoxus,
};

const AUTH_METHOD_POLICY_MAP: Record<string, GitSyncAuthMethod> = {
  https_token: GitSyncAuthMethod.HttpsToken,
  https_password: GitSyncAuthMethod.HttpsPassword,
  ssh_key: GitSyncAuthMethod.SshKey,
};

function isValidRepoUrl(value: string) {
  const trimmed = value.trim();
  if (/^git@[^:/\s]+:[^\s]+$/.test(trimmed)) return true;
  try {
    const url = new URL(trimmed);
    return (
      ["http:", "https:", "ssh:"].includes(url.protocol) &&
      url.hostname.length > 0 &&
      url.pathname !== "/"
    );
  } catch {
    return false;
  }
}

function isValidBranch(value: string) {
  return (
    value.trim().length > 0 &&
    /^[a-zA-Z0-9_\-/.]+$/.test(value.trim()) &&
    !value.trim().startsWith("-")
  );
}

/**
 * Authoring form for creating or editing a workspace Git Sync profile from the
 * Admin console, including server-inherited Office & standalone file modes.
 */
export function ProfileForm({
  workspaceId,
  profile,
  onCancel,
  onSaved,
  onDirtyChange,
  onBusyChange,
}: {
  workspaceId: string;
  profile: AdminGitSyncProfile | null;
  onCancel?: () => void;
  onSaved: () => Promise<void>;
} & EditorLifecycle) {
  const i18n = useI18n();
  const policyQuery = useQuery({ query: getGitSyncPoliciesQuery });
  const timezoneQuery = useQuery({ query: gitSyncTimezonesQuery });
  const policies = policyQuery.data?.serverConfig?.gitSync;

  // Fail closed while `getGitSyncPoliciesQuery` is loading or errored so
  // override selectors stay locked until live Admin policy confirms permission.
  const policiesReady =
    Boolean(policies) && !policyQuery.isLoading && !policyQuery.error;
  const allowFileHandlingOverride =
    policiesReady && policies?.allowWorkspaceFileHandlingOverride === true;
  const overrideLocked =
    policiesReady && policies?.allowWorkspaceFileHandlingOverride === false;
  const defaultOfficeMode =
    policies?.defaultOfficeSyncMode ??
    GitSyncOfficeSyncMode.ConvertDocumentsOnly;
  const defaultStandaloneMode =
    policies?.defaultStandaloneFileMode ??
    GitSyncStandaloneFileMode.AttachmentPages;

  const [repoUrl, setRepoUrl] = useState(profile?.repoUrl ?? "");
  const [branch, setBranch] = useState(
    profile?.branch ?? policies?.defaultBranch ?? "main",
  );
  const [rootPath, setRootPath] = useState(profile?.rootPath ?? "content/");
  const [syncDirection, setSyncDirection] = useState<GitSyncDirection>(
    profile?.syncDirection ?? GitSyncDirection.Bidirectional,
  );
  const [triggerMode, setTriggerMode] = useState<GitSyncTriggerMode>(
    profile?.triggerMode ?? GitSyncTriggerMode.Manual,
  );
  const [pollingInterval, setPollingInterval] = useState(
    String(profile?.pollingIntervalSecs ?? 300),
  );
  const [cronExpression, setCronExpression] = useState(
    profile?.cronExpression ?? "0 * * * *",
  );
  const [cronTimezone, setCronTimezone] = useState(
    profile?.cronTimezone ?? "UTC",
  );
  const [cronMisfirePolicy, setCronMisfirePolicy] =
    useState<GitSyncCronMisfirePolicy>(
      profile?.cronMisfirePolicy ?? GitSyncCronMisfirePolicy.Skip,
    );
  const [officeSyncMode, setOfficeSyncMode] = useState<string>(
    profile?.officeSyncMode ?? INHERIT_MODE_VALUE,
  );
  const [standaloneFileMode, setStandaloneFileMode] = useState<string>(
    profile?.standaloneFileMode ?? INHERIT_MODE_VALUE,
  );
  const [authMethod, setAuthMethod] = useState<GitSyncAuthMethod>(
    profile?.authMethod ?? GitSyncAuthMethod.HttpsToken,
  );
  const [token, setToken] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [sshPrivateKey, setSshPrivateKey] = useState("");
  const [enabled, setEnabled] = useState(profile?.enabled ?? true);
  const [submitted, setSubmitted] = useState(false);
  const [saveErrorField, setSaveErrorField] =
    useState<ProfileErrorField | null>(null);
  const [saveErrorMessage, setSaveErrorMessage] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState(false);

  const snapshot = JSON.stringify([
    repoUrl,
    branch,
    rootPath,
    syncDirection,
    triggerMode,
    pollingInterval,
    cronExpression,
    cronTimezone,
    cronMisfirePolicy,
    officeSyncMode,
    standaloneFileMode,
    authMethod,
    token,
    username,
    password,
    sshPrivateKey,
    enabled,
  ]);
  const baseline = useRef(snapshot);
  const dirty = baseline.current !== snapshot;

  useEffect(() => {
    onDirtyChange?.(dirty);
  }, [dirty, onDirtyChange]);

  useEffect(() => {
    if (!overrideLocked) return;
    const storedOffice = profile?.officeSyncMode ?? INHERIT_MODE_VALUE;
    const storedStandalone = profile?.standaloneFileMode ?? INHERIT_MODE_VALUE;
    setOfficeSyncMode((current) =>
      current === INHERIT_MODE_VALUE || current === storedOffice
        ? current
        : storedOffice,
    );
    setStandaloneFileMode((current) =>
      current === INHERIT_MODE_VALUE || current === storedStandalone
        ? current
        : storedStandalone,
    );
  }, [overrideLocked, profile?.officeSyncMode, profile?.standaloneFileMode]);

  const previewEnabled =
    triggerMode === GitSyncTriggerMode.Cron &&
    cronExpression.trim().length > 0 &&
    cronTimezone.trim().length > 0;
  const previewQuery = useQuery(
    previewEnabled
      ? {
          query: gitSyncSchedulePreviewQuery,
          variables: {
            cron: cronExpression.trim(),
            cronTimezone,
            count: 5,
          },
        }
      : undefined,
  );
  const occurrences: readonly AdminScheduleOccurrence[] | undefined =
    previewQuery.data?.gitSyncSchedulePreview;
  const scheduleIsValid =
    triggerMode !== GitSyncTriggerMode.Cron || occurrences?.length === 5;
  const pollingSeconds = Number(pollingInterval);
  const pollingIsValid =
    triggerMode !== GitSyncTriggerMode.Polling ||
    (Number.isInteger(pollingSeconds) && pollingSeconds > 0);
  const credentialsAreValid =
    profile !== null ||
    (authMethod === GitSyncAuthMethod.HttpsToken
      ? token.trim().length > 0
      : authMethod === GitSyncAuthMethod.HttpsPassword
        ? username.trim().length > 0 && password.length > 0
        : sshPrivateKey.trim().length > 0);
  const formIsValid =
    isValidRepoUrl(repoUrl) &&
    isValidBranch(branch) &&
    rootPath.trim().length > 0 &&
    pollingIsValid &&
    scheduleIsValid &&
    credentialsAreValid;

  const { trigger: createProfile, isMutating: isCreating } = useMutation({
    mutation: createGitSyncProfileMutation,
  });
  const { trigger: updateProfile, isMutating: isUpdating } = useMutation({
    mutation: updateGitSyncProfileMutation,
  });
  const { trigger: testConnection, isMutating: isTesting } = useMutation({
    mutation: testGitConnectionMutation,
  });
  const isSaving = isCreating || isUpdating;
  const busy = isSaving || isTesting || actionBusy;

  useEffect(() => {
    onBusyChange?.(busy);
  }, [busy, onBusyChange]);

  const previewErrorField = serverErrorField(previewQuery.error);
  const previewErrorMessage = serverErrorMessage(
    previewQuery.error,
    i18n.t("admin.git-sync.recovery.title"),
  );

  const triggerOptions = useMemo(() => {
    const available: SelectOption<GitSyncTriggerMode>[] = Object.values(
      GitSyncTriggerMode,
    )
      .filter((value) => {
        if (
          value === GitSyncTriggerMode.Polling ||
          value === GitSyncTriggerMode.Cron ||
          value === GitSyncTriggerMode.HistoryCapture
        ) {
          if (policies?.autoSyncAllowed === false) return false;
        }
        if (value === GitSyncTriggerMode.Webhook) {
          return policies?.webhookAllowed !== false;
        }
        return !(
          value === GitSyncTriggerMode.HistoryCapture &&
          syncDirection === GitSyncDirection.GitToMyoxus
        );
      })
      .map((value) => ({
        value,
        label: i18n.t(GIT_SYNC_TRIGGER_LABELS[value]),
      }));
    if (
      profile &&
      !available.some((option) => option.value === profile.triggerMode)
    ) {
      available.unshift({
        value: profile.triggerMode,
        label: i18n.t(GIT_SYNC_TRIGGER_LABELS[profile.triggerMode]),
        disabled: true,
      });
    }
    return available;
  }, [
    i18n,
    policies?.autoSyncAllowed,
    policies?.webhookAllowed,
    profile,
    syncDirection,
  ]);
  const directionOptions = useMemo(() => {
    const allowedValues = (policies?.allowedDirections ?? [])
      .map((entry) => DIRECTION_POLICY_MAP[entry])
      .filter((entry): entry is GitSyncDirection => Boolean(entry));
    const available: SelectOption<GitSyncDirection>[] = (
      allowedValues.length > 0
        ? Object.values(GitSyncDirection).filter((value) =>
            allowedValues.includes(value),
          )
        : Object.values(GitSyncDirection)
    ).map((value) => ({
      value,
      label: i18n.t(GIT_SYNC_DIRECTION_LABELS[value]),
    }));
    if (
      profile &&
      !available.some((option) => option.value === profile.syncDirection)
    ) {
      available.unshift({
        value: profile.syncDirection,
        label: i18n.t(GIT_SYNC_DIRECTION_LABELS[profile.syncDirection]),
        disabled: true,
      });
    }
    return available;
  }, [i18n, policies?.allowedDirections, profile]);
  const authOptions = useMemo(() => {
    const allowedValues = (policies?.allowedAuthMethods ?? [])
      .map((entry) => AUTH_METHOD_POLICY_MAP[entry])
      .filter((entry): entry is GitSyncAuthMethod => Boolean(entry));
    const available: SelectOption<GitSyncAuthMethod>[] = (
      allowedValues.length > 0
        ? Object.values(GitSyncAuthMethod).filter((value) =>
            allowedValues.includes(value),
          )
        : Object.values(GitSyncAuthMethod)
    ).map((value) => ({
      value,
      label: i18n.t(GIT_SYNC_AUTH_LABELS[value]),
    }));
    if (
      profile &&
      !available.some((option) => option.value === profile.authMethod)
    ) {
      available.unshift({
        value: profile.authMethod,
        label: i18n.t(GIT_SYNC_AUTH_LABELS[profile.authMethod]),
        disabled: true,
      });
    }
    return available;
  }, [i18n, policies?.allowedAuthMethods, profile]);

  useEffect(() => {
    if (profile) return;
    const nextBranch =
      !dirty && policies?.defaultBranch && branch === "main"
        ? policies.defaultBranch
        : branch;
    const nextDirection = directionOptions.some(
      (option) => option.value === syncDirection,
    )
      ? syncDirection
      : (directionOptions[0]?.value ?? GitSyncDirection.Bidirectional);
    const nextAuth = authOptions.some((option) => option.value === authMethod)
      ? authMethod
      : (authOptions[0]?.value ?? GitSyncAuthMethod.HttpsToken);
    const nextTrigger = triggerOptions.some(
      (option) => option.value === triggerMode,
    )
      ? triggerMode
      : (triggerOptions[0]?.value ?? GitSyncTriggerMode.Manual);
    if (
      nextBranch === branch &&
      nextDirection === syncDirection &&
      nextAuth === authMethod &&
      nextTrigger === triggerMode
    ) {
      return;
    }
    if (!dirty) {
      baseline.current = JSON.stringify([
        repoUrl,
        nextBranch,
        rootPath,
        nextDirection,
        nextTrigger,
        pollingInterval,
        cronExpression,
        cronTimezone,
        cronMisfirePolicy,
        officeSyncMode,
        standaloneFileMode,
        nextAuth,
        token,
        username,
        password,
        sshPrivateKey,
        enabled,
      ]);
    }
    if (nextBranch !== branch) setBranch(nextBranch);
    if (nextDirection !== syncDirection) setSyncDirection(nextDirection);
    if (nextAuth !== authMethod) setAuthMethod(nextAuth);
    if (nextTrigger !== triggerMode) setTriggerMode(nextTrigger);
  }, [
    authMethod,
    authOptions,
    branch,
    cronExpression,
    cronMisfirePolicy,
    cronTimezone,
    directionOptions,
    dirty,
    enabled,
    officeSyncMode,
    password,
    policies?.defaultBranch,
    pollingInterval,
    profile,
    repoUrl,
    rootPath,
    sshPrivateKey,
    standaloneFileMode,
    syncDirection,
    token,
    triggerMode,
    triggerOptions,
    username,
  ]);
  const timezoneOptions = useMemo(
    () =>
      (timezoneQuery.data?.gitSyncTimezones ?? []).map((value) => ({
        value,
        label: value,
      })),
    [timezoneQuery.data?.gitSyncTimezones],
  );
  const officeModeOptions = useMemo(
    () => [
      {
        value: INHERIT_MODE_VALUE,
        label: i18n.t(
          "com.myoxus.settings.workspace.documents.history.mode.inherit",
          {
            value: i18n.t(GIT_SYNC_OFFICE_MODE_LABELS[defaultOfficeMode]),
          },
        ),
      },
      ...Object.values(GitSyncOfficeSyncMode).map((value) => ({
        value,
        label: i18n.t(GIT_SYNC_OFFICE_MODE_LABELS[value]),
        disabled: !allowFileHandlingOverride,
      })),
    ],
    [allowFileHandlingOverride, defaultOfficeMode, i18n],
  );
  const standaloneModeOptions = useMemo(
    () => [
      {
        value: INHERIT_MODE_VALUE,
        label: i18n.t(
          "com.myoxus.settings.workspace.documents.history.mode.inherit",
          {
            value: i18n.t(
              GIT_SYNC_STANDALONE_FILE_MODE_LABELS[defaultStandaloneMode],
            ),
          },
        ),
      },
      ...Object.values(GitSyncStandaloneFileMode).map((value) => ({
        value,
        label: i18n.t(GIT_SYNC_STANDALONE_FILE_MODE_LABELS[value]),
        disabled: !allowFileHandlingOverride,
      })),
    ],
    [allowFileHandlingOverride, defaultStandaloneMode, i18n],
  );

  const hasFileHandlingOverride =
    officeSyncMode !== INHERIT_MODE_VALUE ||
    standaloneFileMode !== INHERIT_MODE_VALUE;

  const credentialInput = useCallback(() => {
    if (authMethod === GitSyncAuthMethod.HttpsToken) {
      return { token: token.trim() };
    }
    if (authMethod === GitSyncAuthMethod.HttpsPassword) {
      return { username: username.trim(), password };
    }
    return { sshPrivateKey: sshPrivateKey.trim() };
  }, [authMethod, password, sshPrivateKey, token, username]);

  async function testRemote() {
    if (busy) return;
    setActionBusy(true);
    try {
      const result = await testConnection({
        repoUrl: repoUrl.trim(),
        branch: branch.trim(),
        authMethod,
        ...credentialInput(),
      });
      if (!result.testGitConnection) throw new Error("connection rejected");
      notify.success({
        title: i18n.t("com.myoxus.integration.git-sync.connection-success"),
      });
    } catch {
      notify.error({
        title: i18n.t("com.myoxus.integration.git-sync.connection-failed"),
      });
    } finally {
      setActionBusy(false);
    }
  }

  async function save() {
    if (busy) return;
    setSubmitted(true);
    setSaveErrorField(null);
    setSaveErrorMessage(null);
    if (!formIsValid) return;
    setActionBusy(true);
    const schedule = {
      pollingIntervalSecs:
        triggerMode === GitSyncTriggerMode.Polling ? pollingSeconds : null,
      cronExpression:
        triggerMode === GitSyncTriggerMode.Cron ? cronExpression.trim() : null,
      cronTimezone:
        triggerMode === GitSyncTriggerMode.Cron ? cronTimezone : null,
      cronMisfirePolicy:
        triggerMode === GitSyncTriggerMode.Cron ? cronMisfirePolicy : null,
    };
    const nextOfficeOverride =
      officeSyncMode === INHERIT_MODE_VALUE
        ? null
        : (officeSyncMode as GitSyncOfficeSyncMode);
    const nextStandaloneOverride =
      standaloneFileMode === INHERIT_MODE_VALUE
        ? null
        : (standaloneFileMode as GitSyncStandaloneFileMode);
    try {
      if (profile) {
        // Patch-only semantics: omit unchanged override fields, and still allow
        // explicit reset-to-inherit (`null`) even while Admin overrides are locked.
        const officeChanged =
          nextOfficeOverride !== (profile.officeSyncMode ?? null) &&
          (allowFileHandlingOverride || nextOfficeOverride === null);
        const standaloneChanged =
          nextStandaloneOverride !== (profile.standaloneFileMode ?? null) &&
          (allowFileHandlingOverride || nextStandaloneOverride === null);
        await updateProfile({
          profileId: profile.id,
          input: {
            repoUrl: repoUrl.trim(),
            branch: branch.trim(),
            rootPath: rootPath.trim(),
            syncDirection,
            triggerMode,
            enabled,
            ...schedule,
            ...(officeChanged ? { officeSyncMode: nextOfficeOverride } : {}),
            ...(standaloneChanged
              ? { standaloneFileMode: nextStandaloneOverride }
              : {}),
          },
        });
      } else {
        await createProfile({
          workspaceId,
          input: {
            repoUrl: repoUrl.trim(),
            branch: branch.trim(),
            rootPath: rootPath.trim(),
            syncDirection,
            triggerMode,
            authMethod,
            officeSyncMode: allowFileHandlingOverride
              ? nextOfficeOverride
              : null,
            standaloneFileMode: allowFileHandlingOverride
              ? nextStandaloneOverride
              : null,
            ...credentialInput(),
            ...schedule,
          },
        });
      }
      await onSaved();
      baseline.current = snapshot;
      setSubmitted(false);
      onDirtyChange?.(false);
      notify.success({
        title: profile
          ? i18n.t("com.myoxus.integration.git-sync.profile-updated")
          : i18n.t("com.myoxus.integration.git-sync.profile-created"),
      });
    } catch (error) {
      setSaveErrorField(serverErrorField(error));
      setSaveErrorMessage(
        serverErrorMessage(error, i18n.t("admin.git-sync.recovery.title")),
      );
      notify.error({
        title: i18n.t("admin.git-sync.recovery.title"),
      });
    } finally {
      setActionBusy(false);
    }
  }

  return (
    <Stack>
      <SettingsSectionHeading level={3}>
        {profile
          ? i18n.t("admin.actions.edit")
          : i18n.t("com.myoxus.integration.git-sync.setup-title")}
      </SettingsSectionHeading>
      {saveErrorMessage && !saveErrorField ? (
        <SettingsNotice tone="error">{saveErrorMessage}</SettingsNotice>
      ) : null}
      <FormFieldset disabled={busy} variant="unstyled">
        <SettingsControlList>
          <FormRow
            label={i18n.t("com.myoxus.integration.git-sync.field.repo-url")}
            labelFor="git-sync-profile-repo-url"
            error={
              submitted && !isValidRepoUrl(repoUrl)
                ? i18n.t("com.myoxus.integration.git-sync.error.invalid-url")
                : undefined
            }
          >
            <Input
              id="git-sync-profile-repo-url"
              block
              value={repoUrl}
              onChange={setRepoUrl}
              placeholder="https://git.example.test/team/workspace.git"
            />
          </FormRow>
          <FormRow
            label={i18n.t("com.myoxus.integration.git-sync.field.branch")}
            labelFor="git-sync-profile-branch"
            error={
              submitted && !isValidBranch(branch)
                ? i18n.t("com.myoxus.integration.git-sync.error.invalid-branch")
                : undefined
            }
          >
            <Input
              id="git-sync-profile-branch"
              block
              value={branch}
              onChange={setBranch}
            />
          </FormRow>
          <FormRow
            label={i18n.t("com.myoxus.integration.git-sync.field.root-path")}
            labelFor="git-sync-profile-root"
          >
            <Input
              id="git-sync-profile-root"
              block
              value={rootPath}
              onChange={setRootPath}
            />
          </FormRow>
          <FormSelect
            label={i18n.t("com.myoxus.integration.git-sync.field.direction")}
            value={syncDirection}
            data={directionOptions}
            onChange={(value) => {
              const direction = value as GitSyncDirection;
              setSyncDirection(direction);
              if (
                direction === GitSyncDirection.GitToMyoxus &&
                triggerMode === GitSyncTriggerMode.HistoryCapture
              ) {
                setTriggerMode(GitSyncTriggerMode.Manual);
              }
            }}
          />
          <ProfileScheduleSection
            triggerMode={triggerMode}
            triggerOptions={triggerOptions}
            onTriggerModeChange={setTriggerMode}
            pollingInterval={pollingInterval}
            onPollingIntervalChange={setPollingInterval}
            pollingIsValid={pollingIsValid}
            cronExpression={cronExpression}
            onCronExpressionChange={setCronExpression}
            cronTimezone={cronTimezone}
            onCronTimezoneChange={setCronTimezone}
            cronMisfirePolicy={cronMisfirePolicy}
            onCronMisfirePolicyChange={setCronMisfirePolicy}
            timezoneOptions={timezoneOptions}
            timezoneDisabled={
              timezoneQuery.isLoading || Boolean(timezoneQuery.error)
            }
            previewLoading={previewQuery.isLoading}
            previewError={previewQuery.error}
            previewErrorField={previewErrorField}
            previewErrorMessage={previewErrorMessage}
            occurrences={occurrences}
            submitted={submitted}
            saveErrorField={saveErrorField}
            saveErrorMessage={saveErrorMessage}
          />
          {policyQuery.error ? (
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
          <FormSelect
            label={i18n.t(
              "com.myoxus.integration.git-sync.field.office-sync-mode",
            )}
            value={officeSyncMode}
            data={officeModeOptions}
            disabled={!allowFileHandlingOverride}
            onChange={setOfficeSyncMode}
          />
          <FormSelect
            label={i18n.t(
              "com.myoxus.integration.git-sync.field.standalone-file-mode",
            )}
            value={standaloneFileMode}
            data={standaloneModeOptions}
            disabled={!allowFileHandlingOverride}
            onChange={setStandaloneFileMode}
          />
          {hasFileHandlingOverride ? (
            <SettingsToolbar justify="flex-start">
              <Button
                type="button"
                variant="secondary"
                data-testid="admin-profile-file-handling-reset"
                onClick={() => {
                  setOfficeSyncMode(INHERIT_MODE_VALUE);
                  setStandaloneFileMode(INHERIT_MODE_VALUE);
                }}
              >
                {i18n.t(
                  "com.myoxus.settings.workspace.documents.history.action.server-default",
                )}
              </Button>
            </SettingsToolbar>
          ) : null}
          <ProfileCredentialSection
            isEditing={Boolean(profile)}
            enabled={enabled}
            onEnabledChange={setEnabled}
            authMethod={authMethod}
            authOptions={authOptions}
            onAuthMethodChange={setAuthMethod}
            token={token}
            onTokenChange={setToken}
            username={username}
            onUsernameChange={setUsername}
            password={password}
            onPasswordChange={setPassword}
            sshPrivateKey={sshPrivateKey}
            onSshPrivateKeyChange={setSshPrivateKey}
          />
          <SettingsToolbar justify="flex-end">
            {onCancel ? (
              <Button
                type="button"
                variant="ghost"
                onClick={onCancel}
                disabled={isSaving || isTesting}
              >
                {i18n.t(
                  dirty
                    ? "admin.common.discard-changes"
                    : "admin.actions.cancel",
                )}
              </Button>
            ) : null}
            {!profile ? (
              <Button
                type="button"
                variant="secondary"
                onClick={() => void testRemote()}
                loading={isTesting}
                disabled={
                  !isValidRepoUrl(repoUrl) || !credentialsAreValid || isSaving
                }
              >
                {i18n.t("com.myoxus.integration.git-sync.test-connection")}
              </Button>
            ) : null}
            <Button
              type="button"
              variant="primary"
              onClick={() => void save()}
              loading={isSaving}
              disabled={
                isSaving ||
                (triggerMode === GitSyncTriggerMode.Cron &&
                  (previewQuery.isLoading || !scheduleIsValid))
              }
            >
              {profile
                ? i18n.t("admin.actions.save")
                : i18n.t("com.myoxus.integration.git-sync.create-profile")}
            </Button>
          </SettingsToolbar>
        </SettingsControlList>
      </FormFieldset>
    </Stack>
  );
}
