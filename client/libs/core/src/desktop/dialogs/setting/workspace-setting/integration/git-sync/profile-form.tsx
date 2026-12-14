// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import {
  createGitSyncProfileMutation,
  getGitSyncPoliciesQuery,
  GitSyncAuthMethod,
  GitSyncDirection,
  GitSyncOfficeSyncMode,
  GitSyncStandaloneFileMode,
  GitSyncTriggerMode,
  testGitConnectionMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useService } from "@myoxus/infra";
import { useCallback, useEffect, useMemo, useState } from "react";

import {
  Button,
  FormRow,
  FormSelect,
  Group,
  Input,
  MyoxusTextarea,
  notify,
  SettingsNotice,
  SettingsStatusText,
  Stack,
} from "../../../primitives";
import {
  buildOfficeModeOptions,
  buildStandaloneModeOptions,
} from "./file-handling-rows";
import { type GitSyncPolicies, INHERIT_MODE_VALUE } from "./types";
import { isValidGitSyncBranch, isValidGitSyncRepoUrl } from "./validation";

const ALL_DIRECTIONS = [
  {
    value: GitSyncDirection.Bidirectional,
    label: "com.myoxus.integration.git-sync.direction.bidirectional",
  },
  {
    value: GitSyncDirection.MyoxusToGit,
    label: "com.myoxus.integration.git-sync.direction.push",
  },
  {
    value: GitSyncDirection.GitToMyoxus,
    label: "com.myoxus.integration.git-sync.direction.pull",
  },
] as const;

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

const ALL_AUTH_METHODS = [
  {
    value: GitSyncAuthMethod.HttpsToken,
    label: "com.myoxus.integration.git-sync.auth.token",
  },
  {
    value: GitSyncAuthMethod.HttpsPassword,
    label: "com.myoxus.integration.git-sync.auth.https-password",
  },
  {
    value: GitSyncAuthMethod.SshKey,
    label: "com.myoxus.integration.git-sync.auth.ssh-key",
  },
] as const;

/**
 * Create form for binding a workspace to a remote Git repository, including
 * server-inherited Office and standalone file-handling selectors.
 */
export function ProfileForm({
  policies: policiesProp,
  onCreated,
}: {
  policies?: GitSyncPolicies;
  onCreated: () => void;
}) {
  const t = useI18n();
  const workspaceService = useService(WorkspaceService);
  const workspaceId = workspaceService.workspace.id;
  const directionLabels: Record<GitSyncDirection, string> = {
    [GitSyncDirection.Bidirectional]:
      t["com.myoxus.integration.git-sync.direction.bidirectional"](),
    [GitSyncDirection.MyoxusToGit]:
      t["com.myoxus.integration.git-sync.direction.push"](),
    [GitSyncDirection.GitToMyoxus]:
      t["com.myoxus.integration.git-sync.direction.pull"](),
  };
  const authLabels: Record<GitSyncAuthMethod, string> = {
    [GitSyncAuthMethod.HttpsToken]:
      t["com.myoxus.integration.git-sync.auth.token"](),
    [GitSyncAuthMethod.HttpsPassword]:
      t["com.myoxus.integration.git-sync.auth.https-password"](),
    [GitSyncAuthMethod.SshKey]:
      t["com.myoxus.integration.git-sync.auth.ssh-key"](),
  };

  const { data: policiesData } = useQuery(
    policiesProp !== undefined ? undefined : { query: getGitSyncPoliciesQuery },
    { suspense: false },
  );
  const policies = policiesProp ?? policiesData?.serverConfig?.gitSync;

  const directionOptions = useMemo(() => {
    const allowedValues = (policies?.allowedDirections ?? [])
      .map((d: string) => DIRECTION_POLICY_MAP[d])
      .filter((d): d is GitSyncDirection => Boolean(d));
    return allowedValues.length > 0
      ? ALL_DIRECTIONS.filter((d) => allowedValues.includes(d.value))
      : ALL_DIRECTIONS;
  }, [policies?.allowedDirections]);

  const authOptions = useMemo(() => {
    const allowedValues = (policies?.allowedAuthMethods ?? [])
      .map((a: string) => AUTH_METHOD_POLICY_MAP[a])
      .filter((a): a is GitSyncAuthMethod => Boolean(a));
    return allowedValues.length > 0
      ? ALL_AUTH_METHODS.filter((a) => allowedValues.includes(a.value))
      : ALL_AUTH_METHODS;
  }, [policies?.allowedAuthMethods]);

  const defaultBranch = policies?.defaultBranch ?? "main";
  const canUseAutomaticTriggers = policies?.autoSyncAllowed !== false;
  const canUseWebhook = policies?.webhookAllowed !== false;
  const defaultOfficeMode =
    policies?.defaultOfficeSyncMode ??
    GitSyncOfficeSyncMode.ConvertDocumentsOnly;
  const defaultStandaloneMode =
    policies?.defaultStandaloneFileMode ??
    GitSyncStandaloneFileMode.AttachmentPages;
  const allowFileHandlingOverride =
    policies?.allowWorkspaceFileHandlingOverride === true;
  const overrideLocked = policies?.allowWorkspaceFileHandlingOverride === false;

  const [repoUrl, setRepoUrl] = useState("");
  const [branch, setBranch] = useState(defaultBranch);
  const [branchTouched, setBranchTouched] = useState(false);
  const [rootPath, setRootPath] = useState("content/");
  const [syncDirection, setSyncDirection] = useState<GitSyncDirection>(
    directionOptions[0]?.value ?? GitSyncDirection.Bidirectional,
  );
  const [triggerMode, setTriggerMode] = useState<GitSyncTriggerMode>(
    GitSyncTriggerMode.Manual,
  );
  const [pollingInterval, setPollingInterval] = useState("300");
  const [officeSyncMode, setOfficeSyncMode] =
    useState<string>(INHERIT_MODE_VALUE);
  const [standaloneFileMode, setStandaloneFileMode] =
    useState<string>(INHERIT_MODE_VALUE);
  const [authMethod, setAuthMethod] = useState<GitSyncAuthMethod>(
    authOptions[0]?.value ?? GitSyncAuthMethod.HttpsToken,
  );
  const [token, setToken] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [sshPrivateKey, setSshPrivateKey] = useState("");

  const [urlError, setUrlError] = useState("");
  const [branchError, setBranchError] = useState("");
  const [pollingError, setPollingError] = useState("");
  const [testingConnection, setTestingConnection] = useState(false);
  const [connectionResult, setConnectionResult] = useState<boolean | null>(
    null,
  );

  const { trigger: createProfile, isMutating: creating } = useMutation({
    mutation: createGitSyncProfileMutation,
  });
  const { trigger: testConnection } = useMutation({
    mutation: testGitConnectionMutation,
  });

  const hasCredential =
    (authMethod === GitSyncAuthMethod.HttpsToken && token.length > 0) ||
    (authMethod === GitSyncAuthMethod.HttpsPassword &&
      username.trim().length > 0 &&
      password.length > 0) ||
    (authMethod === GitSyncAuthMethod.SshKey &&
      sshPrivateKey.trim().length > 0);

  useEffect(() => {
    if (!branchTouched) {
      setBranch(defaultBranch);
    }
  }, [branchTouched, defaultBranch]);

  useEffect(() => {
    if (!directionOptions.some((option) => option.value === syncDirection)) {
      setSyncDirection(
        directionOptions[0]?.value ?? GitSyncDirection.Bidirectional,
      );
    }
  }, [directionOptions, syncDirection]);

  useEffect(() => {
    if (!authOptions.some((option) => option.value === authMethod)) {
      setAuthMethod(authOptions[0]?.value ?? GitSyncAuthMethod.HttpsToken);
    }
  }, [authMethod, authOptions]);

  useEffect(() => {
    if (
      triggerMode === GitSyncTriggerMode.HistoryCapture &&
      syncDirection === GitSyncDirection.GitToMyoxus
    ) {
      setTriggerMode(GitSyncTriggerMode.Manual);
    }
  }, [syncDirection, triggerMode]);

  useEffect(() => {
    if (!allowFileHandlingOverride) {
      setOfficeSyncMode(INHERIT_MODE_VALUE);
      setStandaloneFileMode(INHERIT_MODE_VALUE);
    }
  }, [allowFileHandlingOverride]);

  const officeModeOptions = useMemo(
    () =>
      buildOfficeModeOptions(t, defaultOfficeMode, allowFileHandlingOverride),
    [allowFileHandlingOverride, defaultOfficeMode, t],
  );
  const standaloneModeOptions = useMemo(
    () =>
      buildStandaloneModeOptions(
        t,
        defaultStandaloneMode,
        allowFileHandlingOverride,
      ),
    [allowFileHandlingOverride, defaultStandaloneMode, t],
  );

  const validateForm = useCallback((): boolean => {
    let valid = true;
    if (!isValidGitSyncRepoUrl(repoUrl)) {
      setUrlError(t["com.myoxus.integration.git-sync.error.invalid-url"]());
      valid = false;
    } else {
      setUrlError("");
    }
    if (!isValidGitSyncBranch(branch)) {
      setBranchError(
        t["com.myoxus.integration.git-sync.error.invalid-branch"](),
      );
      valid = false;
    } else {
      setBranchError("");
    }
    const pollingIntervalSecs = Number(pollingInterval);
    if (
      triggerMode === GitSyncTriggerMode.Polling &&
      (!Number.isInteger(pollingIntervalSecs) || pollingIntervalSecs <= 0)
    ) {
      setPollingError(
        t["com.myoxus.integration.git-sync.trigger.polling.invalid"](),
      );
      valid = false;
    } else {
      setPollingError("");
    }
    return valid;
  }, [repoUrl, branch, pollingInterval, triggerMode, t]);

  const handleTestConnection = useAsyncCallback(async () => {
    if (!isValidGitSyncRepoUrl(repoUrl)) {
      setUrlError(t["com.myoxus.integration.git-sync.error.invalid-url"]());
      return;
    }
    setTestingConnection(true);
    setConnectionResult(null);
    try {
      const result = await testConnection({
        repoUrl: repoUrl.trim(),
        branch: branch.trim() || defaultBranch,
        authMethod,
        ...(authMethod === GitSyncAuthMethod.HttpsToken ? { token } : {}),
        ...(authMethod === GitSyncAuthMethod.HttpsPassword
          ? { username: username.trim(), password }
          : {}),
        ...(authMethod === GitSyncAuthMethod.SshKey ? { sshPrivateKey } : {}),
      });
      const success = result.testGitConnection;
      setConnectionResult(success);
      if (success) {
        notify.success({
          title: t["com.myoxus.integration.git-sync.connection-success"](),
        });
      } else {
        notify.error({
          title: t["com.myoxus.integration.git-sync.connection-failed"](),
        });
      }
    } catch (err) {
      setConnectionResult(false);
      notify.error({
        error: UserFriendlyError.fromAny(err),
      });
    } finally {
      setTestingConnection(false);
    }
  }, [
    repoUrl,
    branch,
    defaultBranch,
    authMethod,
    token,
    username,
    password,
    sshPrivateKey,
    testConnection,
    t,
  ]);

  const handleCreate = useAsyncCallback(async () => {
    if (!validateForm()) return;
    const pollingIntervalSecs = Number(pollingInterval);
    const officeOverride =
      allowFileHandlingOverride && officeSyncMode !== INHERIT_MODE_VALUE
        ? (officeSyncMode as GitSyncOfficeSyncMode)
        : null;
    const standaloneOverride =
      allowFileHandlingOverride && standaloneFileMode !== INHERIT_MODE_VALUE
        ? (standaloneFileMode as GitSyncStandaloneFileMode)
        : null;
    try {
      await createProfile({
        workspaceId,
        input: {
          repoUrl: repoUrl.trim(),
          branch: branch.trim() || defaultBranch,
          rootPath: rootPath.trim() || "content/",
          syncDirection,
          triggerMode,
          pollingIntervalSecs:
            triggerMode === GitSyncTriggerMode.Polling
              ? pollingIntervalSecs
              : null,
          officeSyncMode: officeOverride,
          standaloneFileMode: standaloneOverride,
          authMethod,
          ...(authMethod === GitSyncAuthMethod.HttpsToken ? { token } : {}),
          ...(authMethod === GitSyncAuthMethod.HttpsPassword
            ? { username: username.trim(), password }
            : {}),
          ...(authMethod === GitSyncAuthMethod.SshKey ? { sshPrivateKey } : {}),
        },
      });
      notify.success({
        title: t["com.myoxus.integration.git-sync.profile-created"](),
      });
      onCreated();
    } catch (err) {
      notify.error({
        error: UserFriendlyError.fromAny(err),
      });
    }
  }, [
    validateForm,
    createProfile,
    workspaceId,
    repoUrl,
    branch,
    defaultBranch,
    rootPath,
    syncDirection,
    triggerMode,
    pollingInterval,
    allowFileHandlingOverride,
    officeSyncMode,
    standaloneFileMode,
    authMethod,
    token,
    username,
    password,
    sshPrivateKey,
    onCreated,
    t,
  ]);

  const handleInputChange = useCallback(
    (setter: (v: string) => void, errorSetter?: (v: string) => void) =>
      (value: string) => {
        setter(value);
        if (errorSetter) errorSetter("");
        setConnectionResult(null);
      },
    [],
  );
  const handleBranchChange = useCallback((value: string) => {
    setBranchTouched(true);
    setBranch(value);
    setBranchError("");
    setConnectionResult(null);
  }, []);
  const handlePollingIntervalChange = useCallback((value: string) => {
    setPollingInterval(value);
    setPollingError("");
  }, []);
  const handleSyncDirectionChange = useCallback((value: string) => {
    setSyncDirection(value as GitSyncDirection);
    setConnectionResult(null);
  }, []);
  const handleTriggerModeChange = useCallback((value: string) => {
    setTriggerMode(value as GitSyncTriggerMode);
    setPollingError("");
    setConnectionResult(null);
  }, []);
  const handleAuthMethodChange = useCallback((value: string) => {
    setAuthMethod(value as GitSyncAuthMethod);
    setConnectionResult(null);
  }, []);

  return (
    <Stack data-myoxus-ui-role="git-sync-profile-form">
      <FormRow
        label={t["com.myoxus.integration.git-sync.field.repo-url"]()}
        labelFor="git-sync-repo-url"
        error={urlError}
      >
        <Input
          id="git-sync-repo-url"
          type="text"
          value={repoUrl}
          onChange={handleInputChange(setRepoUrl, setUrlError)}
          placeholder="https://github.com/user/repo.git"
        />
      </FormRow>

      <FormRow
        label={t["com.myoxus.integration.git-sync.field.branch"]()}
        labelFor="git-sync-branch"
        error={branchError}
      >
        <Input
          id="git-sync-branch"
          type="text"
          value={branch}
          onChange={handleBranchChange}
          placeholder={defaultBranch}
        />
      </FormRow>

      <FormRow
        label={t["com.myoxus.integration.git-sync.field.root-path"]()}
        labelFor="git-sync-root-path"
      >
        <Input
          id="git-sync-root-path"
          type="text"
          value={rootPath}
          onChange={handleInputChange(setRootPath)}
          placeholder="/"
        />
      </FormRow>

      <FormRow
        label={t["com.myoxus.integration.git-sync.field.direction"]()}
        labelFor="git-sync-direction"
      >
        <FormSelect
          id="git-sync-direction"
          value={syncDirection}
          onChange={handleSyncDirectionChange}
          data={directionOptions.map((option) => ({
            value: option.value,
            label: directionLabels[option.value],
          }))}
        />
      </FormRow>

      <FormRow
        label={t["com.myoxus.integration.git-sync.field.trigger"]()}
        labelFor="git-sync-trigger"
      >
        <FormSelect
          id="git-sync-trigger"
          value={triggerMode}
          onChange={handleTriggerModeChange}
          data={[
            {
              value: GitSyncTriggerMode.Manual,
              label: t["com.myoxus.integration.git-sync.trigger.manual"](),
            },
            ...(canUseAutomaticTriggers
              ? [
                  {
                    value: GitSyncTriggerMode.Polling,
                    label:
                      t["com.myoxus.integration.git-sync.trigger.polling"](),
                  },
                ]
              : []),
            ...(canUseWebhook
              ? [
                  {
                    value: GitSyncTriggerMode.Webhook,
                    label:
                      t["com.myoxus.integration.git-sync.trigger.webhook"](),
                  },
                ]
              : []),
            ...(canUseAutomaticTriggers &&
            syncDirection !== GitSyncDirection.GitToMyoxus
              ? [
                  {
                    value: GitSyncTriggerMode.HistoryCapture,
                    label:
                      t[
                        "com.myoxus.integration.git-sync.trigger.history-capture"
                      ](),
                  },
                ]
              : []),
          ]}
        />
      </FormRow>

      {triggerMode === GitSyncTriggerMode.Polling ? (
        <FormRow
          label={t["com.myoxus.integration.git-sync.trigger.polling"]()}
          labelFor="git-sync-polling-interval"
          error={pollingError || undefined}
        >
          <Input
            id="git-sync-polling-interval"
            type="number"
            min={1}
            value={pollingInterval}
            onChange={handlePollingIntervalChange}
          />
        </FormRow>
      ) : null}
      {triggerMode === GitSyncTriggerMode.HistoryCapture ? (
        <SettingsStatusText>
          {t[
            "com.myoxus.integration.git-sync.trigger.history-capture.description"
          ]()}
        </SettingsStatusText>
      ) : null}

      {overrideLocked ? (
        <SettingsNotice tone="info" data-testid="git-sync-file-handling-locked">
          {t["com.myoxus.integration.git-sync.file-handling.locked-notice"]()}
        </SettingsNotice>
      ) : null}

      <FormRow
        label={t["com.myoxus.integration.git-sync.field.office-sync-mode"]()}
        labelFor="git-sync-office-sync-mode"
      >
        <FormSelect
          id="git-sync-office-sync-mode"
          value={officeSyncMode}
          onChange={setOfficeSyncMode}
          disabled={!allowFileHandlingOverride}
          data={officeModeOptions}
        />
      </FormRow>

      <FormRow
        label={t[
          "com.myoxus.integration.git-sync.field.standalone-file-mode"
        ]()}
        labelFor="git-sync-standalone-file-mode"
      >
        <FormSelect
          id="git-sync-standalone-file-mode"
          value={standaloneFileMode}
          onChange={setStandaloneFileMode}
          disabled={!allowFileHandlingOverride}
          data={standaloneModeOptions}
        />
      </FormRow>

      <FormRow
        label={t["com.myoxus.integration.git-sync.field.auth-method"]()}
        labelFor="git-sync-auth-method"
      >
        <FormSelect
          id="git-sync-auth-method"
          value={authMethod}
          onChange={handleAuthMethodChange}
          data={authOptions.map((option) => ({
            value: option.value,
            label: authLabels[option.value],
          }))}
        />
      </FormRow>

      {authMethod === GitSyncAuthMethod.HttpsToken ? (
        <FormRow
          label={t["com.myoxus.integration.git-sync.field.token"]()}
          labelFor="git-sync-token"
        >
          <Input
            id="git-sync-token"
            type="password"
            value={token}
            onChange={handleInputChange(setToken)}
            placeholder={t[
              "com.myoxus.integration.git-sync.field.token.placeholder"
            ]()}
          />
        </FormRow>
      ) : null}

      {authMethod === GitSyncAuthMethod.HttpsPassword ? (
        <>
          <FormRow
            label={t["com.myoxus.integration.git-sync.field.username"]()}
            labelFor="git-sync-username"
          >
            <Input
              id="git-sync-username"
              value={username}
              onChange={handleInputChange(setUsername)}
            />
          </FormRow>
          <FormRow
            label={t["com.myoxus.integration.git-sync.field.password"]()}
            labelFor="git-sync-password"
          >
            <Input
              id="git-sync-password"
              type="password"
              value={password}
              onChange={handleInputChange(setPassword)}
            />
          </FormRow>
        </>
      ) : null}

      {authMethod === GitSyncAuthMethod.SshKey ? (
        <FormRow
          label={t["com.myoxus.integration.git-sync.field.ssh-private-key"]()}
          labelFor="git-sync-ssh-private-key"
        >
          <MyoxusTextarea
            id="git-sync-ssh-private-key"
            value={sshPrivateKey}
            onChange={handleInputChange(setSshPrivateKey)}
            placeholder={t[
              "com.myoxus.integration.git-sync.field.token.ssh-placeholder"
            ]()}
          />
        </FormRow>
      ) : null}

      <Group
        justify="flex-end"
        data-myoxus-ui-role="git-sync-profile-form-actions"
      >
        <Button
          variant="secondary"
          onClick={handleTestConnection}
          disabled={testingConnection || !repoUrl || !hasCredential}
          loading={testingConnection}
        >
          {t["com.myoxus.integration.git-sync.test-connection"]()}
        </Button>
        <Button
          variant="primary"
          onClick={handleCreate}
          disabled={creating || !repoUrl || !hasCredential}
          loading={creating}
        >
          {t["com.myoxus.integration.git-sync.create-profile"]()}
        </Button>
      </Group>
      {connectionResult !== null ? (
        <SettingsStatusText tone={connectionResult ? "active" : "error"}>
          {connectionResult
            ? t["com.myoxus.integration.git-sync.connection-success"]()
            : t["com.myoxus.integration.git-sync.connection-failed"]()}
        </SettingsStatusText>
      ) : null}
    </Stack>
  );
}
