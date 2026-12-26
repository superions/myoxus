// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Admin Blob GC tab — policy settings (`storage.gc.*`), authoritative
 * per-namespace orphan inventory, last audited run summary, and explicit
 * Dry Run / confirmed Run GC actions.
 */
import {
  adminBlobGcStatusQuery,
  adminDryRunBlobGcMutation,
  adminRunBlobGcMutation,
  type AdminBlobGcReportFieldsFragment,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  Button,
  Group,
  MetricCard,
  notify,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsEmptyState,
  SettingsHeadingGroup,
  SettingsNotice,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsSkeleton,
  SimpleGrid,
  Stack,
  StatusDot,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
} from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

import { AdminConfirmModal } from "../../components/shared/admin-confirm-modal";
import { useMutation } from "../../use-mutation";
import { useQuery } from "../../use-query";
import {
  formatAdminBytes,
  formatAdminDateTime,
} from "../../utils/locale-format";
import { ALL_CONFIG_DESCRIPTORS, type AppConfig } from "../settings/config";
import {
  ConfigBooleanField,
  ConfigNumberField,
} from "../settings/config-form-fields";
import { ConfigPageSaveButtons } from "../settings/config-page-save-buttons";
import { buildSchemaFieldMap } from "../settings/schema-utils";
import { type AdminConfigSchemaSnapshot } from "../settings/use-admin-config-contract";
import { type AppConfigUpdates } from "../settings/use-app-config";
import { getByPath, isFieldSetDirty } from "../settings/utils";

export const BLOB_GC_FIELD_KEYS = [
  "gc.enabled",
  "gc.grace_period_hours",
  "gc.batch_size",
] as const;

type BlobGcTabProps = {
  schema: AdminConfigSchemaSnapshot | null | undefined;
  appConfig: AppConfig;
  patchedAppConfig: AppConfig;
  onUpdate: (path: string, value: any) => void;
  onSaveGroup: (module: string) => Promise<void>;
  onResetGroup: (module: string) => void;
  isGroupDirty: (module: string) => boolean;
  isGroupSaving: (module: string) => boolean;
  getGroupVersion: (module: string) => number;
  fieldErrorsByPath: Record<string, { message: string }>;
  updates?: AppConfigUpdates;
};

type GcReportView = AdminBlobGcReportFieldsFragment;

function formatGcBytes(bytes: number, language?: string): string {
  const normalized = Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
  return formatAdminBytes(language, normalized, {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  });
}

export function BlobGcContent(props: BlobGcTabProps) {
  const i18n = useI18n();
  const module = "storage";
  const fieldErrorsByPath = props.fieldErrorsByPath ?? {};
  const dirty = isFieldSetDirty(
    props.updates,
    module,
    BLOB_GC_FIELD_KEYS,
    props.isGroupDirty(module),
  );
  const saving = props.isGroupSaving(module);
  const sourceConfig =
    props.patchedAppConfig[module] ?? props.appConfig[module];
  const schemaFieldMap = buildSchemaFieldMap(props.schema, module);
  const version = props.getGroupVersion(module);

  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const hasErrors = Object.keys(fieldErrors).length > 0;
  const onFieldErrorChange = useCallback((field: string, error?: string) => {
    setFieldErrors((prev) => {
      if (error) {
        if (prev[field] === error) return prev;
        return { ...prev, [field]: error };
      }
      if (!(field in prev)) return prev;
      const next = { ...prev };
      delete next[field];
      return next;
    });
  }, []);

  const statusQuery = useQuery({ query: adminBlobGcStatusQuery });
  const { trigger: triggerDryRun, isMutating: isDryRunning } = useMutation({
    mutation: adminDryRunBlobGcMutation,
  });
  const { trigger: triggerRunGc, isMutating: isRunningGc } = useMutation({
    mutation: adminRunBlobGcMutation,
  });

  const [actionResult, setActionResult] = useState<{
    kind: "dry_run" | "execute";
    report: GcReportView;
  } | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);

  const status = statusQuery.data?.admin?.blobGcStatus;
  const activeReport = actionResult?.report ?? status?.currentScan;
  const busy = isDryRunning || isRunningGc;

  const handleRefresh = useCallback(() => {
    setActionResult(null);
    void statusQuery.mutate(undefined, { throwOnError: false });
  }, [statusQuery]);

  const handleDryRun = useCallback(async () => {
    if (busy) return;
    try {
      const res = await triggerDryRun({});
      const report = res?.admin?.dryRunBlobGc;
      if (!report) {
        throw new Error(i18n.t("admin.storage.gc.dry-run-failed"));
      }
      setActionResult({ kind: "dry_run", report });
      notify.success({
        title: i18n.t("admin.storage.gc.badge-dry-run"),
        message: i18n.t("admin.storage.gc.dry-run-success", {
          count: report.orphanObjects,
          size: formatGcBytes(report.orphanBytes, i18n.language),
        }),
      });
      await statusQuery.mutate(undefined, { throwOnError: false });
    } catch (err) {
      notify.error({
        title: i18n.t("admin.storage.gc.dry-run-failed"),
        message: err instanceof Error ? err.message : String(err),
      });
    }
  }, [busy, i18n, statusQuery, triggerDryRun]);

  const handleConfirmRunGc = useCallback(async () => {
    if (busy) return;
    try {
      const res = await triggerRunGc({ confirm: true });
      const report = res?.admin?.runBlobGc;
      if (!report) {
        throw new Error(i18n.t("admin.storage.gc.run-failed"));
      }
      setConfirmOpen(false);
      setActionResult({ kind: "execute", report });
      notify.success({
        title: i18n.t("admin.storage.gc.badge-executed"),
        message: i18n.t("admin.storage.gc.run-success", {
          count: report.reclaimedObjects,
          size: formatGcBytes(report.reclaimedBytes, i18n.language),
          rows: report.reclaimedDbRows,
        }),
      });
      await statusQuery.mutate(undefined, { throwOnError: false });
    } catch (err) {
      notify.error({
        title: i18n.t("admin.storage.gc.run-failed"),
        message: err instanceof Error ? err.message : String(err),
      });
    }
  }, [busy, i18n, statusQuery, triggerRunGc]);

  const enabledSchema = schemaFieldMap["gc.enabled"];
  const graceSchema = schemaFieldMap["gc.grace_period_hours"];
  const batchSchema = schemaFieldMap["gc.batch_size"];
  const enabledDesc = ALL_CONFIG_DESCRIPTORS[module]?.["gc.enabled"];
  const graceDesc = ALL_CONFIG_DESCRIPTORS[module]?.["gc.grace_period_hours"];
  const batchDesc = ALL_CONFIG_DESCRIPTORS[module]?.["gc.batch_size"];

  const enabledValue = Boolean(
    getByPath(sourceConfig, "gc.enabled") ?? status?.enabled ?? false,
  );
  const graceValue =
    getByPath(sourceConfig, "gc.grace_period_hours") ??
    status?.gracePeriodHours ??
    24;
  const batchValue =
    getByPath(sourceConfig, "gc.batch_size") ?? status?.batchSize ?? 500;

  return (
    <Stack gap="lg">
      {/* Section 1: storage.gc.* policy controls */}
      <Stack component="section">
        <SettingsHeadingGroup>
          <SettingsSectionHeading level={3}>
            {i18n.t("admin.storage.gc.settings-heading")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.storage.gc.settings-description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>
        <Stack key={`${module}-gc-${version}`}>
          <ConfigBooleanField
            field="storage/gc.enabled"
            label="admin.config.storage.gc.enabled.label"
            desc={enabledDesc?.desc}
            defaultValue={enabledValue}
            onChange={props.onUpdate}
            databaseWritable={enabledSchema?.databaseWritable}
            restartRequired={Boolean(enabledSchema?.restart_required)}
            error={fieldErrorsByPath["storage/gc.enabled"]?.message}
            onErrorChange={onFieldErrorChange}
          />
          <SimpleGrid cols={2}>
            <ConfigNumberField
              field="storage/gc.grace_period_hours"
              label="admin.config.storage.gc.gracePeriodHours.label"
              desc={graceDesc?.desc}
              defaultValue={graceValue}
              onChange={props.onUpdate}
              databaseWritable={graceSchema?.databaseWritable}
              restartRequired={Boolean(graceSchema?.restart_required)}
              min={graceSchema?.min ?? 1}
              max={graceSchema?.max ?? 8760}
              error={
                fieldErrorsByPath["storage/gc.grace_period_hours"]?.message
              }
              onErrorChange={onFieldErrorChange}
            />
            <ConfigNumberField
              field="storage/gc.batch_size"
              label="admin.config.storage.gc.batchSize.label"
              desc={batchDesc?.desc}
              defaultValue={batchValue}
              onChange={props.onUpdate}
              databaseWritable={batchSchema?.databaseWritable}
              restartRequired={Boolean(batchSchema?.restart_required)}
              min={batchSchema?.min ?? 1}
              max={batchSchema?.max ?? 10000}
              error={fieldErrorsByPath["storage/gc.batch_size"]?.message}
              onErrorChange={onFieldErrorChange}
            />
          </SimpleGrid>
          <ConfigPageSaveButtons
            dirty={dirty}
            hasFieldError={hasErrors}
            saving={saving}
            onReset={() => props.onResetGroup(module)}
            onSave={() => props.onSaveGroup(module)}
          />
        </Stack>
      </Stack>

      {/* Section 2: Authoritative orphan inventory & manual sweep controls */}
      <Stack component="section" data-testid="blob-gc-overview-section">
        <Group justify="space-between" align="flex-start" wrap="wrap">
          <SettingsHeadingGroup>
            <SettingsSectionHeading level={3}>
              {i18n.t("admin.storage.gc.overview-heading")}
            </SettingsSectionHeading>
            <SettingsSectionDescription>
              {i18n.t("admin.storage.gc.overview-description")}
            </SettingsSectionDescription>
          </SettingsHeadingGroup>
          <Group gap="xs">
            <Button
              variant="secondary"
              size="sm"
              loading={statusQuery.isValidating}
              disabled={busy}
              onClick={handleRefresh}
              data-testid="blob-gc-refresh-btn"
            >
              {i18n.t("admin.common.refresh")}
            </Button>
            <Button
              variant="secondary"
              size="sm"
              loading={isDryRunning}
              disabled={busy || statusQuery.isLoading}
              onClick={() => void handleDryRun()}
              data-testid="blob-gc-dry-run-btn"
            >
              {i18n.t("admin.storage.gc.action-dry-run")}
            </Button>
            <Button
              variant="destructive"
              size="sm"
              loading={isRunningGc}
              disabled={busy || statusQuery.isLoading || !status}
              onClick={() => setConfirmOpen(true)}
              data-testid="blob-gc-run-btn"
            >
              {i18n.t("admin.storage.gc.action-run")}
            </Button>
          </Group>
        </Group>

        {statusQuery.error ? (
          <SettingsNotice
            tone="error"
            title={i18n.t("admin.storage.gc.load-error")}
          >
            <Stack gap="xs">
              <span>{statusQuery.error.message}</span>
              <Group>
                <Button variant="secondary" size="sm" onClick={handleRefresh}>
                  {i18n.t("admin.common.retry")}
                </Button>
              </Group>
            </Stack>
          </SettingsNotice>
        ) : statusQuery.isLoading && !activeReport ? (
          <SettingsSkeleton />
        ) : activeReport ? (
          <Stack gap="md">
            {!activeReport.workspaceUsageFenceReady ? (
              <SettingsNotice
                tone="warning"
                data-testid="blob-gc-dirty-fence-warning"
              >
                {i18n.t("admin.storage.gc.dirty-fence-warning")}
              </SettingsNotice>
            ) : null}

            <SimpleGrid cols={4} data-testid="blob-gc-summary-metrics">
              <MetricCard
                label={i18n.t("admin.storage.gc.metric.fence")}
                value={
                  activeReport.workspaceUsageFenceReady
                    ? i18n.t("admin.storage.gc.badge-ready")
                    : i18n.t("admin.storage.gc.badge-fenced")
                }
                status={
                  <StatusDot
                    tone={
                      activeReport.workspaceUsageFenceReady
                        ? "success"
                        : "warning"
                    }
                  />
                }
              />
              <MetricCard
                label={i18n.t("admin.storage.gc.metric.scanned")}
                value={String(activeReport.scannedObjects)}
                hint={formatGcBytes(activeReport.scannedBytes, i18n.language)}
              />
              <MetricCard
                label={i18n.t("admin.storage.gc.metric.orphans")}
                value={String(activeReport.orphanObjects)}
                hint={formatGcBytes(activeReport.orphanBytes, i18n.language)}
              />
              <MetricCard
                label={i18n.t("admin.storage.gc.metric.reclaimed")}
                value={String(activeReport.reclaimedObjects)}
                hint={formatGcBytes(activeReport.reclaimedBytes, i18n.language)}
                status={
                  <Badge
                    tone={
                      actionResult?.kind === "execute"
                        ? "success"
                        : actionResult?.kind === "dry_run"
                          ? "info"
                          : "neutral"
                    }
                    data-testid="blob-gc-report-mode-badge"
                  >
                    {actionResult?.kind === "execute"
                      ? i18n.t("admin.storage.gc.badge-executed")
                      : actionResult?.kind === "dry_run"
                        ? i18n.t("admin.storage.gc.badge-dry-run")
                        : i18n.t("admin.storage.gc.badge-live-scan")}
                  </Badge>
                }
              />
            </SimpleGrid>

            {activeReport.namespaces.length === 0 ? (
              <SettingsEmptyState
                title={i18n.t("admin.storage.gc.empty-namespaces")}
              />
            ) : (
              <TableScrollContainer>
                <Table data-testid="blob-gc-namespace-table">
                  <TableHeader>
                    <TableRow>
                      <TableHead>
                        {i18n.t("admin.storage.gc.col.namespace")}
                      </TableHead>
                      <TableHead ta="right">
                        {i18n.t("admin.storage.gc.col.scanned-objects")}
                      </TableHead>
                      <TableHead ta="right">
                        {i18n.t("admin.storage.gc.col.orphan-objects")}
                      </TableHead>
                      <TableHead ta="right">
                        {i18n.t("admin.storage.gc.col.orphan-bytes")}
                      </TableHead>
                      <TableHead ta="right">
                        {i18n.t("admin.storage.gc.col.reclaimed-objects")}
                      </TableHead>
                      <TableHead ta="right">
                        {i18n.t("admin.storage.gc.col.skipped-grace")}
                      </TableHead>
                      <TableHead ta="right">
                        {i18n.t("admin.storage.gc.col.skipped-fenced")}
                      </TableHead>
                      <TableHead ta="right">
                        {i18n.t("admin.storage.gc.col.delete-errors")}
                      </TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {activeReport.namespaces.map((ns: any) => (
                      <TableRow
                        key={ns.namespace}
                        data-testid={`blob-gc-ns-row-${ns.namespace}`}
                      >
                        <TableCell mono>{ns.namespace}</TableCell>
                        <TableCell tabular ta="right">
                          {ns.scannedObjects}
                        </TableCell>
                        <TableCell tabular ta="right">
                          {ns.orphanObjects}
                        </TableCell>
                        <TableCell tabular ta="right">
                          {formatGcBytes(ns.orphanBytes, i18n.language)}
                        </TableCell>
                        <TableCell tabular ta="right">
                          {ns.reclaimedObjects}
                        </TableCell>
                        <TableCell tabular ta="right">
                          {ns.skippedGracePeriod}
                        </TableCell>
                        <TableCell tabular ta="right">
                          {ns.skippedFenced}
                        </TableCell>
                        <TableCell tabular ta="right">
                          {ns.deleteErrors}
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              </TableScrollContainer>
            )}
          </Stack>
        ) : null}
      </Stack>

      {/* Section 3: Last Audited Run */}
      <Stack component="section" data-testid="blob-gc-last-run-section">
        <SettingsHeadingGroup>
          <SettingsSectionHeading level={3}>
            {i18n.t("admin.storage.gc.last-run-heading")}
          </SettingsSectionHeading>
        </SettingsHeadingGroup>
        {status?.lastRun ? (
          <SettingsDefinitionList data-testid="blob-gc-last-run-details">
            <SettingsDefinitionItem
              label={i18n.t("admin.storage.gc.last-run-type")}
            >
              <Badge
                tone={
                  status.lastRun.eventKey === "storage.blob_gc.run"
                    ? "success"
                    : "info"
                }
              >
                {status.lastRun.eventKey === "storage.blob_gc.run"
                  ? i18n.t("admin.storage.gc.badge-executed")
                  : i18n.t("admin.storage.gc.badge-dry-run")}
              </Badge>
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("admin.storage.gc.last-run-actor")}
            >
              {status.lastRun.actorLabel ?? status.lastRun.actorKind}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("admin.storage.gc.last-run-time")}
            >
              {formatAdminDateTime(i18n.language, status.lastRun.createdAt)}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("admin.storage.gc.last-run-reclaimed")}
            >
              {status.lastRun.report
                ? `${status.lastRun.report.reclaimedObjects} (${formatGcBytes(status.lastRun.report.reclaimedBytes, i18n.language)})`
                : "—"}
            </SettingsDefinitionItem>
          </SettingsDefinitionList>
        ) : (
          <SettingsEmptyState
            title={i18n.t("admin.storage.gc.last-run-empty")}
          />
        )}
      </Stack>

      <AdminConfirmModal
        open={confirmOpen}
        onOpenChange={setConfirmOpen}
        title={i18n.t("admin.storage.gc.confirm-title")}
        description={i18n.t("admin.storage.gc.confirm-description", {
          count: activeReport?.orphanObjects ?? 0,
          size: formatGcBytes(activeReport?.orphanBytes ?? 0, i18n.language),
          hours: status?.gracePeriodHours ?? graceValue,
        })}
        confirmText={i18n.t("admin.storage.gc.action-run")}
        danger
        onConfirm={handleConfirmRunGc}
      />
    </Stack>
  );
}
