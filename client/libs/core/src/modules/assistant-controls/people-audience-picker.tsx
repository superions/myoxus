// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { MemberSelectorInline } from "@myoxus/core/components/member-selector";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  BadgeList,
  BadgeListItem,
  Box,
  Button,
  FormRow,
  Group,
  Input,
  MyoxusText,
  RemovableBadge,
  SettingsSwitchRow,
  Stack,
} from "@myoxus/ui-facade";
import { type KeyboardEvent, useId, useState } from "react";

export interface ExternalGuestDraft {
  email: string;
  displayName?: string | null;
}

export interface SavedParticipantSummary {
  id: string;
  email: string;
  displayName?: string | null;
  responseStatus: string;
  isOrganizer: boolean;
}

export interface PeopleAudiencePickerProps {
  allMembers: boolean;
  selectedUserIds: readonly string[];
  externalGuests: readonly ExternalGuestDraft[];
  onAllMembersChange: (allMembers: boolean) => void;
  onSelectedUserIdsChange: (userIds: string[]) => void;
  onExternalGuestsChange: (guests: ExternalGuestDraft[]) => void;
  /** Optional saved participants (used by `EventEditDialog` to show read-only RSVP badges). */
  savedParticipants?: readonly SavedParticipantSummary[];
  /** Render only the read-only participant / RSVP summary (e.g. external synced events). */
  readOnlySummaryOnly?: boolean;
  allowExternalGuests?: boolean;
  disabled?: boolean;
  testId?: string;
}

function normalizeEmail(raw: string): string {
  return raw.trim().toLowerCase();
}

/** Matches server `NativeEventService::validate_guest_email` RFC-5321 local/domain checks. */
function isValidGuestEmail(email: string): boolean {
  if (!email || email.length > 254) return false;
  const parts = email.split("@");
  if (parts.length !== 2) return false;
  const [local, domain] = parts;
  if (!local || !domain || local.length > 64) return false;
  if (
    local.startsWith(".") ||
    local.endsWith(".") ||
    local.includes("..") ||
    /[\s,;:<>"()[\]\\]/.test(local)
  ) {
    return false;
  }
  if (
    domain.startsWith(".") ||
    domain.endsWith(".") ||
    domain.includes("..") ||
    !domain.includes(".")
  ) {
    return false;
  }
  const labels = domain.split(".");
  return labels.every(
    (label) =>
      label.length >= 1 &&
      label.length <= 63 &&
      !label.startsWith("-") &&
      !label.endsWith("-") &&
      /^[a-z0-9-]+$/i.test(label),
  );
}

function localizeResponseStatus(
  status: string,
  t: ReturnType<typeof useI18n>,
): string {
  switch (status.trim().toLowerCase()) {
    case "accepted":
      return t["com.myoxus.assistant-controls.people.rsvp.accepted"]();
    case "declined":
      return t["com.myoxus.assistant-controls.people.rsvp.declined"]();
    case "tentative":
      return t["com.myoxus.assistant-controls.people.rsvp.tentative"]();
    case "needs_action":
    case "needsaction":
    case "needs-action":
      return t["Pending"]();
    default:
      return status;
  }
}

/**
 * Reusable audience / participant selector supporting "All workspace members",
 * searchable workspace member multi-select (via `MemberSelectorInline`), and
 * optional external email guest chips.
 */
export function PeopleAudiencePicker({
  allMembers,
  selectedUserIds,
  externalGuests,
  onAllMembersChange,
  onSelectedUserIdsChange,
  onExternalGuestsChange,
  savedParticipants,
  readOnlySummaryOnly = false,
  allowExternalGuests = true,
  disabled = false,
  testId = "people-audience-picker",
}: PeopleAudiencePickerProps) {
  const t = useI18n();
  const guestInputId = useId();
  const [guestDraft, setGuestDraft] = useState("");
  const [guestError, setGuestError] = useState<string | null>(null);

  const handleAddGuest = () => {
    const email = normalizeEmail(guestDraft);
    if (!email) return;
    if (!isValidGuestEmail(email)) {
      setGuestError(
        t["com.myoxus.assistant-controls.people.guest-invalid-email"](),
      );
      return;
    }
    if (externalGuests.some((guest) => normalizeEmail(guest.email) === email)) {
      setGuestDraft("");
      setGuestError(null);
      return;
    }
    onExternalGuestsChange([...externalGuests, { email }]);
    setGuestDraft("");
    setGuestError(null);
  };

  const handleGuestKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") {
      event.preventDefault();
      handleAddGuest();
    }
  };

  return (
    <Stack
      gap="xs"
      data-testid={testId}
      data-myoxus-ui-role="people-audience-picker"
    >
      <MyoxusText typographySlot="dense-label">
        {t["com.myoxus.assistant-controls.people.label"]()}
      </MyoxusText>

      {readOnlySummaryOnly ? (
        allMembers ? (
          <MyoxusText tone="secondary" typographySlot="body-small">
            {t["com.myoxus.integration.calendar.event-dialog.all-members"]()}
          </MyoxusText>
        ) : null
      ) : (
        <>
          <SettingsSwitchRow
            label={t[
              "com.myoxus.integration.calendar.event-dialog.all-members"
            ]()}
            checked={allMembers}
            disabled={disabled}
            testId={`${testId}-all-members`}
            onChange={onAllMembersChange}
          />

          {!allMembers ? (
            <Box data-testid={`${testId}-members`}>
              <MemberSelectorInline
                selected={[...selectedUserIds]}
                selectionMode="multiple"
                modalMenu
                readonly={disabled}
                placeholder={t[
                  "com.myoxus.assistant-controls.people.members-placeholder"
                ]()}
                onChange={onSelectedUserIdsChange}
              />
            </Box>
          ) : null}

          {allowExternalGuests ? (
            <FormRow
              label={t["com.myoxus.assistant-controls.people.guests-label"]()}
              labelFor={guestInputId}
              error={guestError ?? undefined}
            >
              <Stack gap="xs">
                <Group gap="xs" wrap="nowrap">
                  <Box flex={1} miw={0}>
                    <Input
                      id={guestInputId}
                      type="email"
                      value={guestDraft}
                      disabled={disabled}
                      placeholder={t[
                        "com.myoxus.assistant-controls.people.guests-placeholder"
                      ]()}
                      status={guestError ? "error" : "default"}
                      onChange={(nextValue) => {
                        setGuestDraft(nextValue);
                        if (guestError) setGuestError(null);
                      }}
                      onKeyDown={handleGuestKeyDown}
                      data-testid={`${testId}-guest-input`}
                    />
                  </Box>
                  <Button
                    variant="secondary"
                    disabled={disabled || !guestDraft.trim()}
                    onClick={handleAddGuest}
                    data-testid={`${testId}-guest-add`}
                  >
                    {t["com.myoxus.common.add"]()}
                  </Button>
                </Group>

                {externalGuests.length > 0 ? (
                  <BadgeList data-testid={`${testId}-guest-chips`}>
                    {externalGuests.map((guest) => (
                      <BadgeListItem key={guest.email}>
                        <RemovableBadge
                          onRemove={
                            disabled
                              ? undefined
                              : () =>
                                  onExternalGuestsChange(
                                    externalGuests.filter(
                                      (item) => item.email !== guest.email,
                                    ),
                                  )
                          }
                          removeLabel={t["com.myoxus.common.remove-item"]({
                            item: guest.displayName || guest.email,
                          })}
                        >
                          {guest.displayName
                            ? `${guest.displayName} (${guest.email})`
                            : guest.email}
                        </RemovableBadge>
                      </BadgeListItem>
                    ))}
                  </BadgeList>
                ) : null}
              </Stack>
            </FormRow>
          ) : null}
        </>
      )}

      {savedParticipants && savedParticipants.length > 0 ? (
        <Stack gap="xs" data-testid={`${testId}-rsvp-summary`}>
          <MyoxusText tone="secondary" typographySlot="label-compact">
            {t["com.myoxus.assistant-controls.people.rsvp-heading"]()}
          </MyoxusText>
          <Group gap="xs" wrap="wrap">
            {savedParticipants.map((participant) => (
              <Badge key={participant.id}>
                {participant.displayName || participant.email} ·{" "}
                {localizeResponseStatus(participant.responseStatus, t)}
              </Badge>
            ))}
          </Group>
        </Stack>
      ) : null}
    </Stack>
  );
}
