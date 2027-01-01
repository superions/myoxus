// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { ROUTES } from "@myoxus/routes";

export const ADMIN_SEARCH_SECTION_IDS = [
  "governance",
  "content",
  "integrations",
  "operations",
] as const;

export type AdminSearchSectionId = (typeof ADMIN_SEARCH_SECTION_IDS)[number];

export const ADMIN_SEARCH_SECTION_LABEL_KEYS = {
  governance: "admin.nav.group.governance",
  content: "admin.nav.group.content",
  integrations: "admin.nav.group.integrations",
  operations: "admin.nav.group.operations",
} as const satisfies Record<AdminSearchSectionId, string>;

export type AdminSearchIconId =
  | "dashboard"
  | "system"
  | "security"
  | "organization"
  | "audit-log"
  | "workspaces"
  | "storage"
  | "templates"
  | "documents"
  | "pdf-export"
  | "git-sync"
  | "performance"
  | "ai"
  | "design";

export interface AdminSearchTabDef {
  readonly id: string;
  readonly subtab?: string;
  readonly targetTab?: string;
  readonly labelKey: string;
  readonly keywordsKey?: string;
}

export interface AdminSearchRouteDef {
  readonly id: string;
  readonly section: AdminSearchSectionId;
  readonly to: string;
  readonly icon: AdminSearchIconId;
  readonly labelKey: string;
  readonly keywordsKey?: string;
  readonly tabs?: readonly AdminSearchTabDef[];
}

/**
 * Authoritative client-side catalog of all 14 Admin sidebar routes and their
 * verified URL-synced `?tab=...` destinations, grouped by the 4 sidebar
 * sections. Reuses existing `admin.nav.*` and page tab i18n keys.
 */
export const ADMIN_SEARCH_ROUTES: readonly AdminSearchRouteDef[] = [
  // Overview
  {
    id: "dashboard",
    section: "governance",
    to: ROUTES.admin.dashboard,
    icon: "dashboard",
    labelKey: "admin.nav.dashboard",
  },
  {
    id: "system",
    section: "operations",
    to: ROUTES.admin.system,
    icon: "system",
    labelKey: "admin.nav.system",
    tabs: [
      { id: "overview", labelKey: "admin.system.tab.overview" },
      {
        id: "mail",
        labelKey: "admin.system.tab.mail",
        keywordsKey: "admin.spotlight.keywords.system-mail",
      },
      {
        id: "observability",
        labelKey: "admin.system.tab.observability",
      },
      {
        id: "telemetry",
        targetTab: "observability",
        labelKey: "admin.system.tab.telemetry",
        keywordsKey: "admin.spotlight.keywords.system-telemetry",
      },
      {
        id: "metrics",
        targetTab: "observability",
        labelKey: "admin.system.tab.metrics",
        keywordsKey: "admin.spotlight.keywords.system-metrics",
      },
      { id: "localization", labelKey: "admin.system.tab.localization" },
      { id: "frontend", labelKey: "admin.system.tab.frontend" },
      {
        id: "logging",
        labelKey: "admin.system.tab.logging",
        keywordsKey: "admin.spotlight.keywords.system-logging",
      },
    ],
  },

  // Governance
  {
    id: "security",
    section: "governance",
    to: ROUTES.admin.security,
    icon: "security",
    labelKey: "admin.nav.security",
    tabs: [
      {
        id: "auth",
        labelKey: "admin.security.tab.auth",
        keywordsKey: "admin.spotlight.keywords.security-auth",
      },
      {
        id: "oauth",
        labelKey: "admin.security.tab.oauth",
        keywordsKey: "admin.spotlight.keywords.security-oauth",
      },
      {
        id: "saml",
        labelKey: "admin.security.tab.saml",
      },
      {
        id: "scim",
        labelKey: "admin.security.tab.scim",
      },
      {
        id: "cors",
        labelKey: "admin.security.tab.cors",
        keywordsKey: "admin.spotlight.keywords.security-cors",
      },
      {
        id: "captcha",
        labelKey: "admin.security.tab.captcha",
        keywordsKey: "admin.spotlight.keywords.security-captcha",
      },
    ],
  },
  {
    id: "organization",
    section: "governance",
    to: ROUTES.admin.organization.index,
    icon: "organization",
    labelKey: "admin.nav.organization",
    tabs: [
      { id: "overview", labelKey: "admin.organization.tab.overview" },
      { id: "units", labelKey: "admin.organization.tab.units" },
      { id: "unit-types", labelKey: "admin.organization.tab.unit-types" },
      { id: "organigram", labelKey: "admin.organization.tab.organigram" },
      { id: "members", labelKey: "admin.organization.tab.members" },
      { id: "policy", labelKey: "admin.organization.tab.policy" },
      { id: "requests", labelKey: "admin.organization.tab.requests" },
      { id: "import-export", labelKey: "admin.organization.tab.import-export" },
    ],
  },
  {
    id: "audit-log",
    section: "governance",
    to: ROUTES.admin.auditLog,
    icon: "audit-log",
    labelKey: "admin.nav.audit-log",
    keywordsKey: "admin.spotlight.keywords.audit-log",
  },

  // Content
  {
    id: "workspaces",
    section: "content",
    to: ROUTES.admin.workspaces,
    icon: "workspaces",
    labelKey: "admin.nav.workspaces",
  },
  {
    id: "storage",
    section: "operations",
    to: ROUTES.admin.storage,
    icon: "storage",
    labelKey: "admin.nav.storage",
    tabs: [
      {
        id: "workspace-storage",
        labelKey: "admin.storage.tab.workspace-storage",
      },
      {
        id: "blob-storage",
        labelKey: "admin.storage.tab.blob-storage",
        keywordsKey: "admin.spotlight.keywords.storage-blob",
      },
      {
        id: "orphaned",
        labelKey: "admin.storage.tab.orphaned-workspaces",
        keywordsKey: "admin.spotlight.keywords.storage-orphaned",
      },
    ],
  },
  {
    id: "templates",
    section: "content",
    to: ROUTES.admin.templates,
    icon: "templates",
    labelKey: "admin.nav.templates",
    tabs: [
      { id: "content", labelKey: "admin.templates.tab.content" },
      {
        id: "catalog",
        targetTab: "content",
        subtab: "catalog",
        labelKey: "admin.templates.tab.catalog",
      },
      {
        id: "default-policies",
        targetTab: "content",
        subtab: "default-policies",
        labelKey: "admin.templates.tab.default-policies",
      },
      {
        id: "import",
        targetTab: "content",
        subtab: "import",
        labelKey: "admin.templates.tab.import",
      },
      {
        id: "versions",
        targetTab: "content",
        subtab: "versions",
        labelKey: "admin.templates.tab.versions",
      },
      {
        id: "assignments",
        targetTab: "content",
        subtab: "assignments",
        labelKey: "admin.templates.tab.assignments",
      },
      {
        id: "jobs",
        targetTab: "content",
        subtab: "jobs",
        labelKey: "admin.templates.tab.jobs",
      },
      {
        id: "archive",
        targetTab: "content",
        subtab: "archive",
        labelKey: "admin.templates.tab.archive",
      },
      {
        id: "pdf",
        labelKey: "admin.templates.tab.pdf",
        keywordsKey: "admin.spotlight.keywords.pdf-templates",
      },
      {
        id: "pdf-templates",
        targetTab: "pdf",
        subtab: "templates",
        labelKey: "admin.pdf-export.tab.templates",
        keywordsKey: "admin.spotlight.keywords.pdf-templates",
      },
      {
        id: "pdf-workspaces",
        targetTab: "pdf",
        subtab: "workspaces",
        labelKey: "admin.pdf-export.tab.workspaces",
      },
      {
        id: "mail",
        labelKey: "admin.templates.mail.title",
        keywordsKey: "admin.spotlight.keywords.mail-templates",
      },
      {
        id: "html",
        labelKey: "admin.templates.html.title",
        keywordsKey: "admin.spotlight.keywords.html-templates",
      },
      { id: "settings", labelKey: "admin.templates.tab.settings" },
    ],
  },
  {
    id: "documents",
    section: "content",
    to: ROUTES.admin.documents,
    icon: "documents",
    labelKey: "admin.nav.documents",
    tabs: [
      { id: "overview", labelKey: "admin.documents.tab.overview" },
      { id: "metadata", labelKey: "admin.documents.tab.metadata" },
      { id: "status", labelKey: "admin.documents.tab.status" },
      { id: "types", labelKey: "admin.documents.tab.types" },
      { id: "values", labelKey: "admin.documents.tab.value-lists" },
      { id: "versioning", labelKey: "admin.documents.tab.versioning" },
      {
        id: "audit",
        labelKey: "admin.documents.tab.audit",
        keywordsKey: "admin.spotlight.keywords.audit-log",
      },
    ],
  },
  {
    id: "pdf-export",
    section: "content",
    to: ROUTES.admin.pdfExport,
    icon: "pdf-export",
    labelKey: "admin.nav.pdf-export",
    tabs: [
      { id: "brand", labelKey: "admin.pdf-export.tab.brand" },
      {
        id: "icc",
        labelKey: "admin.pdf-export.tab.icc",
        keywordsKey: "admin.spotlight.keywords.pdf-icc",
      },
      { id: "jobs", labelKey: "admin.pdf-export.tab.jobs" },
      { id: "settings", labelKey: "admin.pdf-export.tab.settings" },
    ],
  },

  // Operations
  {
    id: "git-sync",
    section: "integrations",
    to: ROUTES.admin.gitSync,
    icon: "git-sync",
    labelKey: "admin.nav.git-sync",
    tabs: [
      {
        id: "policy",
        labelKey: "admin.git-sync.tab.policy",
        keywordsKey: "admin.spotlight.keywords.git-sync-policy",
      },
      { id: "activity", labelKey: "admin.git-sync.tab.activity" },
      { id: "operations", labelKey: "admin.git-sync.tab.operations" },
      { id: "storage", labelKey: "admin.git-sync.tab.storage" },
      { id: "profiles", labelKey: "admin.git-sync.tab.profiles" },
    ],
  },
  {
    id: "performance",
    section: "operations",
    to: ROUTES.admin.performance,
    icon: "performance",
    labelKey: "admin.nav.performance",
    tabs: [
      { id: "overview", labelKey: "admin.performance.tab.overview" },
      { id: "queues", labelKey: "admin.queue.tab.queues" },
      {
        id: "queue-settings",
        targetTab: "queues",
        subtab: "settings",
        labelKey: "admin.queue.tab.settings",
      },
      { id: "server-tuning", labelKey: "admin.performance.tab.server-tuning" },
      {
        id: "websockets",
        targetTab: "sync-pipeline",
        labelKey: "admin.performance.tab.websockets",
      },
      { id: "sync-pipeline", labelKey: "admin.performance.tab.sync-pipeline" },
      {
        id: "previews",
        targetTab: "sync-pipeline",
        labelKey: "admin.performance.tab.previews",
      },
      {
        id: "limits",
        labelKey: "admin.performance.tab.limits",
        keywordsKey: "admin.spotlight.keywords.performance-limits",
      },
    ],
  },
  {
    id: "ai",
    section: "integrations",
    to: ROUTES.admin.ai,
    icon: "ai",
    labelKey: "admin.nav.ai",
    tabs: [
      {
        id: "copilot",
        labelKey: "admin.ai.copilot",
        keywordsKey: "admin.spotlight.keywords.ai-copilot",
      },
      { id: "transcription", labelKey: "admin.transcription.title" },
      {
        id: "indexer",
        labelKey: "admin.ai.indexer",
        keywordsKey: "admin.spotlight.keywords.ai-indexer",
      },
      {
        id: "mcp",
        labelKey: "admin.ai.mcp",
        keywordsKey: "admin.spotlight.keywords.ai-mcp",
      },
    ],
  },

  // Appearance
  {
    id: "design",
    section: "content",
    to: ROUTES.admin.design,
    icon: "design",
    labelKey: "admin.nav.design",
    tabs: [
      { id: "overview", labelKey: "admin.design.tab.overview" },
      { id: "colors", labelKey: "admin.design.tab.colors" },
      { id: "typography", labelKey: "admin.typography.title" },
      {
        id: "typography",
        subtab: "hierarchy",
        labelKey: "admin.typography.tab.hierarchy",
      },
      {
        id: "typography",
        subtab: "body",
        labelKey: "admin.typography.tab.body",
      },
      {
        id: "typography",
        subtab: "inline",
        labelKey: "admin.typography.tab.inline",
      },
      {
        id: "typography",
        subtab: "styles",
        labelKey: "admin.typography.tab.styles",
      },
      {
        id: "typography",
        subtab: "presets",
        labelKey: "admin.typography.tab.presets",
      },
      { id: "fonts", labelKey: "admin.design.tab.fonts" },
      {
        id: "fonts",
        subtab: "font-library",
        labelKey: "admin.typography.tab.font-library",
      },
      {
        id: "fonts",
        subtab: "editor-fonts",
        labelKey: "admin.typography.tab.editor-fonts",
      },
      { id: "branding", labelKey: "admin.design.tab.branding" },
    ],
  },
] as const;

export interface AdminSearchEntry {
  readonly id: string;
  readonly section: AdminSearchSectionId;
  readonly group: string;
  readonly label: string;
  readonly description: string;
  readonly to: string;
  readonly icon: AdminSearchIconId;
  readonly keywords: readonly string[];
}

export interface AdminSearchGroup {
  readonly section: AdminSearchSectionId;
  readonly group: string;
  readonly entries: readonly AdminSearchEntry[];
}

function splitKeywords(raw: string): string[] {
  const normalized = raw.trim().replace(/\s+/g, " ");
  if (!normalized) return [];
  const tokens = normalized
    .split(/[\s,]+/)
    .map((token) => token.trim())
    .filter(Boolean);
  return tokens.includes(normalized) ? tokens : [normalized, ...tokens];
}

/**
 * Projects `ADMIN_SEARCH_ROUTES` into localized section groups suitable for
 * Mantine `<Spotlight actions={...} />`.
 */
export function buildAdminSearchGroups(
  translate: (key: string) => string,
): AdminSearchGroup[] {
  const bySection = new Map<AdminSearchSectionId, AdminSearchEntry[]>(
    ADMIN_SEARCH_SECTION_IDS.map((section) => [section, []]),
  );

  for (const route of ADMIN_SEARCH_ROUTES) {
    const groupLabel = translate(
      ADMIN_SEARCH_SECTION_LABEL_KEYS[route.section],
    );
    const routeLabel = translate(route.labelKey);
    const routeKeywords = route.keywordsKey
      ? splitKeywords(translate(route.keywordsKey))
      : [];
    const bucket = bySection.get(route.section)!;

    bucket.push({
      id: `route:${route.id}`,
      section: route.section,
      group: groupLabel,
      label: routeLabel,
      description: groupLabel,
      to: route.to,
      icon: route.icon,
      keywords: [groupLabel, route.id, ...routeKeywords],
    });

    for (const tab of route.tabs ?? []) {
      const tabLabel = translate(tab.labelKey);
      const tabKeywords = tab.keywordsKey
        ? splitKeywords(translate(tab.keywordsKey))
        : [];
      const entryId = tab.subtab
        ? `${route.id}:${tab.id}:${tab.subtab}`
        : `${route.id}:${tab.id}`;
      const queryTab = tab.targetTab ?? tab.id;
      const targetUrl = tab.subtab
        ? `${route.to}?tab=${queryTab}&subtab=${tab.subtab}`
        : `${route.to}?tab=${queryTab}`;
      const parentTab = tab.subtab
        ? ((route.tabs ?? []).find(
            (candidate) =>
              !candidate.subtab &&
              !candidate.targetTab &&
              candidate.id === queryTab,
          ) ??
          (route.tabs ?? []).find(
            (candidate) =>
              !candidate.subtab &&
              (candidate.targetTab ?? candidate.id) === queryTab,
          ))
        : undefined;
      const description = parentTab
        ? `${routeLabel} · ${translate(parentTab.labelKey)}`
        : routeLabel;
      bucket.push({
        id: entryId,
        section: route.section,
        group: groupLabel,
        label: tabLabel,
        description,
        to: targetUrl,
        icon: route.icon,
        keywords: [
          groupLabel,
          routeLabel,
          route.id,
          tab.id,
          ...(tab.subtab ? [tab.subtab] : []),
          ...tabKeywords,
        ],
      });
    }
  }

  return ADMIN_SEARCH_SECTION_IDS.map((section) => ({
    section,
    group: translate(ADMIN_SEARCH_SECTION_LABEL_KEYS[section]),
    entries: bySection.get(section) ?? [],
  }));
}

/**
 * Pure mirror of Mantine Spotlight's built-in filter (`label`, `description`,
 * and `keywords` substring matching) for deterministic catalog tests.
 */
export function filterAdminSearchGroups(
  rawQuery: string,
  groups: readonly AdminSearchGroup[],
): AdminSearchGroup[] {
  const query = rawQuery.trim().toLowerCase();
  if (!query) return [...groups];

  const filtered: AdminSearchGroup[] = [];
  for (const group of groups) {
    const entries = group.entries.filter(
      (entry) =>
        entry.label.toLowerCase().includes(query) ||
        entry.description.toLowerCase().includes(query) ||
        entry.keywords.join(",").toLowerCase().includes(query),
    );
    if (entries.length > 0) {
      filtered.push({ ...group, entries });
    }
  }
  return filtered;
}
