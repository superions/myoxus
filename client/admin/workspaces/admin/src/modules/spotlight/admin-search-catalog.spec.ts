// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import de from "../../../../../../libs/i18n/src/resources/de.json";
import en from "../../../../../../libs/i18n/src/resources/en.json";
import es from "../../../../../../libs/i18n/src/resources/es.json";
import fr from "../../../../../../libs/i18n/src/resources/fr.json";
import { describe, expect, test } from "vitest";

import {
  ADMIN_SEARCH_ROUTES,
  ADMIN_SEARCH_SECTION_IDS,
  ADMIN_SEARCH_SECTION_LABEL_KEYS,
  buildAdminSearchGroups,
  filterAdminSearchGroups,
} from "./admin-search-catalog";

const LOCALES = {
  en: en as Record<string, string>,
  de: de as Record<string, string>,
  fr: fr as Record<string, string>,
  es: es as Record<string, string>,
};

function createTranslator(locale: keyof typeof LOCALES) {
  const dict = LOCALES[locale];
  return (key: string) => {
    const value = dict[key];
    expect(value, `Missing ${locale} translation for ${key}`).toBeTruthy();
    return value;
  };
}

describe("admin-search-catalog", () => {
  test("indexes all 14 routes and verified tabs with unique IDs, /adminfrontend/ paths, and valid sidebar groups", () => {
    expect(ADMIN_SEARCH_ROUTES).toHaveLength(14);

    const groups = buildAdminSearchGroups(createTranslator("en"));
    expect(groups.map((group) => group.section)).toEqual([
      ...ADMIN_SEARCH_SECTION_IDS,
    ]);
    expect(groups.map((group) => group.group)).toEqual(
      ADMIN_SEARCH_SECTION_IDS.map(
        (section) => LOCALES.en[ADMIN_SEARCH_SECTION_LABEL_KEYS[section]],
      ),
    );

    const entries = groups.flatMap((group) => group.entries);
    const ids = entries.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);

    for (const entry of entries) {
      expect(entry.to.startsWith("/adminfrontend/")).toBe(true);
      expect(ADMIN_SEARCH_SECTION_IDS).toContain(entry.section);
      expect(entry.label.trim().length).toBeGreaterThan(0);
      expect(entry.description.trim().length).toBeGreaterThan(0);
    }
  });

  test("resolves every referenced catalog key across EN, DE, FR, and ES", () => {
    for (const locale of ["en", "de", "fr", "es"] as const) {
      const groups = buildAdminSearchGroups(createTranslator(locale));
      expect(groups).toHaveLength(4);
      expect(groups.flatMap((group) => group.entries).length).toBeGreaterThan(
        70,
      );
    }
  });

  test("filters accurately by domain keywords and localized labels", () => {
    const enGroups = buildAdminSearchGroups(createTranslator("en"));
    const matchTo = (query: string, groups = enGroups) =>
      filterAdminSearchGroups(query, groups)
        .flatMap((group) => group.entries)
        .map((entry) => entry.to);

    expect(matchTo("SMTP")).toContain("/adminfrontend/system?tab=mail");
    expect(matchTo("OIDC")).toContain("/adminfrontend/security?tab=oauth");
    expect(matchTo("SSO")).toContain("/adminfrontend/security?tab=oauth");
    expect(matchTo("SAML")).toContain("/adminfrontend/security?tab=saml");
    expect(matchTo("SCIM")).toContain("/adminfrontend/security?tab=scim");
    expect(matchTo("TLS")).toContain("/adminfrontend/security?tab=auth");
    expect(matchTo("CAPTCHA")).toContain("/adminfrontend/security?tab=captcha");
    expect(matchTo("CORS")).toContain("/adminfrontend/security?tab=cors");
    expect(matchTo("ICC")).toContain("/adminfrontend/pdf-export?tab=icc");
    expect(matchTo("Typst")).toContain("/adminfrontend/templates?tab=pdf");
    expect(matchTo("Typst")).toContain(
      "/adminfrontend/templates?tab=pdf&subtab=templates",
    );
    expect(matchTo("Mail")).toContain("/adminfrontend/templates?tab=mail");
    expect(matchTo("HTML")).toContain("/adminfrontend/templates?tab=html");
    expect(matchTo("MCP")).toContain("/adminfrontend/ai?tab=mcp");
    expect(matchTo("Ollama")).toContain("/adminfrontend/ai?tab=copilot");
    expect(matchTo("Orphaned")).toContain(
      "/adminfrontend/storage?tab=orphaned",
    );
    expect(matchTo("Retention")).toContain(
      "/adminfrontend/system?tab=observability",
    );
    expect(matchTo("Audit")).toContain("/adminfrontend/audit-log");
    expect(matchTo("Typography")).toContain(
      "/adminfrontend/design?tab=typography",
    );
    expect(matchTo("Fonts")).toContain("/adminfrontend/design?tab=fonts");
    expect(matchTo("Queues")).toContain(
      "/adminfrontend/performance?tab=queues",
    );
    expect(matchTo("WebSockets")).toContain(
      "/adminfrontend/performance?tab=sync-pipeline",
    );

    const deGroups = buildAdminSearchGroups(createTranslator("de"));
    expect(matchTo("Prüfprotokoll", deGroups)).toContain(
      "/adminfrontend/audit-log",
    );
    expect(matchTo("Farbprofil", deGroups)).toContain(
      "/adminfrontend/pdf-export?tab=icc",
    );
    expect(matchTo("E-Mail", deGroups)).toContain(
      "/adminfrontend/templates?tab=mail",
    );
    expect(matchTo("Öffentliche Seiten", deGroups)).toContain(
      "/adminfrontend/templates?tab=html",
    );

    const frGroups = buildAdminSearchGroups(createTranslator("fr"));
    expect(matchTo("orphelins", frGroups)).toContain(
      "/adminfrontend/storage?tab=orphaned",
    );

    const esGroups = buildAdminSearchGroups(createTranslator("es"));
    expect(matchTo("huérfanos", esGroups)).toContain(
      "/adminfrontend/storage?tab=orphaned",
    );
  });

  test("uses non-redundant route descriptions for top-level tabs and route · parent-tab descriptions for nested subtabs", () => {
    const deGroups = buildAdminSearchGroups(createTranslator("de"));
    const byId = new Map(
      deGroups
        .flatMap((group) => group.entries)
        .map((entry) => [entry.id, entry]),
    );

    expect(byId.get("security:saml")?.description).toBe(
      LOCALES.de["admin.nav.security"],
    );
    expect(byId.get("security:scim")?.description).toBe(
      LOCALES.de["admin.nav.security"],
    );
    expect(byId.get("security:auth")?.description).toBe(
      LOCALES.de["admin.nav.security"],
    );
    expect(byId.get("performance:queue-settings:settings")?.description).toBe(
      `${LOCALES.de["admin.nav.performance"]} · ${LOCALES.de["admin.queue.tab.queues"]}`,
    );
    expect(byId.get("design:typography:hierarchy")?.description).toBe(
      `${LOCALES.de["admin.nav.design"]} · ${LOCALES.de["admin.typography.title"]}`,
    );
    expect(byId.get("design:fonts:font-library")?.description).toBe(
      `${LOCALES.de["admin.nav.design"]} · ${LOCALES.de["admin.design.tab.fonts"]}`,
    );

    for (const entry of byId.values()) {
      if (!entry.id.startsWith("route:")) {
        expect(entry.description).not.toContain(` · ${entry.label}`);
      }
    }
  });
});
