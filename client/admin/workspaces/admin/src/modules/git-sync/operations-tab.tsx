// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Git Sync — Operations tab.
 *
 * Tune timeouts, retention, retry behaviour, and conversion thresholds for the
 * Git Sync engine with server-schema numeric bounds and save-blocking client
 * validation.
 */
import { useI18n } from "@myoxus/i18n";
import {
  notify,
  SimpleGrid,
  Stack,
  SettingsHeadingGroup,
  SettingsSectionHeading,
  SettingsSectionDescription,
} from "@myoxus/ui-facade";
import { useCallback, useMemo, useState } from "react";

import {
  ConfigNumberField,
  ConfigTextField,
} from "../settings/config-form-fields";
import { ConfigPageSaveButtons } from "../settings/config-page-save-buttons";
import { buildSchemaFieldMap } from "../settings/schema-utils";
import { isFieldSetDirty } from "../settings/utils";
import { OPERATIONS_FIELD_KEYS } from "./field-keys";
import type { GitSyncTabProps } from "./index";

// ---------------------------------------------------------------------------
// Field Definitions
// ---------------------------------------------------------------------------

interface OperationField {
  key: string;
  type: "Number" | "String";
  labelKey: string;
  descKey: string;
  suffix?: string;
}

interface OperationGroup {
  key: string;
  titleKey: string;
  descriptionKey: string;
  fields: OperationField[];
}

const OPERATION_GROUPS: OperationGroup[] = [
  {
    key: "runtime",
    titleKey: "admin.git-sync.operations.title",
    descriptionKey: "admin.git-sync.operations.description",
    fields: [
      {
        key: "network_timeout_secs",
        type: "Number",
        labelKey: "admin.git-sync.operations.field.network-timeout.label",
        descKey: "admin.git-sync.operations.field.network-timeout.desc",
        suffix: "s",
      },
      {
        key: "local_timeout_secs",
        type: "Number",
        labelKey: "admin.git-sync.operations.field.local-timeout.label",
        descKey: "admin.git-sync.operations.field.local-timeout.desc",
        suffix: "s",
      },
      {
        key: "lock_ttl_seconds",
        type: "Number",
        labelKey: "admin.git-sync.operations.field.lock-ttl.label",
        descKey: "admin.git-sync.operations.field.lock-ttl.desc",
        suffix: "s",
      },
      {
        key: "retention_days",
        type: "Number",
        labelKey: "admin.git-sync.operations.field.retention-days.label",
        descKey: "admin.git-sync.operations.field.retention-days.desc",
        suffix: "d",
      },
    ],
  },
  {
    key: "repository",
    titleKey: "admin.git-sync.operations.repository.title",
    descriptionKey: "admin.git-sync.operations.repository.description",
    fields: [
      {
        key: "clone_depth",
        type: "Number",
        labelKey: "admin.git-sync.operations.field.clone-depth.label",
        descKey: "admin.git-sync.operations.field.clone-depth.desc",
      },
      {
        key: "push_max_retries",
        type: "Number",
        labelKey: "admin.git-sync.operations.field.push-max-retries.label",
        descKey: "admin.git-sync.operations.field.push-max-retries.desc",
      },
      {
        key: "commit_author_name",
        type: "String",
        labelKey: "admin.git-sync.operations.field.commit-author-name.label",
        descKey: "admin.git-sync.operations.field.commit-author-name.desc",
      },
      {
        key: "commit_author_email",
        type: "String",
        labelKey: "admin.git-sync.operations.field.commit-author-email.label",
        descKey: "admin.git-sync.operations.field.commit-author-email.desc",
      },
    ],
  },
  {
    key: "conversion",
    titleKey: "admin.git-sync.operations.conversion.title",
    descriptionKey: "admin.git-sync.operations.conversion.description",
    fields: [
      {
        key: "parallel_conversion_threshold",
        type: "Number",
        labelKey:
          "admin.git-sync.operations.field.parallel-conversion-threshold.label",
        descKey:
          "admin.git-sync.operations.field.parallel-conversion-threshold.desc",
      },
      {
        key: "max_docs_per_sync",
        type: "Number",
        labelKey: "admin.git-sync.operations.field.max-docs-per-sync.label",
        descKey: "admin.git-sync.operations.field.max-docs-per-sync.desc",
      },
    ],
  },
];

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export function OperationsTab({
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
    OPERATIONS_FIELD_KEYS,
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

  const hasErrors =
    Object.keys(fieldErrors).length > 0 ||
    OPERATIONS_FIELD_KEYS.some((key) =>
      Boolean(fieldErrorsByPath[`${module}/${key}`]?.message),
    );

  return (
    <>
      {OPERATION_GROUPS.map((group) => (
        <Stack key={group.key} component="section">
          <SettingsHeadingGroup>
            <SettingsSectionHeading level={3}>
              {i18n.t(group.titleKey)}
            </SettingsSectionHeading>
            <SettingsSectionDescription>
              {i18n.t(group.descriptionKey)}
            </SettingsSectionDescription>
          </SettingsHeadingGroup>
          <SimpleGrid cols={2} key={`${module}-${group.key}-${version}`}>
            {group.fields.map((field) => {
              const fieldPath = `${module}/${field.key}`;
              const fieldState = configFieldStates[`${module}.${field.key}`];
              const schemaField = schemaFieldMap[field.key];
              const commonProps = {
                field: fieldPath,
                label: field.labelKey,
                desc: i18n.t(field.descKey),
                defaultValue: sourceConfig?.[field.key],
                onChange: onUpdate,
                error: fieldErrorsByPath[fieldPath]?.message,
                onErrorChange: onFieldErrorChange,
                disabled: !fieldState?.editable,
                databaseWritable:
                  fieldState?.databaseWritable ?? schemaField?.databaseWritable,
                provenance: fieldState?.winningSource,
                restartRequired: Boolean(
                  fieldState?.requiresRestart || schemaField?.restart_required,
                ),
              };
              if (field.type === "Number") {
                return (
                  <ConfigNumberField
                    key={fieldPath}
                    {...commonProps}
                    suffix={field.suffix}
                    min={schemaField?.min ?? undefined}
                    max={schemaField?.max ?? undefined}
                    allowDecimal={false}
                  />
                );
              }
              return <ConfigTextField key={fieldPath} {...commonProps} />;
            })}
          </SimpleGrid>
        </Stack>
      ))}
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
