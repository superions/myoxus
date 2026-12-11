/**
 * Template Registry — Settings tab.
 *
 * Controls the shared template root and template registry: enable/disable, import limits,
 * reconciliation mode, and drift scanning.
 */
import { useI18n } from "@myoxus/i18n";
import {
  SettingsDetailHeader,
  SettingsFieldGroup,
  Stack,
} from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

import { ALL_CONFIG_DESCRIPTORS } from "../settings/config";
import {
  ConfigBooleanField,
  ConfigNumberField,
  ConfigSelectField,
  ConfigTextField,
} from "../settings/config-form-fields";
import { ConfigPageSaveButtons } from "../settings/config-page-save-buttons";
import { buildSchemaFieldMap } from "../settings/schema-utils";
import type { TemplateSettingsTabProps } from "./index";

// ---------------------------------------------------------------------------
// Field Definitions
// ---------------------------------------------------------------------------

const RECONCILE_MODE_OPTIONS = [
  "seed_once",
  "managed_until_local_edit",
  "manual_update",
];

const SETTINGS_FIELDS: Array<{
  key: string;
  type?: string;
  label: string;
  options?: string[];
  labelKeys?: Record<string, string>;
  desc?: string;
  suffix?: string;
}> = [
  {
    key: "enabled",
    label: "admin.templates.settings.field.enabled.label",
  },
  {
    key: "import_max_bundle_size_mb",
    label: "admin.templates.settings.field.import-max-bundle-size.label",
    suffix: "MB",
  },
  {
    key: "reconcile_default_mode",
    type: "Enum",
    label: "admin.templates.settings.field.reconcile-default-mode.label",
    options: RECONCILE_MODE_OPTIONS,
    labelKeys: {
      seed_once: "admin.templates.badge.seed-once",
      managed_until_local_edit: "admin.templates.badge.managed",
      manual_update: "admin.templates.badge.manual",
    },
  },
  {
    key: "drift_scan_enabled",
    label: "admin.templates.settings.field.drift-scan-enabled.label",
  },
  {
    key: "drift_scan_interval_seconds",
    label: "admin.templates.settings.field.drift-scan-interval.label",
    suffix: "s",
  },
];

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export function SettingsTab({
  schema,
  appConfig,
  patchedAppConfig,
  onUpdate,
  onSaveGroup,
  onResetGroup,
  isGroupDirty,
  isGroupSaving,
  getGroupVersion,
  fieldErrorsByPath,
}: TemplateSettingsTabProps) {
  const i18n = useI18n();
  const module = "template_registry";
  const dirty = isGroupDirty(module);
  const saving = isGroupSaving(module);
  const sourceConfig = patchedAppConfig[module] ?? appConfig[module];
  const version = getGroupVersion(module);
  const schemaFieldMap = buildSchemaFieldMap(schema, module);

  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const hasErrors = Object.keys(fieldErrors).some((field) =>
    field.startsWith(`${module}/`),
  );
  const rootModule = "templates";
  const rootField = "templates/root_dir";
  const rootSchema = buildSchemaFieldMap(schema, rootModule).root_dir;
  const rootConfig = patchedAppConfig[rootModule] ?? appConfig[rootModule];
  const rootDirty = isGroupDirty(rootModule);
  const rootSaving = isGroupSaving(rootModule);
  const rootHasErrors = Boolean(fieldErrors[rootField]);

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

  return (
    <Stack component="section">
      <SettingsDetailHeader
        title={i18n.t("admin.templates.settings.title")}
        description={i18n.t("admin.templates.settings.description")}
        headingLevel={2}
      />
      <Stack key={`${rootModule}-${getGroupVersion(rootModule)}`}>
        <SettingsFieldGroup>
          <ConfigTextField
            field={rootField}
            label="admin.templates.settings.field.root-dir.label"
            desc={ALL_CONFIG_DESCRIPTORS.templates.root_dir.desc}
            defaultValue={rootConfig?.root_dir}
            onChange={onUpdate}
            error={fieldErrorsByPath[rootField]?.message}
            onErrorChange={onFieldErrorChange}
            sensitive={Boolean(rootSchema?.sensitive)}
            databaseWritable={rootSchema?.databaseWritable}
            restartRequired={Boolean(rootSchema?.restart_required)}
          />
        </SettingsFieldGroup>
      </Stack>
      <Stack key={`${module}-${version}`}>
        <SettingsFieldGroup>
          {SETTINGS_FIELDS.map((field) => {
            const { key } = field;
            const descriptor = ALL_CONFIG_DESCRIPTORS[module]?.[key];
            if (!descriptor) return null;
            const schemaField = schemaFieldMap[key];
            const fieldType = field.type ?? schemaField?.valueType;
            const fieldPath = `${module}/${key}`;
            const commonProps = {
              field: fieldPath,
              label: field.label,
              desc: field.desc ?? descriptor.desc,
              defaultValue: sourceConfig?.[key],
              onChange: onUpdate,
              error: fieldErrorsByPath[fieldPath]?.message,
              onErrorChange: onFieldErrorChange,
              sensitive: Boolean(schemaField?.sensitive),
              databaseWritable: schemaField?.databaseWritable,
              restartRequired: Boolean(schemaField?.restart_required),
            };
            if (fieldType === "Boolean") {
              return <ConfigBooleanField key={fieldPath} {...commonProps} />;
            }
            if (fieldType === "Number") {
              return (
                <ConfigNumberField
                  key={fieldPath}
                  {...commonProps}
                  suffix={field.suffix}
                />
              );
            }
            const labels = field.labelKeys
              ? Object.fromEntries(
                  Object.entries(field.labelKeys).map(([val, k]) => [
                    val,
                    i18n.t(k as never),
                  ]),
                )
              : undefined;
            return (
              <ConfigSelectField
                key={fieldPath}
                {...commonProps}
                options={field.options ?? []}
                labels={labels}
              />
            );
          })}
        </SettingsFieldGroup>

        <ConfigPageSaveButtons
          dirty={rootDirty || dirty}
          hasFieldError={rootHasErrors || hasErrors}
          saving={rootSaving || saving}
          onReset={() => {
            if (rootDirty) onResetGroup(rootModule);
            if (dirty) onResetGroup(module);
          }}
          onSave={() => {
            (async () => {
              if (rootDirty) await onSaveGroup(rootModule);
              if (dirty) await onSaveGroup(module);
            })().catch((err) => {
              console.error(err);
            });
          }}
        />
      </Stack>
    </Stack>
  );
}
