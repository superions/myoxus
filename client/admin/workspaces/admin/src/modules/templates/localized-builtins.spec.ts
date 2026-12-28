// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { inflateRawSync } from "node:zlib";

import { TemplateSourceType, TemplateStatusType } from "@myoxus/graphql";
import { describe, expect, test } from "vitest";

import deJson from "../../../../../../libs/i18n/src/resources/de.json";
import enJson from "../../../../../../libs/i18n/src/resources/en.json";
import esJson from "../../../../../../libs/i18n/src/resources/es.json";
import frJson from "../../../../../../libs/i18n/src/resources/fr.json";
import { diagramCategoryLabel } from "./badges";
import type { CatalogEntryViewModel } from "./format-adapters";
import {
  formatTemplateDisplayTitle,
  templateCatalogCardCode,
  templateDisplayDescription,
  templateDisplayLabel,
  templateDisplayTags,
  templateDisplayTitle,
  translateTemplateCategory,
} from "./localized-builtins";

function i18nWith(values: Record<string, string>) {
  return {
    t: (key: string) => values[key] ?? key,
  };
}

/**
 * Minimal zero-dependency ZIP central-directory reader for test fixtures
 * (supports stored method 0 and raw deflate method 8 via `node:zlib`).
 */
function readZipTextEntry(zipPath: string, entryName: string): string | null {
  const buf = fs.readFileSync(zipPath);
  const eocdSig = 0x06054b50;
  let eocdOffset = -1;
  for (
    let offset = buf.length - 22;
    offset >= Math.max(0, buf.length - 65557);
    offset -= 1
  ) {
    if (buf.readUInt32LE(offset) === eocdSig) {
      eocdOffset = offset;
      break;
    }
  }
  if (eocdOffset < 0) return null;

  const cdCount = buf.readUInt16LE(eocdOffset + 10);
  let cursor = buf.readUInt32LE(eocdOffset + 16);
  for (let i = 0; i < cdCount; i += 1) {
    if (buf.readUInt32LE(cursor) !== 0x02014b50) break;
    const method = buf.readUInt16LE(cursor + 10);
    const compressedSize = buf.readUInt32LE(cursor + 20);
    const nameLen = buf.readUInt16LE(cursor + 28);
    const extraLen = buf.readUInt16LE(cursor + 30);
    const commentLen = buf.readUInt16LE(cursor + 32);
    const localHeaderOffset = buf.readUInt32LE(cursor + 42);
    const name = buf
      .subarray(cursor + 46, cursor + 46 + nameLen)
      .toString("utf8");
    cursor += 46 + nameLen + extraLen + commentLen;

    if (name !== entryName) continue;
    if (buf.readUInt32LE(localHeaderOffset) !== 0x04034b50) return null;
    const localNameLen = buf.readUInt16LE(localHeaderOffset + 26);
    const localExtraLen = buf.readUInt16LE(localHeaderOffset + 28);
    const dataStart = localHeaderOffset + 30 + localNameLen + localExtraLen;
    const raw = buf.subarray(dataStart, dataStart + compressedSize);
    if (method === 0) return raw.toString("utf8");
    if (method === 8) return inflateRawSync(raw).toString("utf8");
    throw new Error(
      `Unsupported ZIP compression method ${method} in ${zipPath}`,
    );
  }
  return null;
}

function entry(
  overrides: Partial<CatalogEntryViewModel> = {},
): CatalogEntryViewModel {
  return {
    id: "tpl-1",
    slug: "business-daily",
    title: "Business Daily",
    description: "Daily business planning with priorities and follow-ups",
    category: "journal-daily",
    tags: ["daily", "planning", "business"],
    status: TemplateStatusType.Active,
    source: TemplateSourceType.Builtin,
    minClientVersion: 0,
    createdAt: "2026-05-20T00:00:00Z",
    updatedAt: "2026-05-20T00:00:00Z",
    archivedAt: null,
    ...overrides,
  };
}

describe("localized builtin template display", () => {
  test("uses locale resources for builtin title, description and tags", () => {
    const i18n = i18nWith({
      "com.myoxus.journal.template.title.business-daily": "Tagesplan",
      "com.myoxus.journal.template.subtitle.business-daily":
        "Plane den Tag, bevor der Tag dich plant.",
      "admin.templates.tag.daily": "Täglich",
      "admin.templates.tag.planning": "Planung",
      "admin.templates.tag.business": "Geschäft",
    });
    const builtin = entry();

    expect(templateDisplayTitle(i18n, builtin)).toBe("Tagesplan");
    expect(templateDisplayDescription(i18n, builtin)).toBe(
      "Plane den Tag, bevor der Tag dich plant.",
    );
    expect(templateDisplayTags(i18n, builtin)).toEqual([
      "Täglich",
      "Planung",
      "Geschäft",
    ]);
    expect(templateDisplayLabel(i18n, builtin)).toBe(
      "Tagesplan (business-daily)",
    );
  });

  test("uses locale resources for shipped native-bundle templates", () => {
    const i18n = i18nWith({
      "com.myoxus.journal.template.title.business-daily": "Tagesplan",
      "com.myoxus.journal.template.subtitle.business-daily":
        "Plane den Tag, bevor der Tag dich plant.",
      "admin.templates.tag.daily": "Täglich",
      "admin.templates.tag.planning": "Planung",
      "admin.templates.tag.business": "Geschäft",
    });
    const shippedBundle = entry({
      source: TemplateSourceType.Bundle,
    });

    expect(templateCatalogCardCode(shippedBundle)).toBeNull();
    expect(templateDisplayTitle(i18n, shippedBundle)).toBe("Tagesplan");
    expect(templateDisplayDescription(i18n, shippedBundle)).toBe(
      "Plane den Tag, bevor der Tag dich plant.",
    );
    expect(templateDisplayTags(i18n, shippedBundle)).toEqual([
      "Täglich",
      "Planung",
      "Geschäft",
    ]);
  });

  test("does not translate custom imported bundle metadata", () => {
    const i18n = i18nWith({
      "com.myoxus.journal.template.title.business-daily": "Tagesplan",
      "admin.templates.tag.daily": "Täglich",
    });
    const bundle = entry({
      slug: "custom-team-brief",
      source: TemplateSourceType.Bundle,
      title: "Team Brief",
      description: "Imported bundle copy",
    });

    expect(templateCatalogCardCode(bundle)).toBe("custom-team-brief");
    expect(templateDisplayTitle(i18n, bundle)).toBe("Team Brief");
    expect(templateDisplayDescription(i18n, bundle)).toBe(
      "Imported bundle copy",
    );
    expect(templateDisplayTags(i18n, bundle)).toEqual([
      "daily",
      "planning",
      "business",
    ]);
  });

  test("translates shipped catalog categories and falls back to raw slug for unknown ones", () => {
    const i18n = i18nWith({
      "admin.templates.category.business": "Geschäft",
      "admin.templates.category.database-row-template":
        "Datenbankzeilen-Vorlage",
    });

    expect(translateTemplateCategory(i18n, "business")).toBe("Geschäft");
    expect(translateTemplateCategory(i18n, "database-row-template")).toBe(
      "Datenbankzeilen-Vorlage",
    );
    expect(translateTemplateCategory(i18n, "custom-unknown")).toBe(
      "custom-unknown",
    );
  });

  test("localizes every shipped server template manifest category and nested diagram category across EN/DE/FR/ES", () => {
    const repoRoot = path.resolve(
      path.dirname(fileURLToPath(import.meta.url)),
      "../../../../../../..",
    );
    const roots = [
      path.join(repoRoot, "server/templates/documents"),
      path.join(repoRoot, "server/templates/presentations"),
      path.join(repoRoot, "server/templates/diagrams"),
    ];
    const zipFiles: string[] = [];
    const walk = (dir: string) => {
      for (const dirEntry of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, dirEntry.name);
        if (dirEntry.isDirectory()) walk(full);
        else if (dirEntry.name.endsWith(".zip")) zipFiles.push(full);
      }
    };
    for (const root of roots) {
      walk(root);
    }
    expect(zipFiles.length).toBeGreaterThan(0);

    const topCategories = new Set<string>();
    const diagramItemCategories = new Set<string>();
    for (const zipPath of zipFiles) {
      const manifestRaw = readZipTextEntry(zipPath, "manifest.json");
      if (!manifestRaw) continue;
      const manifest = JSON.parse(manifestRaw) as {
        category?: string;
        diagram?: { templates?: Array<{ category?: string }> };
      };
      if (manifest.category) topCategories.add(manifest.category);
      for (const item of manifest.diagram?.templates ?? []) {
        if (item.category) diagramItemCategories.add(item.category);
      }
    }

    expect(topCategories.has("business")).toBe(true);
    expect(topCategories.has("building-blocks")).toBe(true);
    expect(diagramItemCategories.size).toBeGreaterThan(0);

    // Keep legacy "reports" category translation guarded for existing persisted catalogs.
    topCategories.add("reports");

    const locales: Array<[string, Record<string, string>]> = [
      ["en", enJson as Record<string, string>],
      ["de", deJson as Record<string, string>],
      ["fr", frJson as Record<string, string>],
      ["es", esJson as Record<string, string>],
    ];

    for (const [locale, resources] of locales) {
      const i18n = i18nWith(resources);
      for (const category of topCategories) {
        const key = `admin.templates.category.${category}`;
        expect(
          resources[key]?.trim().length ?? 0,
          `Missing ${locale.toUpperCase()} key ${key}`,
        ).toBeGreaterThan(0);
        expect(translateTemplateCategory(i18n, category)).toBe(resources[key]);
      }

      for (const category of diagramItemCategories) {
        const normalizedSlug = category.trim().toLowerCase();
        const label = diagramCategoryLabel(i18n, category);
        expect(
          label.trim().length,
          `Empty ${locale.toUpperCase()} diagram category for ${category}`,
        ).toBeGreaterThan(0);
        expect(label).not.toBe(normalizedSlug);
        expect(label.startsWith("com.myoxus.")).toBe(false);
      }
    }
  });

  test("strips raw placeholders from Admin display titles while preserving fallback and plain titles", () => {
    const i18n = i18nWith({});
    const cases: Array<[string, string]> = [
      ["Arbeitstag · {{date}}", "Arbeitstag"],
      ["Übergabe · {{input.gegenstand}}", "Übergabe"],
      ["Daily - {{date}}", "Daily"],
      ["Sprint — {{input.name}}", "Sprint"],
      ["Daily ({{date}})", "Daily"],
      ["Daily [{{input.team}}]", "Daily"],
      ["Fokus · {{input.Besprechung}} · {{input.date.Datum}}", "Fokus"],
      ["1:1 · {{date}}", "1:1"],
      ["Daily / Weekly · {{input.date.Datum}}", "Daily / Weekly"],
      ["A (({{date}}) · ({{input.x}}) · B)", "A (B)"],
      ["Draft {{unclosed · {{date}}", "Draft {{unclosed"],
      ["Note {foo}", "Note {foo}"],
      ["{{date}}", "{{date}}"],
      ["Projektstatus", "Projektstatus"],
    ];

    for (const [raw, expected] of cases) {
      expect(formatTemplateDisplayTitle(raw)).toBe(expected);
      expect(
        templateDisplayTitle(
          i18n,
          entry({
            slug: "custom-template",
            source: TemplateSourceType.Bundle,
            title: raw,
          }),
        ),
      ).toBe(expected);
    }
  });
});
