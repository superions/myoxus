/**
 * INV-DE-TERM-1 & INV-DE-TERM-2: The binding German terminology rules from
 * `docs/dev/clients/i18n-glossary.md` hold in de.json.
 *
 * This test encodes the binding German glossary choices so a future translation
 * cannot silently drift back to "Kollektion", "Inhaber", "Workspace", or "OU".
 */
import { describe, expect, test } from "vitest";

import de from "./resources/de.json";

const values = Object.entries(de as Record<string, string>);

const stripInterpolation = (value: string): string =>
  value.replace(/\{\{[^}]+\}\}/g, "").replace(/\$t\([^)]+\)/g, "");

const countMatches = (pattern: RegExp): Array<[string, string]> =>
  values.filter(([, v]) => pattern.test(v));

// Exact technical allowlist for literal non-prose "workspace" tokens in de.json
// (telemetry categories, Prometheus label name, literal archive directory token,
// TypeScript code preview snippet, and invisible Spotlight search synonyms).
const WORKSPACE_TECHNICAL_ALLOWLIST = new Set([
  "admin.config.metrics.categories.desc",
  "admin.config.metrics.labelWorkspaceIdEnabled.desc",
  "admin.typography.preview.body.code-block",
]);

describe("INV-DE-TERM-1: de.json respects binding glossary terminology", () => {
  test('"Kollektion" is never used — always "Sammlung"', () => {
    const hits = countMatches(/\bKollekt/i);
    expect(hits, `Found ${hits.length} Kollektion-hits`).toHaveLength(0);
  });

  test('"Inhaber" is never used for "Owner" — always "Besitzer"', () => {
    // "Inhaber" could legitimately appear in unrelated contexts (e.g. Token-Inhaber),
    // but owner-of-workspace context must use Besitzer. P114-C-01 already converted
    // all owner-context occurrences; guard against regression.
    const hits = countMatches(/\bInhaber\b/);
    expect(hits, `Found ${hits.length} Inhaber-hits`).toHaveLength(0);
  });

  test('Sign-in uses "Anmelden" not "Einloggen"', () => {
    const hits = countMatches(/\bEinloggen\b|\bausloggen\b/i);
    expect(hits, `Found ${hits.length} Einloggen/Ausloggen-hits`).toHaveLength(
      0,
    );
  });

  test("Synchronisierung dominates over Synchronisation for non-compound contexts", () => {
    // Enforced weakly: at least 3× as many "Synchronisierung" as standalone
    // "Synchronisation" (i.e. Synchronisation not in compound form).
    const sierung = countMatches(/Synchronisierung/).length;
    // Standalone = not preceded by "-" (which would mark it as compound like Git-)
    const sation = values.filter(([, v]) =>
      /(?<!-)Synchronisation\b/.test(v),
    ).length;
    expect(sierung).toBeGreaterThanOrEqual(sation * 3);
  });

  test('"Workspace" is never used in visible German prose — always "Arbeitsbereich"', () => {
    const hits = values.filter(([key, value]) => {
      if (
        key.startsWith("admin.spotlight.keywords.") ||
        WORKSPACE_TECHNICAL_ALLOWLIST.has(key)
      ) {
        return false;
      }
      const stripped = stripInterpolation(value);
      const normalized =
        key === "admin.templates.import.bundle.upstream-hint"
          ? stripped.replace(/\bworkspace\//g, "")
          : stripped;
      return /workspace/i.test(normalized);
    });
    expect(
      hits,
      `Found ${hits.length} visible German Workspace-hit(s): ${hits.map(([k]) => k).join(", ")}`,
    ).toHaveLength(0);
  });
});

describe("INV-DE-TERM-2: de.json uses Organisationseinheit instead of OU/OUs, OE, or bare Einheit", () => {
  test('"OU" / "OUs" and "OE" abbreviations never appear in visible German prose', () => {
    const hits = values.filter(([key, value]) => {
      if (key.startsWith("admin.spotlight.keywords.")) {
        return false;
      }
      const text = stripInterpolation(value);
      return /\bOUs?\b|\bOEs?\b|\bOE-/.test(text);
    });
    expect(
      hits,
      `Found ${hits.length} visible German OU/OE-hit(s): ${hits.map(([k]) => k).join(", ")}`,
    ).toHaveLength(0);
  });

  test('bare "Einheit" / "Einheiten" never appear in admin.organization.* keys', () => {
    const hits = values.filter(([key, value]) => {
      if (!key.startsWith("admin.organization.")) {
        return false;
      }
      // Preserve explicit hyphenated compound role flags ("Stab-Einheit", "Struktur-Einheit").
      const text = stripInterpolation(value).replace(
        /\b(?:Stab|Struktur)-Einheit\b/g,
        "",
      );
      return /\bEinheit(?:en)?\b/.test(text);
    });
    expect(
      hits,
      `Found ${hits.length} bare Einheit-hit(s) in admin.organization.*: ${hits.map(([k]) => k).join(", ")}`,
    ).toHaveLength(0);
  });
});
