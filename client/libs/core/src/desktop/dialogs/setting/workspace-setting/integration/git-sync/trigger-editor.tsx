// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import { UserFriendlyError } from "@myoxus/error";
import {
  getGitSyncPoliciesQuery,
  GitSyncDirection,
  GitSyncTriggerMode,
  updateGitSyncProfileMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useEffect, useState } from "react";

import {
  Button,
  FormSelect,
  Group,
  Input,
  SettingsListItemMeta,
  SettingsStatusText,
  Stack,
} from "../../../primitives";
import {
  type GitSyncPolicies,
  type GitSyncProfile,
  triggerModeLabel,
} from "./types";

/**
 * Inline trigger-mode editor for non-Cron workspace Git Sync profiles.
 */
export function ProfileTriggerEditor({
  profile,
  policies: policiesProp,
  onSaved,
}: {
  profile: GitSyncProfile;
  policies?: GitSyncPolicies;
  onSaved: () => Promise<unknown>;
}) {
  const t = useI18n();
  const { data: policiesData } = useQuery(
    policiesProp !== undefined ? undefined : { query: getGitSyncPoliciesQuery },
    { suspense: false },
  );
  const policies = policiesProp ?? policiesData?.serverConfig?.gitSync;
  const { trigger: updateProfile, isMutating } = useMutation({
    mutation: updateGitSyncProfileMutation,
  });
  const [editing, setEditing] = useState(false);
  const [triggerMode, setTriggerMode] = useState(profile.triggerMode);
  const [pollingInterval, setPollingInterval] = useState(
    String(profile.pollingIntervalSecs ?? 300),
  );
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!editing) {
      setTriggerMode(profile.triggerMode);
      setPollingInterval(String(profile.pollingIntervalSecs ?? 300));
      setError(null);
    }
  }, [editing, profile.pollingIntervalSecs, profile.triggerMode]);

  const availableOptions = [
    {
      value: GitSyncTriggerMode.Manual,
      label: t["com.myoxus.integration.git-sync.trigger.manual"](),
    },
    ...(policies?.autoSyncAllowed !== false
      ? [
          {
            value: GitSyncTriggerMode.Polling,
            label: t["com.myoxus.integration.git-sync.trigger.polling"](),
          },
        ]
      : []),
    ...(policies?.webhookAllowed !== false
      ? [
          {
            value: GitSyncTriggerMode.Webhook,
            label: t["com.myoxus.integration.git-sync.trigger.webhook"](),
          },
        ]
      : []),
    ...(policies?.autoSyncAllowed !== false &&
    profile.syncDirection !== GitSyncDirection.GitToMyoxus
      ? [
          {
            value: GitSyncTriggerMode.HistoryCapture,
            label:
              t["com.myoxus.integration.git-sync.trigger.history-capture"](),
          },
        ]
      : []),
  ];
  const options = availableOptions.some(
    (option) => option.value === profile.triggerMode,
  )
    ? availableOptions
    : [
        {
          value: profile.triggerMode,
          label: triggerModeLabel(t, profile.triggerMode),
          disabled: true,
        },
        ...availableOptions,
      ];

  const save = useAsyncCallback(async () => {
    const seconds = Number(pollingInterval);
    if (
      triggerMode === GitSyncTriggerMode.Polling &&
      (!Number.isInteger(seconds) || seconds <= 0)
    ) {
      setError(t["com.myoxus.integration.git-sync.trigger.polling.invalid"]());
      return;
    }
    setError(null);
    try {
      await updateProfile({
        profileId: profile.id,
        input: {
          triggerMode,
          pollingIntervalSecs:
            triggerMode === GitSyncTriggerMode.Polling ? seconds : null,
        },
      });
      await onSaved();
      setEditing(false);
    } catch (cause) {
      setError(UserFriendlyError.fromAny(cause).message);
    }
  }, [onSaved, pollingInterval, profile.id, t, triggerMode, updateProfile]);

  if (!editing) {
    const label =
      options.find((option) => option.value === profile.triggerMode)?.label ??
      triggerModeLabel(t, profile.triggerMode);
    return (
      <Group justify="space-between" align="center">
        <span>{label}</span>
        <Button variant="secondary" onClick={() => setEditing(true)}>
          {t["com.myoxus.integration.git-sync.trigger.edit"]()}
        </Button>
      </Group>
    );
  }

  return (
    <Stack>
      <FormSelect
        aria-label={t["com.myoxus.integration.git-sync.field.trigger"]()}
        value={triggerMode}
        onChange={(value) => {
          setTriggerMode(value as GitSyncTriggerMode);
          setError(null);
        }}
        data={options}
      />
      {triggerMode === GitSyncTriggerMode.Polling ? (
        <Input
          aria-label={t["com.myoxus.integration.git-sync.trigger.polling"]()}
          type="number"
          min={1}
          value={pollingInterval}
          onChange={(value) => {
            setPollingInterval(value);
            setError(null);
          }}
        />
      ) : null}
      {triggerMode === GitSyncTriggerMode.HistoryCapture ? (
        <SettingsStatusText>
          {t[
            "com.myoxus.integration.git-sync.trigger.history-capture.description"
          ]()}
        </SettingsStatusText>
      ) : null}
      {error ? (
        <SettingsListItemMeta tone="error">{error}</SettingsListItemMeta>
      ) : null}
      <Group justify="flex-end">
        <Button variant="secondary" onClick={() => setEditing(false)}>
          {t["com.myoxus.integration.git-sync.trigger.cancel"]()}
        </Button>
        <Button
          variant="primary"
          onClick={save}
          loading={isMutating}
          disabled={isMutating}
        >
          {t["com.myoxus.integration.git-sync.trigger.save"]()}
        </Button>
      </Group>
    </Stack>
  );
}
