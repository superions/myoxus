// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { useI18n } from "@myoxus/i18n";
import { DeleteIcon, PlusIcon } from "@myoxus/icons/react";
import {
  Box,
  Button,
  FormSelect,
  Group,
  IconButton,
  Input,
  MyoxusText,
  SettingsNotice,
  Stack,
} from "@myoxus/ui-facade";
import { useMemo, useState } from "react";

export type ReminderChannelDraft = "in_app" | "email";

export interface ReminderDraft {
  /** Preserved for existing reminders so edits avoid resetting delivery receipts. */
  id?: string;
  minutesBefore: number;
  channel: ReminderChannelDraft;
}

export interface ReminderListInputProps {
  reminders: readonly ReminderDraft[];
  onChange: (next: ReminderDraft[]) => void;
  defaultMinutes?: number | null;
  maxReminders?: number;
  disabled?: boolean;
  label?: string;
  testId?: string;
}

const PRESET_MINUTES = [0, 5, 15, 30, 60, 1440] as const;
const CUSTOM_VALUE = "__custom__";
const MAX_REMINDER_MINUTES = 40_320;

export function deduplicateReminders(
  reminders: readonly ReminderDraft[],
): ReminderDraft[] {
  const seen = new Set<string>();
  const unique: ReminderDraft[] = [];
  for (const item of reminders) {
    const key = `${item.minutesBefore}:${item.channel}`;
    if (seen.has(key)) continue;
    seen.add(key);
    unique.push(item);
  }
  return unique;
}

/**
 * Reusable multi-reminder editor supporting presets (at start, 5m, 15m, 30m,
 * 1h, 1d), custom minute offsets, and `in_app` / `email` channels while
 * preserving existing reminder IDs on unchanged rows.
 */
export function ReminderListInput({
  reminders,
  onChange,
  defaultMinutes = 15,
  maxReminders = 5,
  disabled = false,
  label,
  testId = "reminder-list-input",
}: ReminderListInputProps) {
  const t = useI18n();
  // Explicit per-index custom mode & string draft prevent mid-keystroke unmount
  // when typing custom numbers that start with a preset prefix (e.g. "50", "150").
  const [customDraftByIndex, setCustomDraftByIndex] = useState<
    Record<number, string>
  >({});

  const offsetOptions = useMemo(
    () => [
      {
        value: "0",
        label:
          t["com.myoxus.integration.calendar.event-dialog.reminder.at-start"](),
      },
      { value: "5", label: t["com.myoxus.common.reminder.before.5min"]() },
      { value: "15", label: t["com.myoxus.common.reminder.before.15min"]() },
      { value: "30", label: t["com.myoxus.common.reminder.before.30min"]() },
      { value: "60", label: t["com.myoxus.common.reminder.before.1h"]() },
      { value: "1440", label: t["com.myoxus.common.reminder.before.1d"]() },
      {
        value: CUSTOM_VALUE,
        label: t["com.myoxus.assistant-controls.reminders.custom"](),
      },
    ],
    [t],
  );

  const channelOptions = useMemo(
    () => [
      {
        value: "in_app",
        label: t["com.myoxus.assistant-controls.reminders.channel.in-app"](),
      },
      {
        value: "email",
        label: t["com.myoxus.assistant-controls.reminders.channel.email"](),
      },
    ],
    [t],
  );

  const hasDuplicates = useMemo(() => {
    const seen = new Set<string>();
    for (const item of reminders) {
      const key = `${item.minutesBefore}:${item.channel}`;
      if (seen.has(key)) return true;
      seen.add(key);
    }
    return false;
  }, [reminders]);

  const handleAdd = () => {
    if (reminders.length >= maxReminders) return;
    const candidates: Array<{
      minutesBefore: number;
      channel: ReminderChannelDraft;
    }> = [
      { minutesBefore: defaultMinutes ?? 15, channel: "in_app" },
      { minutesBefore: 60, channel: "email" },
      { minutesBefore: 30, channel: "in_app" },
      { minutesBefore: 1440, channel: "email" },
      { minutesBefore: 5, channel: "in_app" },
    ];
    const next = candidates.find(
      (candidate) =>
        !reminders.some(
          (existing) =>
            existing.minutesBefore === candidate.minutesBefore &&
            existing.channel === candidate.channel,
        ),
    ) ?? { minutesBefore: 15, channel: "in_app" as const };
    onChange([...reminders, next]);
  };

  const handleUpdate = (index: number, patch: Partial<ReminderDraft>) => {
    const current = reminders[index];
    if (!current) return;
    const nextMinutes = patch.minutesBefore ?? current.minutesBefore;
    const nextChannel = patch.channel ?? current.channel;
    // Preserve existing `id` on no-op patches so delivery receipts remain intact.
    if (
      nextMinutes === current.minutesBefore &&
      nextChannel === current.channel
    ) {
      return;
    }
    onChange(
      reminders.map((item, idx) =>
        idx === index
          ? { minutesBefore: nextMinutes, channel: nextChannel }
          : item,
      ),
    );
  };

  const handleRemove = (index: number) => {
    setCustomDraftByIndex((prev) => {
      const next: Record<number, string> = {};
      for (const [key, val] of Object.entries(prev)) {
        const numKey = Number(key);
        if (numKey < index) next[numKey] = val;
        else if (numKey > index) next[numKey - 1] = val;
      }
      return next;
    });
    onChange(reminders.filter((_, idx) => idx !== index));
  };

  return (
    <Stack
      gap="xs"
      data-testid={testId}
      data-myoxus-ui-role="reminder-list-input"
    >
      <Group justify="space-between" align="center" gap="xs">
        <MyoxusText typographySlot="dense-label">
          {label ?? t["com.myoxus.assistant-controls.reminders.label"]()}
        </MyoxusText>
        <Button
          size="compact"
          variant="plain"
          prefix={<PlusIcon />}
          disabled={disabled || reminders.length >= maxReminders}
          onClick={handleAdd}
          data-testid={`${testId}-add`}
        >
          {t["com.myoxus.assistant-controls.reminders.add"]()}
        </Button>
      </Group>

      {reminders.length === 0 ? (
        <MyoxusText tone="secondary" typographySlot="body-small">
          {t["com.myoxus.assistant-controls.reminders.empty"]()}
        </MyoxusText>
      ) : (
        <Stack gap="xs">
          {reminders.map((reminder, index) => {
            const isPresetValue = PRESET_MINUTES.includes(
              reminder.minutesBefore as (typeof PRESET_MINUTES)[number],
            );
            const inCustomMode =
              Object.hasOwn(customDraftByIndex, index) || !isPresetValue;
            const selectValue = inCustomMode
              ? CUSTOM_VALUE
              : String(reminder.minutesBefore);
            const customDraftValue = Object.hasOwn(customDraftByIndex, index)
              ? customDraftByIndex[index]
              : String(reminder.minutesBefore);

            return (
              <Group
                key={`reminder-${index}`}
                gap="xs"
                align="center"
                wrap="wrap"
                data-testid={`${testId}-row-${index}`}
              >
                <Box flex={1} miw="10rem">
                  <FormSelect
                    aria-label={t[
                      "com.myoxus.integration.calendar.event-dialog.reminder"
                    ]()}
                    disabled={disabled}
                    value={selectValue}
                    data={offsetOptions}
                    onChange={(nextVal) => {
                      if (!nextVal) return;
                      if (nextVal === CUSTOM_VALUE) {
                        const initialCustom = isPresetValue
                          ? 45
                          : reminder.minutesBefore;
                        setCustomDraftByIndex((prev) => ({
                          ...prev,
                          [index]: String(initialCustom),
                        }));
                        handleUpdate(index, { minutesBefore: initialCustom });
                        return;
                      }
                      setCustomDraftByIndex((prev) => {
                        if (!Object.hasOwn(prev, index)) return prev;
                        const next = { ...prev };
                        delete next[index];
                        return next;
                      });
                      handleUpdate(index, { minutesBefore: Number(nextVal) });
                    }}
                    data-testid={`${testId}-offset-${index}`}
                  />
                </Box>

                {inCustomMode ? (
                  <Box w="6.5rem">
                    <Input
                      type="number"
                      min={0}
                      max={MAX_REMINDER_MINUTES}
                      disabled={disabled}
                      aria-label={t[
                        "com.myoxus.assistant-controls.reminders.custom-minutes"
                      ]()}
                      value={customDraftValue}
                      onChange={(raw) => {
                        setCustomDraftByIndex((prev) => ({
                          ...prev,
                          [index]: raw,
                        }));
                        const parsed = Number.parseInt(raw, 10);
                        if (Number.isFinite(parsed) && parsed >= 0) {
                          handleUpdate(index, {
                            minutesBefore: Math.min(
                              parsed,
                              MAX_REMINDER_MINUTES,
                            ),
                          });
                        }
                      }}
                      onBlur={() => {
                        const parsed = Number.parseInt(customDraftValue, 10);
                        const clamped = Number.isFinite(parsed)
                          ? Math.max(0, Math.min(parsed, MAX_REMINDER_MINUTES))
                          : reminder.minutesBefore;
                        setCustomDraftByIndex((prev) => ({
                          ...prev,
                          [index]: String(clamped),
                        }));
                        handleUpdate(index, { minutesBefore: clamped });
                      }}
                      data-testid={`${testId}-custom-minutes-${index}`}
                    />
                  </Box>
                ) : null}

                <Box w="10.5rem">
                  <FormSelect
                    aria-label={t[
                      "com.myoxus.assistant-controls.reminders.channel-label"
                    ]()}
                    disabled={disabled}
                    value={reminder.channel}
                    data={channelOptions}
                    onChange={(nextChannel) => {
                      if (nextChannel === "in_app" || nextChannel === "email") {
                        handleUpdate(index, { channel: nextChannel });
                      }
                    }}
                    data-testid={`${testId}-channel-${index}`}
                  />
                </Box>

                <IconButton
                  variant="plain"
                  disabled={disabled}
                  aria-label={t["com.myoxus.common.remove"]()}
                  tooltip={t["com.myoxus.common.remove"]()}
                  icon={<DeleteIcon />}
                  onClick={() => handleRemove(index)}
                  data-testid={`${testId}-remove-${index}`}
                />
              </Group>
            );
          })}
        </Stack>
      )}

      {hasDuplicates ? (
        <SettingsNotice tone="info" data-testid={`${testId}-duplicate-warning`}>
          {t["com.myoxus.assistant-controls.reminders.duplicate-warning"]()}
        </SettingsNotice>
      ) : null}
    </Stack>
  );
}
