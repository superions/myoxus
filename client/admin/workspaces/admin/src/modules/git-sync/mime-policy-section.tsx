// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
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
import {
  type KeyboardEvent,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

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

/**
 * Matches server `is_valid_mime_pattern` (`type/subtype` or `type/*` wildcards)
 * while rejecting bare wildcard-all patterns, empty segments, and disallowed
 * characters.
 */
const MIME_PATTERN = /^[a-z0-9-]+\/(?:\*|[a-z0-9\-+.]+)$/;
const MAX_MIME_PATTERN_LENGTH = 128;

function normalizeMimePattern(value: string): string {
  return value.trim().toLowerCase();
}

function isValidNormalizedMimePattern(value: string): boolean {
  return (
    value.length > 0 &&
    value.length <= MAX_MIME_PATTERN_LENGTH &&
    MIME_PATTERN.test(value)
  );
}

function isValidMimeInput(value: string): boolean {
  return isValidNormalizedMimePattern(normalizeMimePattern(value));
}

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
  const rejectedDraftRef = useRef<string | null>(null);
  const hasInvalidDraft =
    inputValue.trim() !== "" && !isValidMimeInput(inputValue);
  const hasInvalidChip = chips.some(
    (chip) => !isValidNormalizedMimePattern(chip),
  );
  const draftError =
    hasInvalidDraft || hasInvalidChip ? invalidMessage : undefined;
  const reportedError = disabled ? undefined : draftError;

  useEffect(() => {
    onDraftErrorChange?.(fieldPath, reportedError);
  }, [fieldPath, onDraftErrorChange, reportedError]);

  useEffect(() => {
    return () => {
      onDraftErrorChange?.(fieldPath, undefined);
    };
  }, [fieldPath, onDraftErrorChange]);

  const handleSearchChange = (nextValue: string) => {
    // Mantine clears the search box right after `onChange` on splitChars and
    // paste; keep a just-rejected draft visible so the inline error persists.
    if (nextValue === "" && rejectedDraftRef.current !== null) {
      const preserved = rejectedDraftRef.current;
      rejectedDraftRef.current = null;
      setInputValue(preserved);
      return;
    }
    rejectedDraftRef.current = null;
    setInputValue(nextValue);
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (inputValue.trim() === "") return;
    if (event.key === ",") {
      const hasValidSegment = inputValue
        .split(",")
        .some((part) => isValidMimeInput(part));
      if (!hasValidSegment) {
        event.preventDefault();
      }
      return;
    }
    if (event.key === "Enter" && !isValidMimeInput(inputValue)) {
      event.preventDefault();
    }
  };

  const handleChange = (values: string[]) => {
    const existingCounts = new Map<string, number>();
    for (const chip of chips) {
      existingCounts.set(chip, (existingCounts.get(chip) ?? 0) + 1);
    }

    const nextChips: string[] = [];
    const seen = new Set<string>();
    const rejected: string[] = [];

    for (const item of values) {
      const existingCount = existingCounts.get(item) ?? 0;
      if (existingCount > 0) {
        // Keep retained chips as-is so pre-existing invalid chips can still be
        // removed individually without blocking unrelated chip removals.
        existingCounts.set(item, existingCount - 1);
        const preserved = isValidNormalizedMimePattern(item)
          ? item
          : isValidMimeInput(item)
            ? normalizeMimePattern(item)
            : item;
        if (!seen.has(preserved)) {
          seen.add(preserved);
          nextChips.push(preserved);
        }
        continue;
      }

      const normalized = normalizeMimePattern(item);
      if (isValidNormalizedMimePattern(normalized)) {
        if (!seen.has(normalized)) {
          seen.add(normalized);
          nextChips.push(normalized);
        }
      } else if (item.trim().length > 0) {
        rejected.push(item.trim());
      }
    }

    if (rejected.length > 0) {
      const rejectedDraft = rejected.join(", ");
      rejectedDraftRef.current = rejectedDraft;
      setInputValue(rejectedDraft);
    }

    const changed =
      nextChips.length !== chips.length ||
      nextChips.some((chip, index) => chip !== chips[index]);
    if (changed) {
      onChange(fieldPath, nextChips);
    }
  };

  const inputId = `mime-chip-input-${fieldPath.replaceAll("/", "-")}`;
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
      data-testid={"mime-chip-input-" + fieldPath}
    >
      <Stack gap="xs">
        <TagsInput
          id={inputId}
          aria-label={label}
          value={chips}
          data-testid={"input-" + fieldPath}
          placeholder={placeholder}
          disabled={disabled}
          removeLabel={removeLabel}
          acceptValueOnBlur={false}
          data={suggestions}
          searchValue={inputValue}
          onSearchChange={handleSearchChange}
          onKeyDown={handleKeyDown}
          error={draftError ?? error}
          isDuplicate={(candidate, values) =>
            values.some(
              (item) =>
                normalizeMimePattern(item) === normalizeMimePattern(candidate),
            )
          }
          onChange={handleChange}
        />
        {conflictItems.length > 0 ? (
          <SettingsNotice
            tone="error"
            data-testid={"conflict-warning-" + fieldPath}
          >
            {conflictMessage}
          </SettingsNotice>
        ) : null}
      </Stack>
    </SettingsField>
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
 * `PolicyTab`. Enforces server-aligned `type/subtype` and `type/*` wildcard
 * validation across unsubmitted drafts and committed chips, remounts on
 * `version` changes so Reset clears stale drafts, and reports validation errors
 * back to `PolicyTab` to guard saving.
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
        <SettingsSectionHeading level={2}>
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
