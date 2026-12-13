// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { UserFriendlyError } from "@myoxus/error";
import {
  GitSyncOfficeSyncMode,
  GitSyncStandaloneFileMode,
  updateGitSyncProfileMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useEffect, useMemo, useState } from "react";

import {
  Badge,
  Button,
  FormSelect,
  Group,
  notify,
  SettingsDefinitionItem,
  SettingsListItemMeta,
  SettingsNotice,
  Stack,
} from "../../../primitives";
import {
  type GitSyncPolicies,
  type GitSyncProfile,
  INHERIT_MODE_VALUE,
  OFFICE_SYNC_MODES,
  officeSyncModeLabel,
  STANDALONE_FILE_MODES,
  standaloneFileModeLabel,
} from "./types";

/**
 * Builds Mantine Select options for workspace Office file handling, starting
 * with the live server-inherited default followed by explicit override modes.
 */
export function buildOfficeModeOptions(
  t: ReturnType<typeof useI18n>,
  defaultMode: GitSyncOfficeSyncMode,
  allowOverride: boolean,
) {
  return [
    {
      value: INHERIT_MODE_VALUE,
      label: t["com.myoxus.settings.workspace.documents.history.mode.inherit"]({
        value: officeSyncModeLabel(t, defaultMode),
      }),
    },
    ...OFFICE_SYNC_MODES.map((mode) => ({
      value: mode,
      label: officeSyncModeLabel(t, mode),
      disabled: !allowOverride,
    })),
  ];
}

/**
 * Builds Mantine Select options for workspace standalone non-Markdown file
 * handling, starting with the live server-inherited default followed by
 * explicit override modes.
 */
export function buildStandaloneModeOptions(
  t: ReturnType<typeof useI18n>,
  defaultMode: GitSyncStandaloneFileMode,
  allowOverride: boolean,
) {
  return [
    {
      value: INHERIT_MODE_VALUE,
      label: t["com.myoxus.settings.workspace.documents.history.mode.inherit"]({
        value: standaloneFileModeLabel(t, defaultMode),
      }),
    },
    ...STANDALONE_FILE_MODES.map((mode) => ({
      value: mode,
      label: standaloneFileModeLabel(t, mode),
      disabled: !allowOverride,
    })),
  ];
}

/**
 * Read-only display of effective Office & standalone file handling modes
 * (used for Admin-managed Cron profiles so no profile update mutation is mounted).
 * Fails closed when server policy metadata has not loaded yet.
 */
export function ProfileFileHandlingReadOnlyRows({
  profile,
  policies,
}: {
  profile: GitSyncProfile;
  policies?: GitSyncPolicies;
}) {
  const t = useI18n();
  const allowOverride = policies?.allowWorkspaceFileHandlingOverride === true;
  const effectiveOfficeMode =
    profile.effectiveOfficeSyncMode ??
    policies?.defaultOfficeSyncMode ??
    GitSyncOfficeSyncMode.ConvertDocumentsOnly;
  const effectiveStandaloneMode =
    profile.effectiveStandaloneFileMode ??
    policies?.defaultStandaloneFileMode ??
    GitSyncStandaloneFileMode.AttachmentPages;

  return (
    <>
      <SettingsDefinitionItem
        label={t["com.myoxus.integration.git-sync.field.office-sync-mode"]()}
      >
        <Group gap="xs" align="center">
          <span>{officeSyncModeLabel(t, effectiveOfficeMode)}</span>
          <Badge
            tone={
              allowOverride && profile.officeSyncMode != null
                ? "info"
                : "neutral"
            }
          >
            {allowOverride && profile.officeSyncMode != null
              ? t["com.myoxus.integration.git-sync.file-handling.overridden"]()
              : t["com.myoxus.integration.git-sync.file-handling.inherited"]()}
          </Badge>
        </Group>
      </SettingsDefinitionItem>
      <SettingsDefinitionItem
        label={t[
          "com.myoxus.integration.git-sync.field.standalone-file-mode"
        ]()}
      >
        <Group gap="xs" align="center">
          <span>{standaloneFileModeLabel(t, effectiveStandaloneMode)}</span>
          <Badge
            tone={
              allowOverride && profile.standaloneFileMode != null
                ? "info"
                : "neutral"
            }
          >
            {allowOverride && profile.standaloneFileMode != null
              ? t["com.myoxus.integration.git-sync.file-handling.overridden"]()
              : t["com.myoxus.integration.git-sync.file-handling.inherited"]()}
          </Badge>
        </Group>
      </SettingsDefinitionItem>
    </>
  );
}

/**
 * Displays server-resolved Office & standalone file handling modes for an
 * existing workspace profile and allows editing overrides or resetting back
 * to the live Admin default. Fails closed while policy metadata is unavailable.
 */
export function ProfileFileHandlingRows({
  profile,
  policies,
  onSaved,
}: {
  profile: GitSyncProfile;
  policies?: GitSyncPolicies;
  onSaved: () => Promise<unknown>;
}) {
  const t = useI18n();
  const { trigger: updateProfile, isMutating } = useMutation({
    mutation: updateGitSyncProfileMutation,
  });

  const allowOverride = policies?.allowWorkspaceFileHandlingOverride === true;
  const overrideLocked = policies?.allowWorkspaceFileHandlingOverride === false;
  const defaultOfficeMode =
    policies?.defaultOfficeSyncMode ??
    profile.effectiveOfficeSyncMode ??
    GitSyncOfficeSyncMode.ConvertDocumentsOnly;
  const defaultStandaloneMode =
    policies?.defaultStandaloneFileMode ??
    profile.effectiveStandaloneFileMode ??
    GitSyncStandaloneFileMode.AttachmentPages;

  const effectiveOfficeMode =
    profile.effectiveOfficeSyncMode ?? defaultOfficeMode;
  const effectiveStandaloneMode =
    profile.effectiveStandaloneFileMode ?? defaultStandaloneMode;
  const hasStoredOverride =
    profile.officeSyncMode != null || profile.standaloneFileMode != null;

  const [editing, setEditing] = useState(false);
  const [officeDraft, setOfficeDraft] = useState<string>(
    profile.officeSyncMode ?? INHERIT_MODE_VALUE,
  );
  const [standaloneDraft, setStandaloneDraft] = useState<string>(
    profile.standaloneFileMode ?? INHERIT_MODE_VALUE,
  );
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!editing) {
      setOfficeDraft(profile.officeSyncMode ?? INHERIT_MODE_VALUE);
      setStandaloneDraft(profile.standaloneFileMode ?? INHERIT_MODE_VALUE);
      setError(null);
    }
  }, [editing, profile.officeSyncMode, profile.standaloneFileMode]);

  useEffect(() => {
    if (!allowOverride && editing) {
      setEditing(false);
    }
  }, [allowOverride, editing]);

  const officeModeOptions = useMemo(
    () => buildOfficeModeOptions(t, defaultOfficeMode, allowOverride),
    [allowOverride, defaultOfficeMode, t],
  );
  const standaloneModeOptions = useMemo(
    () => buildStandaloneModeOptions(t, defaultStandaloneMode, allowOverride),
    [allowOverride, defaultStandaloneMode, t],
  );

  const handleSave = useAsyncCallback(async () => {
    setError(null);
    const nextOffice =
      officeDraft === INHERIT_MODE_VALUE
        ? null
        : (officeDraft as GitSyncOfficeSyncMode);
    const nextStandalone =
      standaloneDraft === INHERIT_MODE_VALUE
        ? null
        : (standaloneDraft as GitSyncStandaloneFileMode);
    const officeChanged = nextOffice !== (profile.officeSyncMode ?? null);
    const standaloneChanged =
      nextStandalone !== (profile.standaloneFileMode ?? null);
    if (!officeChanged && !standaloneChanged) {
      setEditing(false);
      return;
    }
    try {
      await updateProfile({
        profileId: profile.id,
        input: {
          ...(officeChanged ? { officeSyncMode: nextOffice } : {}),
          ...(standaloneChanged ? { standaloneFileMode: nextStandalone } : {}),
        },
      });
      await onSaved();
      setEditing(false);
      notify.success({
        title: t["com.myoxus.integration.git-sync.file-handling.updated"](),
      });
    } catch (cause) {
      setError(UserFriendlyError.fromAny(cause).message);
    }
  }, [
    officeDraft,
    onSaved,
    profile.id,
    profile.officeSyncMode,
    profile.standaloneFileMode,
    standaloneDraft,
    t,
    updateProfile,
  ]);

  const handleResetToDefault = useAsyncCallback(async () => {
    setError(null);
    try {
      await updateProfile({
        profileId: profile.id,
        input: {
          officeSyncMode: null,
          standaloneFileMode: null,
        },
      });
      await onSaved();
      setEditing(false);
      notify.success({
        title: t["com.myoxus.integration.git-sync.file-handling.updated"](),
      });
    } catch (cause) {
      setError(UserFriendlyError.fromAny(cause).message);
    }
  }, [onSaved, profile.id, t, updateProfile]);

  return (
    <>
      <SettingsDefinitionItem
        label={t["com.myoxus.integration.git-sync.field.office-sync-mode"]()}
      >
        {editing ? (
          <FormSelect
            aria-label={t[
              "com.myoxus.integration.git-sync.field.office-sync-mode"
            ]()}
            value={officeDraft}
            onChange={setOfficeDraft}
            data={officeModeOptions}
          />
        ) : (
          <Group gap="xs" align="center">
            <span>{officeSyncModeLabel(t, effectiveOfficeMode)}</span>
            <Badge
              tone={
                allowOverride && profile.officeSyncMode != null
                  ? "info"
                  : "neutral"
              }
            >
              {allowOverride && profile.officeSyncMode != null
                ? t[
                    "com.myoxus.integration.git-sync.file-handling.overridden"
                  ]()
                : t[
                    "com.myoxus.integration.git-sync.file-handling.inherited"
                  ]()}
            </Badge>
          </Group>
        )}
      </SettingsDefinitionItem>

      <SettingsDefinitionItem
        label={t[
          "com.myoxus.integration.git-sync.field.standalone-file-mode"
        ]()}
      >
        {editing ? (
          <Stack>
            <FormSelect
              aria-label={t[
                "com.myoxus.integration.git-sync.field.standalone-file-mode"
              ]()}
              value={standaloneDraft}
              onChange={setStandaloneDraft}
              data={standaloneModeOptions}
            />
            {error ? (
              <SettingsListItemMeta tone="error">{error}</SettingsListItemMeta>
            ) : null}
            <Group justify="flex-end">
              {hasStoredOverride ? (
                <Button
                  variant="secondary"
                  onClick={handleResetToDefault}
                  disabled={isMutating}
                  data-testid="git-sync-file-handling-reset"
                >
                  {t[
                    "com.myoxus.settings.workspace.documents.history.action.server-default"
                  ]()}
                </Button>
              ) : null}
              <Button
                variant="secondary"
                onClick={() => setEditing(false)}
                disabled={isMutating}
              >
                {t["Cancel"]()}
              </Button>
              <Button
                variant="primary"
                onClick={handleSave}
                loading={isMutating}
                disabled={isMutating}
                data-testid="git-sync-file-handling-save"
              >
                {t["Save"]()}
              </Button>
            </Group>
          </Stack>
        ) : (
          <Stack>
            <Group justify="space-between" align="center">
              <Group gap="xs" align="center">
                <span>
                  {standaloneFileModeLabel(t, effectiveStandaloneMode)}
                </span>
                <Badge
                  tone={
                    allowOverride && profile.standaloneFileMode != null
                      ? "info"
                      : "neutral"
                  }
                >
                  {allowOverride && profile.standaloneFileMode != null
                    ? t[
                        "com.myoxus.integration.git-sync.file-handling.overridden"
                      ]()
                    : t[
                        "com.myoxus.integration.git-sync.file-handling.inherited"
                      ]()}
                </Badge>
              </Group>
              <Group gap="xs">
                {hasStoredOverride ? (
                  <Button
                    variant="secondary"
                    onClick={handleResetToDefault}
                    loading={isMutating}
                    disabled={isMutating}
                    data-testid="git-sync-file-handling-reset"
                  >
                    {t[
                      "com.myoxus.settings.workspace.documents.history.action.server-default"
                    ]()}
                  </Button>
                ) : null}
                {allowOverride ? (
                  <Button
                    variant="secondary"
                    onClick={() => setEditing(true)}
                    disabled={isMutating}
                    data-testid="git-sync-file-handling-edit"
                  >
                    {t["com.myoxus.integration.git-sync.file-handling.edit"]()}
                  </Button>
                ) : null}
              </Group>
            </Group>
            {overrideLocked ? (
              <SettingsNotice
                tone="info"
                data-testid="git-sync-file-handling-locked"
              >
                {t[
                  "com.myoxus.integration.git-sync.file-handling.locked-notice"
                ]()}
              </SettingsNotice>
            ) : null}
            {error ? (
              <SettingsListItemMeta tone="error">{error}</SettingsListItemMeta>
            ) : null}
          </Stack>
        )}
      </SettingsDefinitionItem>
    </>
  );
}
