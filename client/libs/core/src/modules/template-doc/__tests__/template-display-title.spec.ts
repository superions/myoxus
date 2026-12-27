// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import { formatTemplateDisplayTitle } from "../services/template-display-title";

describe("formatTemplateDisplayTitle", () => {
  test.each([
    ["Arbeitstag · {{date}}", "Arbeitstag"],
    ["Übergabe · {{input.topic}}", "Übergabe"],
    ["Daily - {{date}}", "Daily"],
    ["Sprint — {{input.name}}", "Sprint"],
    ["Review – {{date}}", "Review"],
    ["Meeting | {{input.subject}}", "Meeting"],
    ["Incident: {{date}}", "Incident"],
    ["Notes / {{date}}", "Notes"],
    ["Brief • {{input.owner}}", "Brief"],
    ["Daily ({{date}})", "Daily"],
    ["Daily [{{input.team}}]", "Daily"],
    ["Daily - ({{date}})", "Daily"],
    ["Report (Draft · {{date}})", "Report (Draft)"],
    ["Report ({{date}} · Draft)", "Report (Draft)"],
    ["A (({{date}}) · ({{input.x}}) · B)", "A (B)"],
    ["{{date}} · Standup", "Standup"],
    ["({{date}}) · Standup", "Standup"],
    ["Standup · {{date}} · Notes", "Standup · Notes"],
    ["Daily · ({{date}}) · Weekly", "Daily · Weekly"],
    ["Fokus · {{input.Besprechung}} · {{input.date.Datum}}", "Fokus"],
    ["1:1 · {{date}}", "1:1"],
    ["Daily / Weekly · {{input.date.Datum}}", "Daily / Weekly"],
    ["Eisenhower-Matrix · {{date}}", "Eisenhower-Matrix"],
    ["Retro (2026) · {{date}}", "Retro (2026)"],
    ["Meeting {{date}} Notes", "Meeting Notes"],
    ["Draft {{unclosed · {{date}}", "Draft {{unclosed"],
    ["Team {foo} · {{date}}", "Team {foo}"],
  ])("strips placeholders from %j -> %j", (raw, expected) => {
    expect(formatTemplateDisplayTitle(raw)).toBe(expected);
  });

  test("falls back to trimmed original string when stripping leaves nothing", () => {
    expect(formatTemplateDisplayTitle("{{date}}")).toBe("{{date}}");
    expect(formatTemplateDisplayTitle("  {{date}} · {{input.topic}}  ")).toBe(
      "{{date}} · {{input.topic}}",
    );
    expect(formatTemplateDisplayTitle("({{date}})")).toBe("({{date}})");
  });

  test("keeps plain titles without complete placeholders unchanged", () => {
    expect(formatTemplateDisplayTitle("Projektstatus")).toBe("Projektstatus");
    expect(formatTemplateDisplayTitle("1:1 / Weekly - Q4")).toBe(
      "1:1 / Weekly - Q4",
    );
    expect(formatTemplateDisplayTitle("Template (Archive)")).toBe(
      "Template (Archive)",
    );
    expect(formatTemplateDisplayTitle("Draft {{unclosed")).toBe(
      "Draft {{unclosed",
    );
    expect(formatTemplateDisplayTitle("Note {foo}")).toBe("Note {foo}");
    expect(formatTemplateDisplayTitle("  Plain Title  ")).toBe("Plain Title");
    expect(formatTemplateDisplayTitle("")).toBe("");
  });
});
