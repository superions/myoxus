// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  deduplicateReminders,
  type ExternalGuestDraft,
  type FolderDestinationValue,
  type ReminderDraft,
  type TemplateChoiceSelection,
} from "@myoxus/core/modules/assistant-controls";
import type { SeriesProtocolMode } from "@myoxus/core/modules/calendar-scheduling";
import {
  CalendarProtocolTemplateSourceKind,
  NativeEventScope,
  type NativeParticipantInput,
  type UpdateWorkspaceEventInput,
} from "@myoxus/graphql";

export interface EventParticipantsDraft {
  selectedUserIds: readonly string[];
  externalGuests: readonly ExternalGuestDraft[];
}

export interface EventProtocolScheduleDraft {
  mode: SeriesProtocolMode;
  leadMinutes: number;
  template: TemplateChoiceSelection | null;
  folder: FolderDestinationValue;
}

function reminderSignature(reminders: readonly ReminderDraft[]): string {
  return deduplicateReminders(reminders)
    .map((item) => `${item.minutesBefore}:${item.channel}`)
    .sort()
    .join("|");
}

/**
 * Unchanged reminder sets omit `reminders` from `UpdateWorkspaceEventInput` so
 * existing server reminder IDs and delivery receipts stay intact; an explicitly
 * cleared list sends `reminders: []`.
 */
export function eventReminderPatch(
  value: readonly ReminderDraft[],
  basis: readonly ReminderDraft[],
): Pick<UpdateWorkspaceEventInput, "reminders"> {
  if (reminderSignature(value) === reminderSignature(basis)) {
    return {};
  }
  return {
    reminders: deduplicateReminders(value).map((item) => ({
      minutesBefore: item.minutesBefore,
      channel: item.channel,
    })),
  };
}

/**
 * Omits `location` when trimmed content is unchanged; clears with `null` when
 * explicitly emptied.
 */
export function eventLocationPatch(
  value: string,
  basis: string,
): Pick<UpdateWorkspaceEventInput, "location"> {
  const next = value.trim();
  const prev = basis.trim();
  if (next === prev) return {};
  return { location: next || null };
}

/** Serializes selected workspace members + external guests deterministically. */
export function serializeNativeParticipants(
  draft: EventParticipantsDraft,
): NativeParticipantInput[] {
  const entries: NativeParticipantInput[] = [];
  const seenUsers = new Set<string>();
  const seenEmails = new Set<string>();

  for (const rawId of draft.selectedUserIds) {
    const userId = rawId.trim();
    if (!userId || seenUsers.has(userId)) continue;
    seenUsers.add(userId);
    entries.push({ userId });
  }

  for (const guest of draft.externalGuests) {
    const email = guest.email.trim().toLowerCase();
    if (!email || seenEmails.has(email)) continue;
    seenEmails.add(email);
    entries.push({
      email,
      ...(guest.displayName?.trim()
        ? { displayName: guest.displayName.trim() }
        : {}),
    });
  }

  return entries;
}

function participantSignature(draft: EventParticipantsDraft): string {
  return serializeNativeParticipants(draft)
    .map((entry) =>
      entry.userId
        ? `u:${entry.userId}`
        : `e:${entry.email ?? ""}:${entry.displayName ?? ""}`,
    )
    .sort()
    .join("|");
}

/**
 * Omits `participants` when unchanged so saved participant rows and RSVP
 * statuses are preserved untouched on unrelated edits.
 */
export function eventParticipantsPatch(
  value: EventParticipantsDraft,
  basis: EventParticipantsDraft,
): Pick<UpdateWorkspaceEventInput, "participants"> {
  if (participantSignature(value) === participantSignature(basis)) {
    return {};
  }
  return {
    participants: serializeNativeParticipants(value),
  };
}

function templateSourceSignature(
  template: TemplateChoiceSelection | null,
): string {
  if (!template) return "";
  return template.sourceKind ===
    CalendarProtocolTemplateSourceKind.REGISTRY_REVISION
    ? `rev:${template.revisionId ?? ""}`
    : `doc:${template.docExternalId ?? ""}`;
}

function folderSignature(folder: FolderDestinationValue): string {
  if (folder.creatingNew) {
    return `new:${folder.newFolderName.trim()}`;
  }
  return `id:${folder.folderId ?? ""}`;
}

/** Compares two recurring protocol schedule drafts for dirty tracking. */
export function isProtocolScheduleEqual(
  left: EventProtocolScheduleDraft,
  right: EventProtocolScheduleDraft,
): boolean {
  if (left.mode !== right.mode) return false;
  if (left.mode !== "advance") return true;
  return (
    left.leadMinutes === right.leadMinutes &&
    templateSourceSignature(left.template) ===
      templateSourceSignature(right.template) &&
    folderSignature(left.folder) === folderSignature(right.folder)
  );
}

/**
 * Selects the exact event row ID excluded from `calendarSchedulingAvailability`
 * so editing a detached `This` override child excludes that child row rather
 * than only its recurring master (preventing false self-conflicts).
 */
export function resolveAvailabilityExcludeEventId(
  scope: NativeEventScope,
  existingEventId: string | null | undefined,
  masterId: string | null | undefined,
): string | null {
  return (
    (scope === NativeEventScope.All ? masterId : existingEventId) ??
    masterId ??
    existingEventId ??
    null
  );
}

/**
 * Extracts the first valid `http://` or `https://` URL from a free-text
 * location string (e.g. `"Room A / https://meet.example.org/q1"`), rejecting
 * unsafe schemes (`javascript:`, `data:`, etc.) and stripping surrounding
 * quotes or brackets.
 */
export function extractSafeHttpUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const match = /https?:\/\/[^\s<>()"'[\]]+/i.exec(trimmed);
  if (!match) return null;
  const candidate = match[0].replace(/[.,;:!?]+$/, "");
  try {
    const parsed = new URL(candidate);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return null;
    }
    return parsed.toString();
  } catch {
    return null;
  }
}
