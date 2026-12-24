// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * AuditSettingsDrawer — Mantine/Facade configuration drawer for Audit Log
 * retention (`cleanup.audit_retention_days`) and SIEM NDJSON webhook delivery
 * (`audit.siem.*`).
 *
 * Secret handling strictly follows `LRN-20261023-SERVICE-CREDENTIALS`:
 * - Server readback sentinel `***REDACTED***` is never rendered inside an
 *   input value or resubmitted on save.
 * - Leaving the secret input empty preserves the stored secret unchanged;
 *   operators may explicitly enter a replacement secret or toggle explicit
 *   clearing.
 */
import { UserFriendlyError } from "@myoxus/error";
import {
  adminConfigValuesQuery,
  type AdminUpdateConfigMutation,
  adminUpdateConfigMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  Button,
  Drawer,
  ErrorMessage,
  Group,
  Input,
  MyoxusText,
  notify,
  SettingsHeadingGroup,
  SettingsNotice,
  SettingsSection,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsSwitchRow,
  Stack,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { mutate } from "swr";

import { useMutation } from "../../../use-mutation";
import { ADMIN_GRAPHQL_CACHE_NAMESPACE, useQuery } from "../../../use-query";
import { adminConfigSnapshotToAppConfig } from "../../settings/use-admin-config-contract";
import { getByPath } from "../../settings/utils";

const REDACTED_SENTINEL = "***REDACTED***";

interface AuditSettingsSnapshot {
  retentionDays: string;
  siemEnabled: boolean;
  siemEndpoint: string;
  siemTimeoutSeconds: string;
  hasStoredSecret: boolean;
}

function readSnapshot(
  rawConfig: Record<string, unknown>,
): AuditSettingsSnapshot {
  const retentionRaw = getByPath(rawConfig, "cleanup.audit_retention_days");
  const retentionNum =
    typeof retentionRaw === "number" && Number.isFinite(retentionRaw)
      ? Math.max(0, Math.trunc(retentionRaw))
      : 0;
  const siemEnabled = Boolean(getByPath(rawConfig, "audit.siem.enabled"));
  const siemEndpointRaw = getByPath(rawConfig, "audit.siem.endpoint");
  const siemEndpoint =
    typeof siemEndpointRaw === "string" ? siemEndpointRaw : "";
  const timeoutRaw = getByPath(rawConfig, "audit.siem.timeout_seconds");
  const timeoutNum =
    typeof timeoutRaw === "number" && Number.isFinite(timeoutRaw)
      ? Math.min(60, Math.max(1, Math.trunc(timeoutRaw)))
      : 10;
  const secretRaw = getByPath(rawConfig, "audit.siem.secret");
  const hasStoredSecret =
    typeof secretRaw === "string" && secretRaw.trim().length > 0;

  return {
    retentionDays: String(retentionNum),
    siemEnabled,
    siemEndpoint,
    siemTimeoutSeconds: String(timeoutNum),
    hasStoredSecret,
  };
}

export interface AuditSettingsDrawerProps {
  open: boolean;
  onClose: () => void;
}

export function AuditSettingsDrawer({
  open,
  onClose,
}: AuditSettingsDrawerProps) {
  const i18n = useI18n();
  const {
    data: configData,
    error: configError,
    isLoading: configLoading,
    mutate: revalidateLocalConfig,
  } = useQuery(open ? { query: adminConfigValuesQuery } : undefined);

  const { trigger: updateConfig, isMutating: saving } = useMutation({
    mutation: adminUpdateConfigMutation,
  });

  const baseline = useMemo(() => {
    const appConfig = adminConfigSnapshotToAppConfig(
      configData?.admin?.adminConfigValues,
    );
    return readSnapshot(appConfig as Record<string, unknown>);
  }, [configData]);

  const baselineSignature = useMemo(() => JSON.stringify(baseline), [baseline]);
  const lastSyncedSignatureRef = useRef<string | null>(null);

  const [retentionDays, setRetentionDays] = useState(baseline.retentionDays);
  const [siemEnabled, setSiemEnabled] = useState(baseline.siemEnabled);
  const [siemEndpoint, setSiemEndpoint] = useState(baseline.siemEndpoint);
  const [siemTimeoutSeconds, setSiemTimeoutSeconds] = useState(
    baseline.siemTimeoutSeconds,
  );
  const [secretDraft, setSecretDraft] = useState("");
  const [clearSecret, setClearSecret] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) {
      lastSyncedSignatureRef.current = null;
      return;
    }
    if (!configData) return;
    if (lastSyncedSignatureRef.current === baselineSignature) return;
    lastSyncedSignatureRef.current = baselineSignature;
    setRetentionDays(baseline.retentionDays);
    setSiemEnabled(baseline.siemEnabled);
    setSiemEndpoint(baseline.siemEndpoint);
    setSiemTimeoutSeconds(baseline.siemTimeoutSeconds);
    setSecretDraft("");
    setClearSecret(false);
    setSaveError(null);
  }, [open, configData, baseline, baselineSignature]);

  const parsedRetention = Number.parseInt(retentionDays.trim(), 10);
  const retentionValid =
    /^\d+$/.test(retentionDays.trim()) &&
    parsedRetention >= 0 &&
    parsedRetention <= 36500;

  const parsedTimeout = Number.parseInt(siemTimeoutSeconds.trim(), 10);
  const timeoutValid =
    /^\d+$/.test(siemTimeoutSeconds.trim()) &&
    parsedTimeout >= 1 &&
    parsedTimeout <= 60;

  const trimmedEndpoint = siemEndpoint.trim();
  const endpointValid = !siemEnabled || trimmedEndpoint.length > 0;

  const secretChanged =
    clearSecret ||
    (secretDraft.trim().length > 0 && secretDraft.trim() !== REDACTED_SENTINEL);

  const isDirty =
    retentionDays.trim() !== baseline.retentionDays ||
    siemEnabled !== baseline.siemEnabled ||
    trimmedEndpoint !== baseline.siemEndpoint.trim() ||
    siemTimeoutSeconds.trim() !== baseline.siemTimeoutSeconds ||
    secretChanged;

  const canSave =
    isDirty && retentionValid && timeoutValid && endpointValid && !saving;

  const handleSave = useCallback(async () => {
    if (!canSave) return;
    setSaveError(null);

    const updates: Array<{ module: string; key: string; value: unknown }> = [];
    if (retentionDays.trim() !== baseline.retentionDays) {
      updates.push({
        module: "cleanup",
        key: "audit_retention_days",
        value: parsedRetention,
      });
    }
    if (siemEnabled !== baseline.siemEnabled) {
      updates.push({
        module: "audit",
        key: "siem.enabled",
        value: siemEnabled,
      });
    }
    if (trimmedEndpoint !== baseline.siemEndpoint.trim()) {
      updates.push({
        module: "audit",
        key: "siem.endpoint",
        value: trimmedEndpoint,
      });
    }
    if (siemTimeoutSeconds.trim() !== baseline.siemTimeoutSeconds) {
      updates.push({
        module: "audit",
        key: "siem.timeout_seconds",
        value: parsedTimeout,
      });
    }
    if (clearSecret) {
      updates.push({
        module: "audit",
        key: "siem.secret",
        value: "",
      });
    } else {
      const nextSecret = secretDraft.trim();
      if (nextSecret.length > 0 && nextSecret !== REDACTED_SENTINEL) {
        updates.push({
          module: "audit",
          key: "siem.secret",
          value: nextSecret,
        });
      }
    }

    if (updates.length === 0) return;

    try {
      const envelope = (await updateConfig({
        updates,
      })) as AdminUpdateConfigMutation;
      const result = envelope.admin.adminUpdateConfig;
      if (!result.applied || result.fieldErrors.length > 0) {
        const message =
          result.fieldErrors[0]?.message ?? i18n.t("admin.common.save-failed");
        setSaveError(message);
        notify.error({ title: message });
        return;
      }
      await revalidateLocalConfig();
      await mutate(
        (key) =>
          Array.isArray(key) &&
          key[0] === ADMIN_GRAPHQL_CACHE_NAMESPACE &&
          key[1] === adminConfigValuesQuery.id,
      );
      setSecretDraft("");
      setClearSecret(false);
      notify.success({
        title: i18n.t("admin.audit-log.settings.saved-toast"),
      });
    } catch (err) {
      const message = UserFriendlyError.fromAny(err).message;
      setSaveError(message);
      notify.error({ title: message });
    }
  }, [
    baseline,
    canSave,
    clearSecret,
    i18n,
    parsedRetention,
    parsedTimeout,
    retentionDays,
    revalidateLocalConfig,
    secretDraft,
    siemEnabled,
    siemTimeoutSeconds,
    trimmedEndpoint,
    updateConfig,
  ]);

  return (
    <Drawer
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
      title={i18n.t("admin.audit-log.settings.title")}
      closeButtonLabel={i18n.t("admin.common.close")}
      size="lg"
      aria-label={i18n.t("admin.audit-log.settings.title")}
    >
      <Stack gap="lg" data-testid="audit-settings-drawer">
        {configError ? (
          <ErrorMessage>
            {UserFriendlyError.fromAny(configError).message}
          </ErrorMessage>
        ) : null}
        {saveError ? (
          <ErrorMessage data-testid="audit-settings-error">
            {saveError}
          </ErrorMessage>
        ) : null}

        {/* 1. Retention Policy */}
        <SettingsSection>
          <SettingsHeadingGroup>
            <Group justify="space-between" align="center" gap="xs">
              <SettingsSectionHeading level={3}>
                {i18n.t("admin.audit-log.settings.retention-title")}
              </SettingsSectionHeading>
              <Badge
                tone={
                  retentionValid && parsedRetention > 0 ? "info" : "neutral"
                }
                data-testid="audit-retention-status-badge"
              >
                {retentionValid && parsedRetention > 0
                  ? i18n.t("admin.audit-log.settings.retention-days-badge", {
                      days: String(parsedRetention),
                    })
                  : i18n.t("admin.audit-log.settings.retention-indefinite")}
              </Badge>
            </Group>
            <SettingsSectionDescription>
              {i18n.t("admin.audit-log.settings.retention-description")}
            </SettingsSectionDescription>
          </SettingsHeadingGroup>

          <Input
            id="audit-retention-days"
            type="number"
            min={0}
            max={36500}
            label={i18n.t("admin.audit-log.settings.retention-days-label")}
            value={retentionDays}
            disabled={configLoading || saving}
            error={
              !retentionValid
                ? i18n.t("admin.audit-log.settings.retention-days-error")
                : undefined
            }
            data-testid="audit-retention-days-input"
            onChange={setRetentionDays}
          />
          <SettingsNotice tone="info">
            {i18n.t("admin.audit-log.settings.retention-notice")}
          </SettingsNotice>
        </SettingsSection>

        {/* 2. SIEM Webhook Delivery */}
        <SettingsSection>
          <SettingsHeadingGroup>
            <SettingsSectionHeading level={3}>
              {i18n.t("admin.audit-log.settings.siem-title")}
            </SettingsSectionHeading>
            <SettingsSectionDescription>
              {i18n.t("admin.audit-log.settings.siem-description")}
            </SettingsSectionDescription>
          </SettingsHeadingGroup>

          <SettingsSwitchRow
            rowTestId="audit-siem-enabled-row"
            label={
              <Group gap="xs">
                <span>
                  {i18n.t("admin.audit-log.settings.siem-enable-label")}
                </span>
                <Badge
                  tone={siemEnabled ? "success" : "neutral"}
                  data-testid="audit-siem-status-badge"
                >
                  {i18n.t(
                    siemEnabled
                      ? "admin.common.active"
                      : "admin.common.disabled",
                  )}
                </Badge>
              </Group>
            }
            description={i18n.t(
              "admin.audit-log.settings.siem-enable-description",
            )}
            checked={siemEnabled}
            disabled={configLoading || saving}
            separated
            aria-label={i18n.t("admin.audit-log.settings.siem-enable-label")}
            onChange={setSiemEnabled}
          />

          <Input
            id="audit-siem-endpoint"
            type="url"
            label={i18n.t("admin.audit-log.settings.siem-endpoint-label")}
            placeholder={i18n.t(
              "admin.audit-log.settings.siem-endpoint-placeholder",
            )}
            value={siemEndpoint}
            disabled={configLoading || saving}
            error={
              !endpointValid
                ? i18n.t("admin.audit-log.settings.siem-endpoint-required")
                : undefined
            }
            data-testid="audit-siem-endpoint-input"
            onChange={setSiemEndpoint}
          />

          <Input
            id="audit-siem-timeout"
            type="number"
            min={1}
            max={60}
            label={i18n.t("admin.audit-log.settings.siem-timeout-label")}
            value={siemTimeoutSeconds}
            disabled={configLoading || saving}
            error={
              !timeoutValid
                ? i18n.t("admin.audit-log.settings.siem-timeout-error")
                : undefined
            }
            data-testid="audit-siem-timeout-input"
            onChange={setSiemTimeoutSeconds}
          />

          <Stack gap="xs">
            <Group justify="space-between" align="center" gap="xs">
              <Group gap="xs">
                <MyoxusText typographySlot="body-small">
                  {i18n.t("admin.audit-log.settings.siem-secret-label")}
                </MyoxusText>
                <Badge
                  tone={
                    baseline.hasStoredSecret && !clearSecret
                      ? "success"
                      : "neutral"
                  }
                  data-testid="audit-siem-secret-badge"
                >
                  {i18n.t(
                    clearSecret
                      ? "admin.audit-log.settings.siem-secret-clearing"
                      : baseline.hasStoredSecret
                        ? "admin.audit-log.settings.siem-secret-configured"
                        : "admin.audit-log.settings.siem-secret-unset",
                  )}
                </Badge>
              </Group>
              {baseline.hasStoredSecret ? (
                <Button
                  size="compact"
                  variant={clearSecret ? "secondary" : "plain"}
                  data-testid="audit-siem-secret-clear-toggle"
                  onClick={() => {
                    setClearSecret((prev) => !prev);
                    setSecretDraft("");
                  }}
                >
                  {i18n.t(
                    clearSecret
                      ? "admin.audit-log.settings.siem-secret-keep"
                      : "admin.audit-log.settings.siem-secret-clear",
                  )}
                </Button>
              ) : null}
            </Group>
            <Input
              id="audit-siem-secret"
              type="password"
              autoComplete="new-password"
              placeholder={i18n.t(
                baseline.hasStoredSecret
                  ? "admin.audit-log.settings.siem-secret-replace-placeholder"
                  : "admin.audit-log.settings.siem-secret-placeholder",
              )}
              value={secretDraft}
              disabled={configLoading || saving || clearSecret}
              data-testid="audit-siem-secret-input"
              onChange={(val) => {
                setClearSecret(false);
                setSecretDraft(val);
              }}
            />
            <MyoxusText typographySlot="caption" tone="secondary">
              {i18n.t("admin.audit-log.settings.siem-secret-hint")}
            </MyoxusText>
          </Stack>
        </SettingsSection>

        <Group justify="flex-end" gap="xs">
          <Button variant="secondary" disabled={saving} onClick={onClose}>
            {i18n.t("admin.common.cancel")}
          </Button>
          <Button
            variant="primary"
            loading={saving}
            disabled={!canSave}
            data-testid="audit-settings-save-button"
            onClick={() => void handleSave()}
          >
            {i18n.t("admin.common.save")}
          </Button>
        </Group>
      </Stack>
    </Drawer>
  );
}
