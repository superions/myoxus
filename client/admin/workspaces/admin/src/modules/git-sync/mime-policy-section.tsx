// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  SettingsHeadingGroup,
  SettingsNotice,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsStatusText,
  SimpleGrid,
  Stack,
  TagsInput,
} from "@myoxus/ui-facade";
import { useEffect, useMemo, useState } from "react";

import { ALL_CONFIG_DESCRIPTORS } from "../settings/config";
import { ConfigSelectField } from "../settings/config-form-fields";
import type { AdminConfigSchemaField } from "../settings/schema-utils";
import type { AdminConfigFieldState } from "../settings/use-admin-config-contract";

/**
 * Curated MIME-type allowlist suggestions covering all 39 server defaults
 * (`default_git_mime_allowlist_admin`) plus common web/code text formats.
 */
export const MIME_ALLOWLIST_SUGGESTIONS = [
  "image/png",
  "image/svg+xml",
  "image/jpeg",
  "image/gif",
  "image/webp",
  "application/pdf",
  "text/markdown",
  "text/plain",
  "text/csv",
  "application/json",
  "application/yaml",
  "text/yaml",
  "application/xml",
  "text/xml",
  "text/html",
  "text/css",
  "application/javascript",
  "application/typescript",
  "application/zip",
  "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  "application/vnd.openxmlformats-officedocument.presentationml.presentation",
  "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  "application/vnd.ms-excel",
  "application/vnd.oasis.opendocument.text",
  "application/vnd.oasis.opendocument.text-flat-xml",
  "application/vnd.oasis.opendocument.spreadsheet",
  "application/vnd.oasis.opendocument.presentation",
  "application/msword",
  "application/vnd.ms-powerpoint",
  "application/rtf",
  "text/rtf",
  "audio/mpeg",
  "audio/wav",
  "audio/ogg",
  "audio/mp4",
  "audio/flac",
  "audio/webm",
  "audio/aac",
  "audio/opus",
  "video/mp4",
  "video/webm",
  "video/quicktime",
  "video/ogg",
];

const MIME_BLOCKLIST_SUGGESTIONS = [
  "application/x-executable",
  "application/x-msdownload",
  "application/x-shellscript",
  "application/octet-stream",
  "application/x-sh",
  "application/x-bat",
  "application/x-msdos-program",
];

const MIME_PATTERN =
  /^[a-zA-Z0-9][a-zA-Z0-9!#$&\-^_]*\/[a-zA-Z0-9][a-zA-Z0-9!#$&\-+.^_]*$/;

const MIME_VALIDATION_OPTIONS = ["strict", "warn"];

interface MimePolicyFieldProps {
  fieldPath: string;
  label: string;
  desc: string;
  value: string[];
  onChange: (path: string, newValue: string[]) => void;
  suggestions: string[];
  conflictItems?: string[];
  placeholder: string;
  invalidMessage: string;
  conflictMessage: string;
  removeLabel: (item: string) => string;
  disabled?: boolean;
  provenance?: string;
  error?: string;
  onDraftErrorChange?: (fieldPath: string, error?: string) => void;
}

function MimePolicyField({
  fieldPath,
  label,
  desc,
  value,
  onChange,
  suggestions,
  conflictItems = [],
  placeholder,
  invalidMessage,
  conflictMessage,
  removeLabel,
  disabled = false,
  provenance,
  error,
  onDraftErrorChange,
}: MimePolicyFieldProps) {
  const i18n = useI18n();
  const chips = useMemo(() => (Array.isArray(value) ? value : []), [value]);
  const [inputValue, setInputValue] = useState("");
  const invalid =
    inputValue.trim() !== "" && !MIME_PATTERN.test(inputValue.trim());
  const draftError = invalid ? invalidMessage : undefined;

  useEffect(() => {
    onDraftErrorChange?.(fieldPath, draftError);
  }, [draftError, fieldPath, onDraftErrorChange]);

  useEffect(() => {
    return () => {
      onDraftErrorChange?.(fieldPath, undefined);
    };
  }, [fieldPath, onDraftErrorChange]);

  return (
    <Stack data-testid={"mime-chip-input-" + fieldPath}>
      <TagsInput
        label={label}
        description={desc}
        value={chips}
        data-testid={"input-" + fieldPath}
        placeholder={placeholder}
        disabled={disabled}
        removeLabel={removeLabel}
        acceptValueOnBlur={false}
        data={suggestions}
        searchValue={inputValue}
        onSearchChange={setInputValue}
        error={draftError ?? error}
        isDuplicate={(candidate, values) =>
          values.includes(candidate.trim().toLowerCase())
        }
        onChange={(values) =>
          onChange(
            fieldPath,
            Array.from(
              new Set(values.map((item) => item.trim().toLowerCase())),
            ),
          )
        }
      />
      {conflictItems.length > 0 ? (
        <SettingsNotice
          tone="error"
          data-testid={"conflict-warning-" + fieldPath}
        >
          {conflictMessage}
        </SettingsNotice>
      ) : null}
      {disabled && provenance ? (
        <SettingsStatusText>
          {i18n.t("admin.config.provenance.read-only", { source: provenance })}
        </SettingsStatusText>
      ) : null}
    </Stack>
  );
}

export interface MimePolicySectionProps {
  module: string;
  version: number;
  sourceConfig?: Record<string, unknown>;
  schemaFieldMap: Record<string, AdminConfigSchemaField>;
  configFieldStates: Record<string, AdminConfigFieldState>;
  fieldErrorsByPath: Record<string, { message: string }>;
  mimeValidationLabels: Record<string, string>;
  removeLabel: (item: string) => string;
  onUpdate: (path: string, value: unknown) => void;
  onFieldErrorChange: (field: string, error?: string) => void;
}

/**
 * Shared MIME allowlist, blocklist, and validation-mode section extracted from
 * `PolicyTab`. Remounts its grid on `version` changes so Reset clears stale
 * unsubmitted drafts and reports draft validation errors back to `PolicyTab`.
 */
export function MimePolicySection({
  module,
  version,
  sourceConfig,
  schemaFieldMap,
  configFieldStates,
  fieldErrorsByPath,
  mimeValidationLabels,
  removeLabel,
  onUpdate,
  onFieldErrorChange,
}: MimePolicySectionProps) {
  const i18n = useI18n();
  const allowlist: string[] = Array.isArray(sourceConfig?.mime_allowlist_admin)
    ? (sourceConfig.mime_allowlist_admin as string[])
    : [];
  const blocklist: string[] = Array.isArray(sourceConfig?.mime_blocklist_admin)
    ? (sourceConfig.mime_blocklist_admin as string[])
    : [];
  const allowBlockConflict = allowlist.filter((mime) =>
    blocklist.includes(mime),
  );
  const blockAllowConflict = blocklist.filter((mime) =>
    allowlist.includes(mime),
  );
  const allowPath = `${module}/mime_allowlist_admin`;
  const blockPath = `${module}/mime_blocklist_admin`;
  const allowState = configFieldStates[`${module}.mime_allowlist_admin`];
  const blockState = configFieldStates[`${module}.mime_blocklist_admin`];

  const validationDescriptor =
    ALL_CONFIG_DESCRIPTORS[module]?.["mime_validation_mode"];
  const validationState = configFieldStates[`${module}.mime_validation_mode`];
  const validationSchemaField = schemaFieldMap["mime_validation_mode"];

  return (
    <Stack component="section">
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={3}>
          {i18n.t("admin.git-sync.mime-policy")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.git-sync.mime-policy.desc")}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      <SettingsNotice tone="info" data-testid="git-sync-mime-scope-notice">
        {i18n.t("admin.git-sync.mime-policy.scope-notice")}
      </SettingsNotice>
      <SimpleGrid cols={2} key={`${module}-mime-${version}`}>
        <MimePolicyField
          fieldPath={allowPath}
          label={i18n.t("admin.git-sync.mime-allowlist")}
          desc={i18n.t("admin.git-sync.mime-allowlist.desc")}
          value={allowlist}
          onChange={onUpdate}
          suggestions={MIME_ALLOWLIST_SUGGESTIONS}
          conflictItems={allowBlockConflict}
          placeholder={i18n.t("admin.git-sync.mime-input.placeholder")}
          invalidMessage={i18n.t("admin.git-sync.mime-input.invalid")}
          conflictMessage={i18n.t("admin.git-sync.mime-input.conflict", {
            items: allowBlockConflict.join(", "),
          })}
          removeLabel={removeLabel}
          disabled={!allowState?.editable}
          provenance={allowState?.winningSource}
          error={fieldErrorsByPath[allowPath]?.message}
          onDraftErrorChange={onFieldErrorChange}
        />
        <MimePolicyField
          fieldPath={blockPath}
          label={i18n.t("admin.git-sync.mime-blocklist")}
          desc={i18n.t("admin.git-sync.mime-blocklist.desc")}
          value={blocklist}
          onChange={onUpdate}
          suggestions={MIME_BLOCKLIST_SUGGESTIONS}
          conflictItems={blockAllowConflict}
          placeholder={i18n.t("admin.git-sync.mime-input.placeholder")}
          invalidMessage={i18n.t("admin.git-sync.mime-input.invalid")}
          conflictMessage={i18n.t("admin.git-sync.mime-input.conflict", {
            items: blockAllowConflict.join(", "),
          })}
          removeLabel={removeLabel}
          disabled={!blockState?.editable}
          provenance={blockState?.winningSource}
          error={fieldErrorsByPath[blockPath]?.message}
          onDraftErrorChange={onFieldErrorChange}
        />
        {validationDescriptor ? (
          <ConfigSelectField
            key={`${module}/mime_validation_mode`}
            field={`${module}/mime_validation_mode`}
            label="admin.git-sync.mime-validation-mode.label"
            desc={i18n.t("admin.git-sync.mime-validation-mode.desc")}
            options={MIME_VALIDATION_OPTIONS}
            labels={mimeValidationLabels}
            defaultValue={sourceConfig?.["mime_validation_mode"]}
            onChange={onUpdate}
            error={fieldErrorsByPath[`${module}/mime_validation_mode`]?.message}
            onErrorChange={onFieldErrorChange}
            disabled={!validationState?.editable}
            databaseWritable={
              validationState?.databaseWritable ??
              validationSchemaField?.databaseWritable
            }
            provenance={validationState?.winningSource}
            restartRequired={Boolean(
              validationState?.requiresRestart ||
              validationSchemaField?.restart_required,
            )}
          />
        ) : null}
      </SimpleGrid>
    </Stack>
  );
}
