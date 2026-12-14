// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { GitSyncCronMisfirePolicy, GitSyncTriggerMode } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Button,
  FormRow,
  FormSelect,
  Input,
  NumberInput,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsNotice,
  SettingsStatusText,
} from "@myoxus/ui-facade";

import { GIT_SYNC_MISFIRE_LABELS } from "./git-sync-labels";
import {
  type AdminScheduleOccurrence,
  formatScheduleOccurrence,
  type ProfileErrorField,
} from "./profile-types";

export interface SelectOption<T extends string = string> {
  value: T;
  label: string;
  disabled?: boolean;
}

export interface ProfileScheduleSectionProps {
  triggerMode: GitSyncTriggerMode;
  triggerOptions: readonly SelectOption<GitSyncTriggerMode>[];
  onTriggerModeChange: (value: GitSyncTriggerMode) => void;
  pollingInterval: string;
  onPollingIntervalChange: (value: string) => void;
  pollingIsValid: boolean;
  cronExpression: string;
  onCronExpressionChange: (value: string) => void;
  cronTimezone: string;
  onCronTimezoneChange: (value: string) => void;
  cronMisfirePolicy: GitSyncCronMisfirePolicy;
  onCronMisfirePolicyChange: (value: GitSyncCronMisfirePolicy) => void;
  timezoneOptions: readonly SelectOption[];
  timezoneDisabled: boolean;
  previewLoading: boolean;
  previewError: unknown;
  previewErrorField: ProfileErrorField | null;
  previewErrorMessage: string;
  occurrences?: readonly AdminScheduleOccurrence[];
  submitted: boolean;
  saveErrorField: ProfileErrorField | null;
  saveErrorMessage: string | null;
}

/**
 * Trigger-mode and schedule controls (Polling, HistoryCapture, Cron + preview)
 * extracted from `ProfileForm` for the Admin Git Sync profile editor.
 */
export function ProfileScheduleSection({
  triggerMode,
  triggerOptions,
  onTriggerModeChange,
  pollingInterval,
  onPollingIntervalChange,
  pollingIsValid,
  cronExpression,
  onCronExpressionChange,
  cronTimezone,
  onCronTimezoneChange,
  cronMisfirePolicy,
  onCronMisfirePolicyChange,
  timezoneOptions,
  timezoneDisabled,
  previewLoading,
  previewError,
  previewErrorField,
  previewErrorMessage,
  occurrences,
  submitted,
  saveErrorField,
  saveErrorMessage,
}: ProfileScheduleSectionProps) {
  const i18n = useI18n();
  const invalidPollingMessage = i18n.t(
    "com.myoxus.integration.git-sync.trigger.polling.invalid",
  );
  const pollingError =
    submitted && !pollingIsValid
      ? invalidPollingMessage
      : saveErrorField === "pollingIntervalSecs"
        ? (saveErrorMessage ?? invalidPollingMessage)
        : undefined;

  return (
    <>
      <FormSelect
        label={i18n.t("com.myoxus.integration.git-sync.field.trigger")}
        value={triggerMode}
        data={[...triggerOptions]}
        onChange={(value) => onTriggerModeChange(value as GitSyncTriggerMode)}
      />
      {triggerMode === GitSyncTriggerMode.HistoryCapture ? (
        <SettingsStatusText>
          {i18n.t(
            "com.myoxus.integration.git-sync.trigger.history-capture.description",
          )}
        </SettingsStatusText>
      ) : null}
      {triggerMode === GitSyncTriggerMode.Polling ? (
        <FormRow
          label={i18n.t("com.myoxus.integration.git-sync.trigger.polling")}
          labelFor="git-sync-profile-polling"
          error={pollingError}
        >
          <NumberInput
            id="git-sync-profile-polling"
            min={1}
            value={pollingInterval}
            onChange={(value) => onPollingIntervalChange(String(value))}
            suffix=" s"
          />
        </FormRow>
      ) : null}
      {triggerMode === GitSyncTriggerMode.Cron ? (
        <>
          <FormRow
            label={i18n.t(
              "com.myoxus.integration.git-sync.field.cron-expression",
            )}
            labelFor="git-sync-profile-cron"
            error={
              previewError &&
              (!previewErrorField || previewErrorField === "cronExpression")
                ? previewErrorMessage
                : saveErrorField === "cronExpression"
                  ? (saveErrorMessage ??
                    i18n.t("admin.git-sync.recovery.title"))
                  : undefined
            }
          >
            <Input
              id="git-sync-profile-cron"
              block
              mono
              value={cronExpression}
              onChange={onCronExpressionChange}
              endFix={
                <Button
                  type="button"
                  variant="ghost"
                  onClick={() => onCronExpressionChange("0 * * * *")}
                  aria-label={i18n.t("admin.logging.rotation.hourly")}
                >
                  {i18n.t("admin.logging.rotation.hourly")}
                </Button>
              }
            />
          </FormRow>
          <FormSelect
            label={i18n.t("com.myoxus.common.timezone")}
            value={cronTimezone}
            searchable
            data={[...timezoneOptions]}
            onChange={onCronTimezoneChange}
            disabled={timezoneDisabled}
            error={
              previewErrorField === "cronTimezone" ||
              saveErrorField === "cronTimezone"
                ? previewErrorField === "cronTimezone"
                  ? previewErrorMessage
                  : (saveErrorMessage ??
                    i18n.t("admin.git-sync.recovery.title"))
                : undefined
            }
          />
          <FormSelect
            label={i18n.t(
              "com.myoxus.integration.git-sync.field.misfire-policy",
            )}
            value={cronMisfirePolicy}
            data={Object.values(GitSyncCronMisfirePolicy).map((value) => ({
              value,
              label: i18n.t(GIT_SYNC_MISFIRE_LABELS[value]),
            }))}
            onChange={(value) =>
              onCronMisfirePolicyChange(value as GitSyncCronMisfirePolicy)
            }
          />
          {previewLoading ? (
            <SettingsStatusText>
              {i18n.t("admin.common.loading")}
            </SettingsStatusText>
          ) : previewError && !previewErrorField ? (
            <SettingsNotice tone="error">{previewErrorMessage}</SettingsNotice>
          ) : occurrences?.length ? (
            <SettingsDefinitionList data-testid="git-sync-cron-preview">
              {occurrences.map((occurrence, index) => (
                <SettingsDefinitionItem
                  key={occurrence.scheduledAtUtc}
                  label={`${i18n.t(
                    "com.myoxus.integration.git-sync.next-occurrence",
                  )} ${index + 1}`}
                  mono
                >
                  {formatScheduleOccurrence(i18n.language, occurrence)}
                </SettingsDefinitionItem>
              ))}
            </SettingsDefinitionList>
          ) : null}
        </>
      ) : null}
    </>
  );
}
