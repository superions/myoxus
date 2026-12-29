// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

import {
  CalendarProtocolTemplateSourceKind,
  NativeEventScope,
} from "@myoxus/graphql";
import { describe, expect, test } from "vitest";

import {
  eventLocationPatch,
  eventParticipantsPatch,
  eventReminderPatch,
  extractSafeHttpUrl,
  isProtocolScheduleEqual,
  resolveAvailabilityExcludeEventId,
} from "./event-edit-input";

const repoRoot = process.cwd();

function readRepoFile(path: string): string {
  return readFileSync(join(repoRoot, path), "utf8");
}

describe("calendar event dialog facade contract", () => {
  test("uses shared Mantine-backed facade controls and MSA10-08 shared scheduling/protocol controls", () => {
    for (const removedFile of [
      "client/libs/core/src/desktop/dialogs/calendar/event-edit-dialog.css",
      "client/libs/core/src/desktop/dialogs/calendar/event-edit-dialog.styles.ts",
    ]) {
      expect(existsSync(join(repoRoot, removedFile)), removedFile).toBe(false);
    }

    const source = readRepoFile(
      "client/libs/core/src/desktop/dialogs/calendar/event-edit-dialog.tsx",
    );

    for (const primitive of [
      "Button",
      "Checkbox",
      "DialogFooterActions",
      "Input",
      "Modal",
      "ResponsiveGrid",
      "Select",
      "SettingsNotice",
      "Textarea",
    ]) {
      expect(source).toContain(primitive);
    }

    // Full parity reuses all 6 shared controls from MSA10-08 rather than duplicating widgets.
    for (const sharedControl of [
      "PeopleAudiencePicker",
      "ReminderListInput",
      "AvailabilitySlotPanel",
      "TemplateChoicePicker",
      "FolderDestinationPicker",
      "SeriesProtocolScheduleControl",
      "excludeEventId=",
    ]) {
      expect(source).toContain(sharedControl);
    }

    expect(source).toContain('from "@myoxus/ui-facade"');
    expect(source).not.toMatch(/<(?:button|input|select|textarea)\b/);
    expect(source).not.toContain("./event-edit-dialog.styles");
    expect(source).not.toContain("styles.");
    expect(source).not.toContain("className={styles");
    expect(source).not.toContain("style={{");
    expect(source).not.toContain("520px");
    expect(source).not.toContain("100vw");
    expect(source).not.toContain("auto-fit");
    expect(source).not.toContain("minmax(");
  });

  test("preserves unchanged multi-reminder definitions and distinguishes clear from replacement", () => {
    const basis = [
      { id: "r1", minutesBefore: 15, channel: "in_app" as const },
      { id: "r2", minutesBefore: 60, channel: "email" as const },
    ];
    // Reordered or identical set omits `reminders` so server IDs/receipts stay intact.
    expect(eventReminderPatch([basis[1], basis[0]], basis)).toEqual({});
    // Explicitly cleared list emits `reminders: []`.
    expect(eventReminderPatch([], basis)).toEqual({ reminders: [] });
    // Added/modified reminder deduplicates and replaces cleanly.
    expect(
      eventReminderPatch(
        [
          { minutesBefore: 30, channel: "in_app" },
          { minutesBefore: 30, channel: "in_app" },
          { minutesBefore: 1440, channel: "email" },
        ],
        basis,
      ),
    ).toEqual({
      reminders: [
        { minutesBefore: 30, channel: "in_app" },
        { minutesBefore: 1440, channel: "email" },
      ],
    });
  });

  test("serializes location patches and extracts only safe http(s) meeting links", () => {
    expect(eventLocationPatch("  Room A  ", "Room A")).toEqual({});
    expect(eventLocationPatch("   ", "Room A")).toEqual({ location: null });
    expect(eventLocationPatch("Room B", "Room A")).toEqual({
      location: "Room B",
    });

    expect(extractSafeHttpUrl("Room A / https://meet.myoxus.local/q1.")).toBe(
      "https://meet.myoxus.local/q1",
    );
    expect(extractSafeHttpUrl("Room A [https://meet.myoxus.local/q1]")).toBe(
      "https://meet.myoxus.local/q1",
    );
    expect(extractSafeHttpUrl('"https://meet.myoxus.local/q1"')).toBe(
      "https://meet.myoxus.local/q1",
    );
    expect(extractSafeHttpUrl("http://meet.local:8080/room?id=1")).toBe(
      "http://meet.local:8080/room?id=1",
    );
    expect(extractSafeHttpUrl("javascript:alert(1)")).toBeNull();
    expect(extractSafeHttpUrl("Room A without URL")).toBeNull();
  });

  test("excludes detached This override child rather than only master from availability", () => {
    expect(
      resolveAvailabilityExcludeEventId(
        NativeEventScope.This,
        "child-1",
        "master-1",
      ),
    ).toBe("child-1");
    expect(
      resolveAvailabilityExcludeEventId(
        NativeEventScope.All,
        "child-1",
        "master-1",
      ),
    ).toBe("master-1");
    expect(
      resolveAvailabilityExcludeEventId(
        NativeEventScope.All,
        "single-1",
        "single-1",
      ),
    ).toBe("single-1");
  });

  test("preserves unchanged participants and serializes member + guest updates deterministically", () => {
    const basis = {
      selectedUserIds: ["u-2", "u-1"],
      externalGuests: [{ email: "Guest@Example.com", displayName: "Guest" }],
    };
    expect(
      eventParticipantsPatch(
        {
          selectedUserIds: ["u-1", "u-2"],
          externalGuests: [
            { email: "guest@example.com", displayName: "Guest" },
          ],
        },
        basis,
      ),
    ).toEqual({});

    expect(
      eventParticipantsPatch(
        {
          selectedUserIds: ["u-1"],
          externalGuests: [{ email: "New@Example.org" }],
        },
        basis,
      ),
    ).toEqual({
      participants: [{ userId: "u-1" }, { email: "new@example.org" }],
    });
  });

  test("tracks recurring advance protocol schedule changes cleanly", () => {
    const template = {
      sourceKind: CalendarProtocolTemplateSourceKind.REGISTRY_REVISION,
      revisionId: "rev-1",
      docExternalId: null,
      templateId: "tpl-1",
      title: "Agenda",
      category: "meeting",
      origin: "builtin" as const,
    };
    const basis = {
      mode: "advance" as const,
      leadMinutes: 10080,
      template,
      folder: { folderId: "f-1", newFolderName: "", creatingNew: false },
    };
    expect(isProtocolScheduleEqual(basis, { ...basis })).toBe(true);
    expect(
      isProtocolScheduleEqual({ ...basis, leadMinutes: 20160 }, basis),
    ).toBe(false);
    expect(isProtocolScheduleEqual({ ...basis, mode: "none" }, basis)).toBe(
      false,
    );
  });
});
