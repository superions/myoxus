// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  adminGitTokenRotationQuery,
  configureGitTokenRotationMutation,
  type GitTokenRotationProvider,
  GitTokenRotationState,
  runGitTokenRotationNowMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Button,
  FormFieldset,
  FormRow,
  FormSelect,
  notify,
  NumberInput,
  SettingsControlList,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsEmptyState,
  SettingsHeadingGroup,
  SettingsNotice,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsSwitchRow,
  SettingsToolbar,
  Stack,
} from "@myoxus/ui-facade";
import { useEffect, useMemo, useRef, useState } from "react";

import { useMutation } from "../../use-mutation";
import { useQuery } from "../../use-query";
import {
  type AdminTokenRotationStatus,
  type EditorLifecycle,
  profileDate,
  serverErrorMessage,
} from "./profile-types";

const TOKEN_ROTATION_STATE_LABELS = {
  [GitTokenRotationState.Configured]:
    "admin.git-sync.rotation.state.configured",
  [GitTokenRotationState.Rotating]: "admin.git-sync.rotation.state.rotating",
  [GitTokenRotationState.Completed]: "admin.git-sync.rotation.state.completed",
  [GitTokenRotationState.Failed]: "admin.git-sync.rotation.state.failed",
  [GitTokenRotationState.ManualIntervention]:
    "admin.git-sync.rotation.state.manual-intervention",
} as const;

/**
 * Configures and triggers server-owned Git project token rotation for an
 * HTTPS-token profile without exposing raw secrets.
 */
export function TokenRotationEditor({
  profileId,
  onChanged,
  onDirtyChange,
  onBusyChange,
}: {
  profileId: string;
  onChanged?: () => Promise<void>;
} & EditorLifecycle) {
  const i18n = useI18n();
  const query = useQuery({
    query: adminGitTokenRotationQuery,
    variables: { profileId },
  });
  const { trigger: configure, isMutating: isConfiguring } = useMutation({
    mutation: configureGitTokenRotationMutation,
  });
  const { trigger: runNow, isMutating: isRunning } = useMutation({
    mutation: runGitTokenRotationNowMutation,
  });
  const status: AdminTokenRotationStatus | null =
    query.data?.admin?.gitTokenRotationStatus ?? null;
  const providers = useMemo(
    () => query.data?.admin?.gitTokenRotationProviders ?? [],
    [query.data?.admin?.gitTokenRotationProviders],
  );
  const defaultProvider = providers[0] ?? "";
  const [provider, setProvider] = useState<GitTokenRotationProvider | "">(
    () => status?.provider ?? defaultProvider,
  );
  const [enabled, setEnabled] = useState(() => status?.enabled ?? false);
  const [renewBeforeDays, setRenewBeforeDays] = useState(() =>
    String(status?.renewBeforeDays ?? 30),
  );
  const [requestedLifetimeDays, setRequestedLifetimeDays] = useState(() =>
    String(status?.requestedLifetimeDays ?? 90),
  );
  const [rotationErrorMessage, setRotationErrorMessage] = useState<
    string | null
  >(null);
  const [actionBusy, setActionBusy] = useState(false);
  const busy = actionBusy || isConfiguring || isRunning;
  const [baseline, setBaseline] = useState(() =>
    JSON.stringify([
      status?.provider ?? defaultProvider,
      status?.enabled ?? false,
      String(status?.renewBeforeDays ?? 30),
      String(status?.requestedLifetimeDays ?? 90),
    ]),
  );
  const lastAdoptedServerValue = useRef<string | null>(null);
  const snapshot = JSON.stringify([
    provider,
    enabled,
    renewBeforeDays,
    requestedLifetimeDays,
  ]);
  const dirty = baseline !== snapshot;

  // Native Tabs replay effects on reactivation. Only pristine fields may adopt
  // new server values; status refreshes must never overwrite an operator draft.
  useEffect(() => {
    if (dirty) return;
    if (status) {
      const next = JSON.stringify([
        status.provider,
        status.enabled,
        String(status.renewBeforeDays),
        String(status.requestedLifetimeDays),
      ]);
      if (next === lastAdoptedServerValue.current) return;
      lastAdoptedServerValue.current = next;
      setProvider(status.provider);
      setEnabled(status.enabled);
      setRenewBeforeDays(String(status.renewBeforeDays));
      setRequestedLifetimeDays(String(status.requestedLifetimeDays));
      setBaseline(next);
      return;
    }
    if (!provider && defaultProvider) {
      const next = JSON.stringify([
        defaultProvider,
        enabled,
        renewBeforeDays,
        requestedLifetimeDays,
      ]);
      setProvider(defaultProvider);
      setBaseline(next);
    }
  }, [
    status,
    dirty,
    provider,
    defaultProvider,
    enabled,
    renewBeforeDays,
    requestedLifetimeDays,
  ]);
  useEffect(() => {
    onDirtyChange?.(dirty);
  }, [dirty, onDirtyChange]);
  useEffect(() => {
    onBusyChange?.(busy);
  }, [busy, onBusyChange]);

  const renewDays = Number(renewBeforeDays);
  const lifetimeDays = Number(requestedLifetimeDays);
  const selectedProvider = providers.includes(
    provider as GitTokenRotationProvider,
  )
    ? (provider as GitTokenRotationProvider)
    : null;
  const configurationIsValid =
    Number.isInteger(renewDays) &&
    renewDays >= 1 &&
    renewDays <= 365 &&
    Number.isInteger(lifetimeDays) &&
    lifetimeDays >= 1 &&
    lifetimeDays <= 365 &&
    renewDays < lifetimeDays &&
    selectedProvider !== null;
  const notAvailable = i18n.t("admin.git-sync.rotation.not-available");
  const stateLabel = status ? TOKEN_ROTATION_STATE_LABELS[status.state] : null;

  async function saveRotation() {
    if (!configurationIsValid || !selectedProvider || busy) return;
    setActionBusy(true);
    setRotationErrorMessage(null);
    try {
      await configure({
        input: {
          profileId,
          provider: selectedProvider,
          enabled,
          renewBeforeDays: renewDays,
          requestedLifetimeDays: lifetimeDays,
        },
      });
      await query.mutate();
      await onChanged?.();
      setBaseline(snapshot);
      notify.success({
        title: i18n.t("admin.git-sync.rotation.settings-updated"),
      });
    } catch (error) {
      setRotationErrorMessage(
        serverErrorMessage(error, i18n.t("admin.git-sync.recovery.title")),
      );
      notify.error({ title: i18n.t("admin.git-sync.recovery.title") });
    } finally {
      setActionBusy(false);
    }
  }

  async function rotateNow() {
    if (busy || dirty) return;
    setActionBusy(true);
    setRotationErrorMessage(null);
    let failure: unknown = null;
    let failed = false;
    try {
      try {
        await runNow({ profileId });
      } catch (error) {
        failure = error;
        failed = true;
      }
      // Failed rotation can still change server diagnosis/manual-intervention
      // state. Read it back without turning either failure into success.
      try {
        await query.mutate();
        await onChanged?.();
      } catch (error) {
        failure ??= error;
        failed = true;
      }
      if (failed) {
        setRotationErrorMessage(
          serverErrorMessage(failure, i18n.t("admin.git-sync.recovery.title")),
        );
        notify.error({ title: i18n.t("admin.git-sync.recovery.title") });
      } else {
        notify.success({ title: i18n.t("admin.git-sync.rotation.completed") });
      }
    } finally {
      setActionBusy(false);
    }
  }

  if (query.isLoading && !query.data) {
    return <SettingsEmptyState title={i18n.t("admin.common.loading")} />;
  }
  if (query.error && !query.data) {
    return (
      <SettingsNotice tone="error">
        {i18n.t("admin.git-sync.recovery.title")}
      </SettingsNotice>
    );
  }

  return (
    <Stack>
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={3}>
          {i18n.t("admin.git-sync.rotation.title")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.git-sync.rotation.description")}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      {query.error ? (
        <SettingsNotice tone="error">
          {i18n.t("admin.git-sync.recovery.title")}
        </SettingsNotice>
      ) : null}
      {rotationErrorMessage ? (
        <SettingsNotice tone="error">{rotationErrorMessage}</SettingsNotice>
      ) : null}
      <FormFieldset disabled={busy} variant="unstyled">
        <SettingsControlList>
          <FormSelect
            label={i18n.t("admin.git-sync.rotation.provider")}
            value={provider || null}
            data={providers.map((value) => ({ value, label: value }))}
            onChange={(value) => setProvider(value as GitTokenRotationProvider)}
            disabled={providers.length === 0}
          />
          <SettingsSwitchRow
            label={i18n.t("admin.git-sync.rotation.enabled")}
            checked={enabled}
            onChange={setEnabled}
            description={i18n.t("admin.git-sync.rotation.enabled.description")}
          />
          <FormRow
            label={i18n.t("admin.git-sync.rotation.renew-before-days")}
            labelFor="git-token-rotation-renew-before"
            error={
              renewBeforeDays.length > 0 &&
              (!Number.isInteger(renewDays) || renewDays < 1 || renewDays > 365)
                ? i18n.t("admin.git-sync.rotation.days-error")
                : undefined
            }
          >
            <NumberInput
              id="git-token-rotation-renew-before"
              min={1}
              max={365}
              value={renewBeforeDays}
              onChange={(value) => setRenewBeforeDays(String(value))}
              disabled={isConfiguring || isRunning}
            />
          </FormRow>
          <FormRow
            label={i18n.t("admin.git-sync.rotation.requested-lifetime-days")}
            labelFor="git-token-rotation-lifetime"
            error={
              requestedLifetimeDays.length > 0 &&
              (!Number.isInteger(lifetimeDays) ||
                lifetimeDays < 1 ||
                lifetimeDays > 365 ||
                renewDays >= lifetimeDays)
                ? i18n.t("admin.git-sync.rotation.days-error")
                : undefined
            }
          >
            <NumberInput
              id="git-token-rotation-lifetime"
              min={1}
              max={365}
              value={requestedLifetimeDays}
              onChange={(value) => setRequestedLifetimeDays(String(value))}
              disabled={isConfiguring || isRunning}
            />
          </FormRow>
          <SettingsDefinitionList>
            <SettingsDefinitionItem
              label={i18n.t("admin.git-sync.rotation.state")}
            >
              {stateLabel
                ? i18n.t(stateLabel)
                : i18n.t("admin.git-sync.rotation.state.not-configured")}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("admin.git-sync.rotation.current-expiry")}
            >
              {profileDate(
                i18n.language,
                status?.currentCredentialExpiresAt,
                notAvailable,
              )}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("admin.git-sync.rotation.next-attempt")}
            >
              {profileDate(i18n.language, status?.nextAttemptAt, notAvailable)}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("admin.git-sync.rotation.last-attempt")}
            >
              {profileDate(i18n.language, status?.lastAttemptAt, notAvailable)}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("admin.git-sync.rotation.last-success")}
            >
              {profileDate(i18n.language, status?.lastSuccessAt, notAvailable)}
            </SettingsDefinitionItem>
          </SettingsDefinitionList>
          {status?.state === GitTokenRotationState.ManualIntervention ? (
            <SettingsNotice
              tone="warning"
              title={status.diagnosis ?? undefined}
            >
              {i18n.t("admin.git-sync.rotation.manual-intervention")}
            </SettingsNotice>
          ) : status?.diagnosis ? (
            <SettingsNotice tone="warning">{status.diagnosis}</SettingsNotice>
          ) : null}
          <SettingsToolbar justify="flex-end">
            <Button
              type="button"
              variant="secondary"
              onClick={() => void rotateNow()}
              loading={isRunning}
              disabled={
                !status?.enabled ||
                status.state === GitTokenRotationState.Rotating ||
                status.state === GitTokenRotationState.ManualIntervention ||
                busy ||
                dirty
              }
            >
              {i18n.t("admin.git-sync.rotation.run-now")}
            </Button>
            <Button
              type="button"
              variant="primary"
              onClick={() => void saveRotation()}
              loading={isConfiguring}
              disabled={
                !configurationIsValid ||
                isRunning ||
                (status !== null && !dirty)
              }
            >
              {i18n.t("admin.actions.save")}
            </Button>
          </SettingsToolbar>
        </SettingsControlList>
      </FormFieldset>
    </Stack>
  );
}
