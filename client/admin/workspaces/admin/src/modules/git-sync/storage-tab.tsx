// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Git Sync — Storage tab.
 *
 * Configure storage limits for git mirror repositories with server-schema
 * bounds validation and monitor live usage from `getGitSyncStorageUsageQuery`.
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
import { useCallback, useMemo, useState } from "react";

import { SizeUnitInput } from "../../components/shared/size-unit-input";
import { useQuery } from "../../use-query";
import { ConfigTextField } from "../settings/config-form-fields";
import { ConfigPageSaveButtons } from "../settings/config-page-save-buttons";
import { buildSchemaFieldMap } from "../settings/schema-utils";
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

function validateStorageBounds(
  mb: number | null,
  min: number | undefined,
  max: number | undefined,
  i18n: ReturnType<typeof useI18n>,
): string | undefined {
  if (mb === null || !Number.isFinite(mb)) return undefined;
  if (min !== undefined && mb < min) {
    return i18n.t("admin.config.validation.minValue", { min });
  }
  if (max !== undefined && mb > max) {
    return i18n.t("admin.config.validation.maxValue", { max });
  }
  return undefined;
}

// ---------------------------------------------------------------------------
// Field Definitions
// ---------------------------------------------------------------------------

type StorageFieldKey =
  "repo_base_dir" | "max_mirror_storage_mb" | "min_free_disk_mb";

interface StorageField {
  key: StorageFieldKey;
  type: "Number" | "String";
  suffix?: string;
  /** When true, render a SizeUnitInput with MB/GB toggle instead of plain config form field */
  useSizeUnit?: boolean;
  allowGb?: boolean;
}

const STORAGE_FIELD_LABELS = {
  repo_base_dir: "admin.git-sync.storage.field.repo-base-dir.label",
  max_mirror_storage_mb:
    "admin.git-sync.storage.field.max-mirror-storage.label",
  min_free_disk_mb: "admin.git-sync.storage.field.min-free-disk.label",
} as const;

const STORAGE_FIELD_DESCRIPTIONS = {
  repo_base_dir: "admin.git-sync.storage.field.repo-base-dir.desc",
  max_mirror_storage_mb: "admin.git-sync.storage.field.max-mirror-storage.desc",
  min_free_disk_mb: "admin.git-sync.storage.field.min-free-disk.desc",
} as const;

const STORAGE_FIELDS: StorageField[] = [
  {
    key: "repo_base_dir",
    type: "String",
  },
  {
    key: "max_mirror_storage_mb",
    type: "Number",
    useSizeUnit: true,
    allowGb: true,
  },
  {
    key: "min_free_disk_mb",
    type: "Number",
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
  schema,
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
  const schemaFieldMap = useMemo(
    () => buildSchemaFieldMap(schema, module),
    [schema],
  );
  const [prevVersion, setPrevVersion] = useState(version);
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  if (prevVersion !== version) {
    setPrevVersion(version);
    setFieldErrors({});
  }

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

  const sizeFieldBoundErrors = useMemo(() => {
    const errors: Record<string, string> = {};
    for (const field of STORAGE_FIELDS) {
      if (!field.useSizeUnit) continue;
      const currentValue = sourceConfig?.[field.key];
      const mbValue =
        currentValue !== undefined && currentValue !== null
          ? Number(currentValue)
          : null;
      const schemaField = schemaFieldMap[field.key];
      const error = validateStorageBounds(
        mbValue,
        schemaField?.min ?? undefined,
        schemaField?.max ?? undefined,
        i18n,
      );
      if (error) {
        errors[`${module}/${field.key}`] = error;
      }
    }
    return errors;
  }, [i18n, module, schemaFieldMap, sourceConfig]);

  const hasErrors =
    Object.keys(fieldErrors).length > 0 ||
    Object.keys(sizeFieldBoundErrors).length > 0 ||
    STORAGE_FIELD_KEYS.some((key) =>
      Boolean(fieldErrorsByPath[`${module}/${key}`]?.message),
    );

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
            const schemaField = schemaFieldMap[field.key];
            const fieldError = fieldErrorsByPath[fieldPath]?.message;
            if (field.useSizeUnit) {
              const mbValue =
                currentValue !== undefined && currentValue !== null
                  ? Number(currentValue)
                  : null;
              const min = schemaField?.min ?? undefined;
              const max = schemaField?.max ?? undefined;
              const resolvedError =
                fieldError ??
                fieldErrors[fieldPath] ??
                sizeFieldBoundErrors[fieldPath];
              const label = i18n.t(STORAGE_FIELD_LABELS[field.key]);
              const desc = i18n.t(STORAGE_FIELD_DESCRIPTIONS[field.key]);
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
                    onChange={(mb) => {
                      onFieldErrorChange(
                        fieldPath,
                        validateStorageBounds(mb, min, max, i18n),
                      );
                      onUpdate(fieldPath, mb);
                    }}
                    allowGb={field.allowGb}
                    disabled={!fieldState?.editable}
                    error={Boolean(resolvedError)}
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
                  {resolvedError ? (
                    <ErrorMessage>{resolvedError}</ErrorMessage>
                  ) : null}
                </SettingsField>
              );
            }
            return (
              <ConfigTextField
                key={fieldPath}
                field={fieldPath}
                label={STORAGE_FIELD_LABELS[field.key]}
                desc={i18n.t(STORAGE_FIELD_DESCRIPTIONS[field.key])}
                defaultValue={currentValue}
                onChange={onUpdate}
                error={fieldError}
                onErrorChange={onFieldErrorChange}
                disabled={!fieldState?.editable}
                databaseWritable={
                  fieldState?.databaseWritable ?? schemaField?.databaseWritable
                }
                provenance={fieldState?.winningSource}
                restartRequired={Boolean(
                  fieldState?.requiresRestart || schemaField?.restart_required,
                )}
              />
            );
          })}
        </SimpleGrid>
      </Stack>
      <ConfigPageSaveButtons
        dirty={dirty}
        hasFieldError={hasErrors}
        saving={saving}
        onReset={() => {
          setFieldErrors({});
          onResetGroup(module);
        }}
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
