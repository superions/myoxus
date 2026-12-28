// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Git Sync — Policy tab.
 *
 * Manages three admin-configurable groups for Git Sync:
 *
 * 1. **Sync & Remote Policy**: enabled switch, allowed directions, allowed
 *    auth methods, host restrictions, default branch, SSH host-key policy, and
 *    HTTPS verification policy.
 *
 * 2. **File Handling Defaults**: inheritable server-wide defaults for
 *    standalone Office and binary files, plus the workspace override lock.
 *
 * 3. **MIME Policy**: allowlist/blocklist and `strict`/`warn` enforcement
 *    shared across Git Sync files and workspace uploads.
 */
import { useI18n } from "@myoxus/i18n";
import { ROUTES } from "@myoxus/routes";
import {
  InlineLink,
  notify,
  SettingsField,
  SettingsHeadingGroup,
  SettingsNotice,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsStatusText,
  SimpleGrid,
  Stack,
  TagsInput,
} from "@myoxus/ui-facade";
import { useCallback, useMemo, useState } from "react";

import { ALL_CONFIG_DESCRIPTORS } from "../settings/config";
import {
  ConfigBooleanField,
  ConfigCheckboxGroupField,
  ConfigSelectField,
  ConfigTextField,
} from "../settings/config-form-fields";
import { ConfigPageSaveButtons } from "../settings/config-page-save-buttons";
import { buildSchemaFieldMap } from "../settings/schema-utils";
import { isFieldSetDirty } from "../settings/utils";
import { POLICY_FIELD_KEYS } from "./field-keys";
import type { GitSyncTabProps } from "./index";
import {
  MIME_ALLOWLIST_SUGGESTIONS,
  MimePolicySection,
} from "./mime-policy-section";
import { SshHostKeysSection } from "./ssh-host-keys-section";

export { MIME_ALLOWLIST_SUGGESTIONS };

// ---------------------------------------------------------------------------
// Chip input helpers
// ---------------------------------------------------------------------------

interface StringArrayFieldProps {
  fieldPath: string;
  label: string;
  desc: string;
  value: string[];
  onChange: (path: string, newValue: string[]) => void;
  placeholder?: string;
  removeLabel: (item: string) => string;
  disabled?: boolean;
  provenance?: string;
  error?: string;
}

function StringArrayField({
  fieldPath,
  label,
  desc,
  value,
  onChange,
  placeholder = "",
  removeLabel,
  disabled = false,
  provenance,
  error,
}: StringArrayFieldProps) {
  const i18n = useI18n();
  const chips = useMemo(() => (Array.isArray(value) ? value : []), [value]);
  const inputId = `string-chip-input-${fieldPath.replaceAll("/", "-")}`;
  const descriptionNode =
    desc || (disabled && provenance) ? (
      <Stack gap="2xs">
        {desc ? <span>{desc}</span> : null}
        {disabled && provenance ? (
          <SettingsStatusText>
            {i18n.t("admin.config.provenance.read-only", {
              source: provenance,
            })}
          </SettingsStatusText>
        ) : null}
      </Stack>
    ) : undefined;
  return (
    <SettingsField
      label={label}
      labelFor={inputId}
      description={descriptionNode}
      disabled={disabled}
      data-testid={"string-chip-input-" + fieldPath}
    >
      <TagsInput
        id={inputId}
        aria-label={label}
        value={chips}
        data-testid={"input-" + fieldPath}
        placeholder={placeholder}
        disabled={disabled}
        removeLabel={removeLabel}
        acceptValueOnBlur={false}
        error={error}
        isDuplicate={(candidate, values) => values.includes(candidate)}
        onChange={(values) => onChange(fieldPath, values)}
      />
    </SettingsField>
  );
}

// ---------------------------------------------------------------------------
// Field definitions
// ---------------------------------------------------------------------------

type PolicyField =
  | string
  | {
      key: string;
      type?: "Boolean" | "CheckboxGroup" | "ChipInput" | "Enum";
      options?: string[];
      labelGroup?:
        | "direction"
        | "auth"
        | "ssh"
        | "https"
        | "officeMode"
        | "standaloneMode";
      sub?: string;
    };

const POLICY_CAPABILITY_FIELDS: PolicyField[] = [
  "enabled",
  "auto_sync_allowed",
  {
    key: "allowed_directions",
    type: "CheckboxGroup",
    options: ["bidirectional", "myoxus_to_git", "git_to_myoxus"],
    labelGroup: "direction",
  },
  {
    key: "allowed_auth_methods",
    type: "CheckboxGroup",
    options: ["https_token", "https_password", "ssh_key"],
    labelGroup: "auth",
  },
  "webhook_allowed",
];

const POLICY_REMOTE_FIELDS: PolicyField[] = [
  {
    key: "allowed_hosts",
    type: "ChipInput",
  },
  "default_branch",
  {
    key: "ssh_host_key_policy",
    type: "Enum",
    options: ["accept_new", "strict", "insecure_no_verify"],
    labelGroup: "ssh",
  },
  {
    key: "https_certificate_policy",
    type: "Enum",
    options: ["strict", "insecure_no_verify"],
    labelGroup: "https",
  },
];

const POLICY_FILE_HANDLING_FIELDS: PolicyField[] = [
  {
    key: "default_office_sync_mode",
    type: "Enum",
    options: ["convert_documents_only", "convert_all", "attachment_page"],
    labelGroup: "officeMode",
  },
  {
    key: "default_standalone_file_mode",
    type: "Enum",
    options: ["attachment_pages", "documents_only", "raw_files"],
    labelGroup: "standaloneMode",
  },
  {
    key: "allow_workspace_file_handling_override",
    type: "Boolean",
  },
];

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export function PolicyTab({
  appConfig,
  patchedAppConfig,
  schema,
  onUpdate,
  onSaveGroup,
  onSaveField,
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
    POLICY_FIELD_KEYS,
    isGroupDirty(module),
  );
  const saving = isGroupSaving(module);
  const sourceConfig = patchedAppConfig[module] ?? appConfig[module];
  const version = getGroupVersion(module);
  const schemaFieldMap = useMemo(
    () => buildSchemaFieldMap(schema, module),
    [schema],
  );

  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const allowed_hosts = Array.isArray(sourceConfig?.allowed_hosts)
    ? sourceConfig.allowed_hosts.filter(
        (host: unknown): host is string =>
          typeof host === "string" && host.trim().length > 0,
      )
    : [];
  const mimeAllowlist: string[] = Array.isArray(
    sourceConfig?.mime_allowlist_admin,
  )
    ? (sourceConfig.mime_allowlist_admin as string[])
    : [];
  const mimeBlocklist: string[] = Array.isArray(
    sourceConfig?.mime_blocklist_admin,
  )
    ? (sourceConfig.mime_blocklist_admin as string[])
    : [];
  const allowBlockConflict = mimeAllowlist.filter((mime) =>
    mimeBlocklist.includes(mime),
  );
  const httpsVerificationDisabled =
    sourceConfig?.https_certificate_policy === "insecure_no_verify";
  const httpsAllowedHostsMissing =
    httpsVerificationDisabled && allowed_hosts.length === 0;
  const hasErrors =
    Object.keys(fieldErrors).length > 0 ||
    httpsAllowedHostsMissing ||
    allowBlockConflict.length > 0;
  const removeLabel = useCallback(
    (item: string) =>
      i18n.t("admin.git-sync.chip.remove", {
        item,
      }),
    [i18n],
  );
  const optionLabels = useMemo(
    () => ({
      direction: {
        bidirectional: i18n.t("admin.git-sync.policy.direction.bidirectional"),
        myoxus_to_git: i18n.t("admin.git-sync.policy.direction.myoxus_to_git"),
        git_to_myoxus: i18n.t("admin.git-sync.policy.direction.git_to_myoxus"),
      },
      auth: {
        https_token: i18n.t("admin.git-sync.policy.auth.https_token"),
        https_password: i18n.t("admin.git-sync.policy.auth.https_password"),
        ssh_key: i18n.t("admin.git-sync.policy.auth.ssh_key"),
      },
      ssh: {
        accept_new: i18n.t(
          "admin.git-sync.policy.ssh-host-key-policy.accept_new",
        ),
        strict: i18n.t("admin.git-sync.policy.ssh-host-key-policy.strict"),
        insecure_no_verify: i18n.t(
          "admin.git-sync.policy.ssh-host-key-policy.insecure_no_verify",
        ),
      },
      https: {
        strict: i18n.t("admin.git-sync.policy.https-certificate-policy.strict"),
        insecure_no_verify: i18n.t(
          "admin.git-sync.policy.https-certificate-policy.insecure_no_verify",
        ),
      },
      officeMode: {
        convert_documents_only: i18n.t(
          "com.myoxus.integration.git-sync.office-mode.convert-documents-only",
        ),
        convert_all: i18n.t(
          "com.myoxus.integration.git-sync.office-mode.convert-all",
        ),
        attachment_page: i18n.t(
          "com.myoxus.integration.git-sync.office-mode.attachment-page",
        ),
      },
      standaloneMode: {
        attachment_pages: i18n.t(
          "com.myoxus.integration.git-sync.standalone-mode.attachment-pages",
        ),
        documents_only: i18n.t(
          "com.myoxus.integration.git-sync.standalone-mode.documents-only",
        ),
        raw_files: i18n.t(
          "com.myoxus.integration.git-sync.standalone-mode.raw-files",
        ),
      },
      mimeValidation: {
        strict: i18n.t("admin.git-sync.mime-validation-mode.strict"),
        warn: i18n.t("admin.git-sync.mime-validation-mode.warn"),
      },
    }),
    [i18n],
  );
  const policyLabels = useMemo(
    () => ({
      enabled: i18n.t("admin.git-sync.policy.enabled.label"),
      allowed_directions: i18n.t(
        "admin.git-sync.policy.allowed-directions.label",
      ),
      allowed_auth_methods: i18n.t(
        "admin.git-sync.policy.allowed-auth-methods.label",
      ),
      default_branch: i18n.t("admin.git-sync.policy.default-branch.label"),
      auto_sync_allowed: i18n.t(
        "admin.git-sync.policy.auto-sync-allowed.label",
      ),
      webhook_allowed: i18n.t("admin.git-sync.policy.webhook-allowed.label"),
      ssh_host_key_policy: i18n.t(
        "admin.git-sync.policy.ssh-host-key-policy.label",
      ),
      https_certificate_policy: i18n.t(
        "admin.git-sync.policy.https-certificate-policy.label",
      ),
      default_office_sync_mode: i18n.t(
        "admin.git-sync.policy.default-office-sync-mode.label",
      ),
      default_standalone_file_mode: i18n.t(
        "admin.git-sync.policy.default-standalone-file-mode.label",
      ),
      allow_workspace_file_handling_override: i18n.t(
        "admin.git-sync.policy.allow-workspace-file-handling-override.label",
      ),
    }),
    [i18n],
  );
  const policyDescriptions = useMemo(
    () => ({
      enabled: i18n.t("admin.git-sync.policy.enabled.desc"),
      allowed_directions: i18n.t(
        "admin.git-sync.policy.allowed-directions.desc",
      ),
      allowed_auth_methods: i18n.t(
        "admin.git-sync.policy.allowed-auth-methods.desc",
      ),
      default_branch: i18n.t("admin.git-sync.policy.default-branch.desc"),
      auto_sync_allowed: i18n.t("admin.git-sync.policy.auto-sync-allowed.desc"),
      webhook_allowed: i18n.t("admin.git-sync.policy.webhook-allowed.desc"),
      ssh_host_key_policy: i18n.t(
        "admin.git-sync.policy.ssh-host-key-policy.desc",
      ),
      https_certificate_policy: i18n.t(
        "admin.git-sync.policy.https-certificate-policy.desc",
      ),
      default_office_sync_mode: i18n.t(
        "admin.config.gitSync.defaultOfficeSyncMode.desc",
      ),
      default_standalone_file_mode: i18n.t(
        "admin.config.gitSync.defaultStandaloneFileMode.desc",
      ),
      allow_workspace_file_handling_override: i18n.t(
        "admin.config.gitSync.allowWorkspaceFileHandlingOverride.desc",
      ),
    }),
    [i18n],
  );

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

  const renderPolicyField = (field: PolicyField) => {
    if (typeof field !== "string" && field.type === "ChipInput") {
      const descriptor = ALL_CONFIG_DESCRIPTORS[module]?.[field.key];
      if (!descriptor) return null;
      const fieldPath = `${module}/${field.key}`;
      const fieldState = configFieldStates[`${module}.${field.key}`];
      const rawValue = sourceConfig?.[field.key];
      const chipValue: string[] = Array.isArray(rawValue)
        ? (rawValue as string[])
        : [];
      return (
        <StringArrayField
          key={fieldPath}
          fieldPath={fieldPath}
          label={i18n.t("admin.git-sync.policy.allowed-hosts.label")}
          desc={i18n.t("admin.git-sync.policy.allowed-hosts.desc")}
          value={chipValue}
          onChange={onUpdate}
          placeholder={i18n.t(
            "admin.git-sync.policy.allowed-hosts.placeholder",
          )}
          removeLabel={removeLabel}
          disabled={!fieldState?.editable}
          provenance={fieldState?.winningSource}
          error={fieldErrorsByPath[fieldPath]?.message}
        />
      );
    }

    const key = typeof field === "string" ? field : field.key;
    const descriptor = ALL_CONFIG_DESCRIPTORS[module]?.[key];
    if (!descriptor) return null;
    const schemaField = schemaFieldMap[key];
    const fieldState = configFieldStates[`${module}.${key}`];
    const fieldPath = `${module}/${key}${
      typeof field !== "string" && field.sub ? `/${field.sub}` : ""
    }`;
    const label = policyLabels[key as keyof typeof policyLabels];
    const desc =
      policyDescriptions[key as keyof typeof policyDescriptions] ??
      descriptor.desc;
    const commonProps = {
      field: fieldPath,
      label,
      desc,
      defaultValue: sourceConfig?.[key],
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
    if (
      (typeof field !== "string" && field.type === "Boolean") ||
      (typeof field === "string" && schemaField?.valueType === "Boolean")
    ) {
      const isImmediate = Boolean(schemaField?.immediate_apply);
      return (
        <ConfigBooleanField
          key={fieldPath}
          {...commonProps}
          immediateApply={isImmediate}
          onSave={isImmediate ? onSaveField : undefined}
        />
      );
    }
    if (typeof field === "string") {
      return (
        <ConfigTextField
          key={fieldPath}
          {...commonProps}
          sensitive={Boolean(schemaField?.sensitive)}
        />
      );
    }
    if (field.type === "CheckboxGroup") {
      return (
        <ConfigCheckboxGroupField
          key={fieldPath}
          {...commonProps}
          options={field.options ?? []}
          labels={field.labelGroup ? optionLabels[field.labelGroup] : undefined}
        />
      );
    }
    if (field.type === "Enum") {
      return (
        <ConfigSelectField
          key={fieldPath}
          {...commonProps}
          options={field.options ?? []}
          labels={field.labelGroup ? optionLabels[field.labelGroup] : undefined}
        />
      );
    }
    return null;
  };

  return (
    <>
      <Stack component="section">
        <SettingsHeadingGroup>
          <SettingsSectionHeading level={2}>
            {i18n.t("admin.git-sync.policy.title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.git-sync.policy.description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>
        <SimpleGrid cols={2} key={`${module}-capabilities-${version}`}>
          {POLICY_CAPABILITY_FIELDS.map(renderPolicyField)}
        </SimpleGrid>
      </Stack>

      <Stack component="section">
        <SettingsHeadingGroup>
          <SettingsSectionHeading level={2}>
            {i18n.t("admin.git-sync.policy.remote.title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.git-sync.policy.remote.description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>
        <SimpleGrid cols={2} key={`${module}-remote-${version}`}>
          {POLICY_REMOTE_FIELDS.map(renderPolicyField)}
        </SimpleGrid>
        <InlineLink
          href={`${globalThis.environment?.subPath?.replace(/\/+$/, "") ?? ""}${ROUTES.admin.security}?tab=auth#global-tls`}
        >
          {i18n.t("admin.security.tls.title")}
        </InlineLink>
        {sourceConfig?.ssh_host_key_policy === "insecure_no_verify" ? (
          <SettingsNotice tone="warning">
            {i18n.t(
              "admin.git-sync.policy.ssh-host-key-policy.insecure-warning",
            )}
          </SettingsNotice>
        ) : (
          <SettingsNotice tone="info">
            {i18n.t(
              "admin.git-sync.policy.ssh-host-key-policy.accept-new-note",
            )}
          </SettingsNotice>
        )}

        {httpsVerificationDisabled ? (
          <SettingsNotice tone="warning">
            {httpsAllowedHostsMissing
              ? i18n.t(
                  "admin.git-sync.policy.https-certificate-policy.hosts-required",
                )
              : i18n.t(
                  "admin.git-sync.policy.https-certificate-policy.insecure-warning",
                )}
          </SettingsNotice>
        ) : (
          <SettingsNotice tone="info">
            {i18n.t(
              "admin.git-sync.policy.https-certificate-policy.strict-note",
            )}
          </SettingsNotice>
        )}
      </Stack>

      <Stack component="section">
        <SettingsHeadingGroup>
          <SettingsSectionHeading level={2}>
            {i18n.t("admin.git-sync.policy.file-handling.title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.git-sync.policy.file-handling.description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>
        <SimpleGrid cols={2} key={`${module}-file-handling-${version}`}>
          {POLICY_FILE_HANDLING_FIELDS.map(renderPolicyField)}
        </SimpleGrid>
      </Stack>

      <MimePolicySection
        module={module}
        version={version}
        sourceConfig={sourceConfig}
        schemaFieldMap={schemaFieldMap}
        configFieldStates={configFieldStates}
        fieldErrorsByPath={fieldErrorsByPath}
        mimeValidationLabels={optionLabels.mimeValidation}
        removeLabel={removeLabel}
        onUpdate={onUpdate}
        onFieldErrorChange={onFieldErrorChange}
      />

      <SshHostKeysSection />

      <ConfigPageSaveButtons
        dirty={dirty}
        hasFieldError={hasErrors}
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
