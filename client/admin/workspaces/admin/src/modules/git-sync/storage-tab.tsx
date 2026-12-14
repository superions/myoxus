// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Git Sync — Storage tab.
 *
 * Configure storage limits for git mirror repositories and monitor live usage
 * from `getGitSyncStorageUsageQuery`.
 */
import { getGitSyncStorageUsageQuery } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  ErrorMessage,
  Group,
  notify,
  SettingsField,
  SettingsHeadingGroup,
  SettingsListItemMeta,
  SettingsProgress,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsStatusText,
  SettingsToolbar,
  SimpleGrid,
  Stack,
} from "@myoxus/ui-facade";

import { SizeUnitInput } from "../../components/shared/size-unit-input";
import { useQuery } from "../../use-query";
import { ConfigTextField } from "../settings/config-form-fields";
import { ConfigPageSaveButtons } from "../settings/config-page-save-buttons";
import { isFieldSetDirty } from "../settings/utils";
import { STORAGE_FIELD_KEYS } from "./field-keys";
import { GitSyncQueryFailure } from "./git-sync-recovery";
import type { GitSyncTabProps } from "./index";

const BYTES_PER_MB = 1024 * 1024;

function bytesToDisplayMb(bytes: number): number {
  if (!Number.isFinite(bytes) || bytes <= 0) return 0;
  const mb = bytes / BYTES_PER_MB;
  if (mb >= 10) return Math.round(mb);
  return Math.max(0.01, Math.round(mb * 100) / 100);
}

// ---------------------------------------------------------------------------
// Field Definitions
// ---------------------------------------------------------------------------

interface StorageField {
  key: string;
  type: "Number" | "String";
  labelKey: string;
  descKey: string;
  suffix?: string;
  /** When true, render a SizeUnitInput with MB/GB toggle instead of plain config form field */
  useSizeUnit?: boolean;
  allowGb?: boolean;
}

const STORAGE_FIELDS: StorageField[] = [
  {
    key: "repo_base_dir",
    type: "String",
    labelKey: "admin.git-sync.storage.field.repo-base-dir.label",
    descKey: "admin.git-sync.storage.field.repo-base-dir.desc",
  },
  {
    key: "max_mirror_storage_mb",
    type: "Number",
    labelKey: "admin.git-sync.storage.field.max-mirror-storage.label",
    descKey: "admin.git-sync.storage.field.max-mirror-storage.desc",
    useSizeUnit: true,
    allowGb: true,
  },
  {
    key: "min_free_disk_mb",
    type: "Number",
    labelKey: "admin.git-sync.storage.field.min-free-disk.label",
    descKey: "admin.git-sync.storage.field.min-free-disk.desc",
    useSizeUnit: true,
    allowGb: false,
  },
];

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export function StorageTab({
  appConfig,
  patchedAppConfig,
  onUpdate,
  onSaveGroup,
  onResetGroup,
  isGroupDirty,
  isGroupSaving,
  getGroupVersion,
  fieldErrorsByPath,
  configFieldStates = {},
  updates,
}: GitSyncTabProps) {
  const i18n = useI18n();
  const module = "git_sync";
  const dirty = isFieldSetDirty(
    updates,
    module,
    STORAGE_FIELD_KEYS,
    isGroupDirty(module),
  );
  const saving = isGroupSaving(module);
  const sourceConfig = patchedAppConfig[module] ?? appConfig[module];
  const version = getGroupVersion(module);

  const storageUsageQuery = useQuery({ query: getGitSyncStorageUsageQuery });
  const storageUsage = storageUsageQuery.data?.gitSyncStorageUsage;

  const hasLimit = Boolean(
    storageUsage &&
    Number.isFinite(storageUsage.limitBytes) &&
    storageUsage.limitBytes > 0,
  );
  const maxStorageMb =
    storageUsage && hasLimit ? bytesToDisplayMb(storageUsage.limitBytes) : 0;
  const usedMb = storageUsage ? bytesToDisplayMb(storageUsage.totalBytes) : 0;
  const freeDiskMb =
    storageUsage &&
    Number.isFinite(storageUsage.freeBytes) &&
    storageUsage.freeBytes > 0
      ? bytesToDisplayMb(storageUsage.freeBytes)
      : 0;
  const repoCount = storageUsage?.repoCount ?? 0;
  const rawUsagePercent = storageUsage?.usagePercent ?? 0;
  const usagePercent =
    hasLimit && Number.isFinite(rawUsagePercent)
      ? Math.max(0, Math.round(rawUsagePercent))
      : 0;
  const isWarning = hasLimit && usagePercent > 80;

  return (
    <>
      <Stack component="section">
        <Group justify="space-between" align="flex-start">
          <SettingsHeadingGroup>
            <SettingsSectionHeading level={3}>
              {i18n.t("admin.git-sync.storage.usage.title")}
            </SettingsSectionHeading>
          </SettingsHeadingGroup>
          {!storageUsageQuery.error && storageUsage && isWarning ? (
            <Badge tone="error">
              {i18n.t("admin.git-sync.storage.usage.high")}
            </Badge>
          ) : undefined}
        </Group>
        {storageUsageQuery.error ? (
          <GitSyncQueryFailure
            tab="storage"
            operationName="getGitSyncStorageUsage"
            onReload={async () => {
              await storageUsageQuery.mutate();
            }}
          />
        ) : storageUsageQuery.isLoading || !storageUsage ? (
          <SettingsStatusText>
            {i18n.t("admin.common.loading")}
          </SettingsStatusText>
        ) : (
          <>
            {hasLimit ? (
              <SettingsProgress value={Math.min(100, usagePercent)} />
            ) : null}
            <SettingsToolbar justify="space-between">
              <SettingsListItemMeta>
                {hasLimit
                  ? i18n.t("admin.git-sync.storage.usage.used", {
                      usedMb,
                      maxStorageMb,
                      usagePercent,
                    })
                  : i18n.t("admin.git-sync.storage.usage.used-unlimited", {
                      usedMb,
                    })}
              </SettingsListItemMeta>
              <SettingsListItemMeta>
                {i18n.t("admin.git-sync.storage.usage.free", { freeDiskMb })}
              </SettingsListItemMeta>
            </SettingsToolbar>
            <SettingsListItemMeta>
              {i18n.t("admin.git-sync.storage.usage.repo-count", {
                repoCount,
              })}
            </SettingsListItemMeta>
          </>
        )}
      </Stack>

      <Stack component="section">
        <SettingsHeadingGroup>
          <SettingsSectionHeading level={3}>
            {i18n.t("admin.git-sync.storage.title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.git-sync.storage.description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>
        <SimpleGrid cols={2} key={`${module}-storage-${version}`}>
          {STORAGE_FIELDS.map((field) => {
            const currentValue = sourceConfig?.[field.key];
            const fieldPath = `${module}/${field.key}`;
            const fieldState = configFieldStates[`${module}.${field.key}`];
            const fieldError = fieldErrorsByPath[fieldPath]?.message;
            if (field.useSizeUnit) {
              const mbValue =
                currentValue !== undefined && currentValue !== null
                  ? Number(currentValue)
                  : null;
              const label = i18n.t(field.labelKey);
              const desc = i18n.t(field.descKey);
              return (
                <SettingsField
                  key={fieldPath}
                  label={label}
                  description={desc}
                  disabled={!fieldState?.editable}
                  data-testid={`field-${fieldPath}`}
                >
                  <SizeUnitInput
                    ariaLabel={label}
                    unitAriaLabel={i18n.t("admin.config.input.size-unit")}
                    value={mbValue}
                    onChange={(mb) => onUpdate(`${module}/${field.key}`, mb)}
                    allowGb={field.allowGb}
                    disabled={!fieldState?.editable}
                  />
                  {fieldState?.winningSource &&
                  !fieldState.editable &&
                  fieldState.databaseWritable ? (
                    <SettingsStatusText>
                      {i18n.t("admin.config.provenance.read-only", {
                        source: fieldState.winningSource,
                      })}
                    </SettingsStatusText>
                  ) : null}
                  {fieldError ? (
                    <ErrorMessage>{fieldError}</ErrorMessage>
                  ) : null}
                </SettingsField>
              );
            }
            return (
              <ConfigTextField
                key={`${module}/${field.key}`}
                field={`${module}/${field.key}`}
                label={field.labelKey}
                desc={i18n.t(field.descKey)}
                defaultValue={currentValue}
                onChange={onUpdate}
                error={fieldError}
                disabled={!fieldState?.editable}
                databaseWritable={fieldState?.databaseWritable}
                provenance={fieldState?.winningSource}
                restartRequired={fieldState?.requiresRestart}
              />
            );
          })}
        </SimpleGrid>
      </Stack>
      <ConfigPageSaveButtons
        dirty={dirty}
        hasFieldError={false}
        saving={saving}
        onReset={() => onResetGroup(module)}
        onSave={() => {
          onSaveGroup(module).catch((err) => {
            console.error(err);
            notify.error({
              title:
                i18n.t("admin.common.save-failed") +
                ": " +
                (err instanceof Error ? err.message : String(err)),
            });
          });
        }}
      />
    </>
  );
}
