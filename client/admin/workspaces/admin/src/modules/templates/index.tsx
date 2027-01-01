/**
 * Unified Admin Templates page.
 *
 * Consolidates all template families under `/adminfrontend/templates` with a
 * calm 2-level navigation hierarchy (`AdminSubnav` Level 1 + pill `Tabs`
 * Level 2 in dedicated section components):
 *   - **content** — Document, Building Block, Presentation & Diagram Registry
 *     (`catalog | default-policies | import | versions | assignments | jobs | archive`)
 *   - **pdf** — Typst PDF Templates & Workspace Assignments
 *     (`templates | workspaces`)
 *   - **mail** — Sparse Email Template & Layout Overrides
 *   - **html** — Standard Public/Workspace/Private/RSVP HTML Page Overrides
 *   - **settings** — Shared template root & Template Registry configuration
 *
 * Preserves backward-compatible legacy top-level query aliases
 * (`?tab=catalog|default-policies|import|versions|assignments|jobs|archive`).
 */
import { TemplateSlotScope, TemplateSlotStatus } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  MetricStack,
  Stack,
  StatusDot,
  Tabs,
  TabsContent,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useState } from "react";

import { AdminPageFrame, AdminPageScroll, AdminSubnav } from "../admin-shell";
import { ADMIN_TAB_SYNC_EVENT, useUrlSyncedAdminTab } from "../admin-tabs";
import { useRevalidateServerConfig } from "../common";
import { usePdfTemplatesQuery } from "../pdf-export/api";
import { type AppConfig } from "../settings/config";
import type { AdminConfigSchemaSnapshot } from "../settings/use-admin-config-contract";
import { useAppConfig } from "../settings/use-app-config";
import { useTemplateCatalogQuery } from "./api";
import {
  CONTENT_SUBTAB_IDS,
  ContentTemplatesSection,
} from "./content-templates-section";
import { HtmlTemplatesTab } from "./html-templates-tab";
import { MailTemplatesTab } from "./mail-templates-tab";
import { PDF_SUBTAB_IDS, PdfTemplatesSection } from "./pdf-templates-section";
import { SettingsTab } from "./settings-tab";
import { useTemplateSlotOverridesQuery } from "./slot-overrides/api";

// ---------------------------------------------------------------------------
// Shared Props Interface
// ---------------------------------------------------------------------------

/**
 * Props shared by config-based tab components (Settings).
 */
export interface TemplateSettingsTabProps {
  schema?: AdminConfigSchemaSnapshot | null;
  appConfig: AppConfig;
  patchedAppConfig: AppConfig;
  onUpdate: (path: string, value: any) => void;
  onSaveGroup: (module: string) => Promise<void>;
  onResetGroup: (module: string) => void;
  isGroupDirty: (module: string) => boolean;
  isGroupSaving: (module: string) => boolean;
  getGroupVersion: (module: string) => number;
  fieldErrorsByPath: Record<string, { message: string }>;
}

// ---------------------------------------------------------------------------
// Tab Contracts & Legacy URL Aliases
// ---------------------------------------------------------------------------

const TOP_TAB_IDS = ["content", "pdf", "mail", "html", "settings"] as const;
type TopTabId = (typeof TOP_TAB_IDS)[number];

function topTabLabel(i18n: ReturnType<typeof useI18n>, value: TopTabId): string {
  switch (value) {
    case "content":
      return i18n.t("admin.templates.tab.content");
    case "pdf":
      return i18n.t("admin.templates.tab.pdf");
    case "mail":
      return i18n.t("admin.common.email");
    case "html":
      return i18n.t("admin.templates.tab.html");
    case "settings":
      return i18n.t("admin.templates.tab.settings");
  }
}

const CLEAR_SUBTAB = ["subtab"] as const;

const LEGACY_CONTENT_SUBTAB_SET = new Set<string>(CONTENT_SUBTAB_IDS);

/**
 * Rewrite pre-UT10 top-level `?tab=<contentSubtab>` bookmarks in place to
 * `?subtab=<contentSubtab>` (eliding default `tab=content`, or clean root for
 * default `catalog`).
 */
function normalizeLegacyTemplateUrl(): boolean {
  if (typeof window === "undefined") return false;
  const url = new URL(window.location.href);
  const currentTab = url.searchParams.get("tab");
  if (!currentTab || !LEGACY_CONTENT_SUBTAB_SET.has(currentTab)) {
    return false;
  }
  url.searchParams.delete("tab");
  if (currentTab === "catalog") {
    url.searchParams.delete("subtab");
  } else {
    url.searchParams.set("subtab", currentTab);
  }
  window.history.replaceState(
    window.history.state,
    "",
    `${url.pathname}${url.search}${url.hash}`,
  );
  return true;
}

// ---------------------------------------------------------------------------
// Main Page
// ---------------------------------------------------------------------------

export function TemplatesPage() {
  const i18n = useI18n();
  // Normalize legacy bookmarks once before tab hooks read `window.location.search`.
  useState(normalizeLegacyTemplateUrl);

  const [activeTab, setActiveTab] = useUrlSyncedAdminTab(
    TOP_TAB_IDS,
    "content",
    { clearParams: CLEAR_SUBTAB },
  );
  const [contentSubtab, setContentSubtab] = useUrlSyncedAdminTab(
    CONTENT_SUBTAB_IDS,
    "catalog",
    { paramName: "subtab" },
  );
  const [pdfSubtab, setPdfSubtab] = useUrlSyncedAdminTab(
    PDF_SUBTAB_IDS,
    "templates",
    { paramName: "subtab" },
  );

  useEffect(() => {
    if (typeof window === "undefined") return;
    const syncLegacy = () => {
      if (normalizeLegacyTemplateUrl()) {
        window.dispatchEvent(new Event(ADMIN_TAB_SYNC_EVENT));
      }
    };
    window.addEventListener("popstate", syncLegacy);
    window.addEventListener(ADMIN_TAB_SYNC_EVENT, syncLegacy);
    return () => {
      window.removeEventListener("popstate", syncLegacy);
      window.removeEventListener(ADMIN_TAB_SYNC_EVENT, syncLegacy);
    };
  }, []);

  const handleTopTabChange = useCallback(
    (next: string) => {
      setActiveTab(next);
      if (typeof window !== "undefined") {
        // Re-sync subtab hooks after `clearParams: ["subtab"]` clears `subtab`.
        window.dispatchEvent(new Event(ADMIN_TAB_SYNC_EVENT));
      }
    },
    [setActiveTab],
  );

  const {
    schema,
    appConfig,
    update,
    saveGroup,
    resetGroup,
    patchedAppConfig,
    isGroupDirty,
    isGroupSaving,
    getGroupVersion,
    fieldErrorsByPath = {},
    isLoading,
    schemaError,
    valuesError,
  } = useAppConfig();
  const revalidateServerConfig = useRevalidateServerConfig();

  const catalogSummary = useTemplateCatalogQuery({ skip: 0, take: 1 });
  const pdfTemplatesSummary = usePdfTemplatesQuery(false);
  const mailSlotsSummary = useTemplateSlotOverridesQuery(
    TemplateSlotScope.MAIL,
  );
  const htmlSlotsSummary = useTemplateSlotOverridesQuery(
    TemplateSlotScope.HTML,
  );

  const formatNumber = (value: number) =>
    new Intl.NumberFormat(i18n.language).format(value);

  const hasLoadedConfig =
    !isLoading &&
    !schemaError &&
    !valuesError &&
    Object.keys(appConfig ?? {}).length > 0;
  const registryCfg = appConfig.template_registry as
    | Record<string, unknown>
    | undefined;
  const registryEnabled =
    typeof registryCfg?.enabled === "boolean" ? registryCfg.enabled : null;

  const contentCountReady =
    !catalogSummary.isLoading && !catalogSummary.error;
  const pdfCountReady =
    !pdfTemplatesSummary.isLoading && !pdfTemplatesSummary.error;
  const incompatiblePdfCount = pdfTemplatesSummary.templates.filter(
    (tpl) =>
      tpl.deletedAt === null &&
      "engineCompatible" in tpl &&
      tpl.engineCompatible === false,
  ).length;
  const incompatibleMailCount = mailSlotsSummary.slots.filter(
    (slot) => slot.status === TemplateSlotStatus.INCOMPATIBLE,
  ).length;
  const incompatibleHtmlCount = htmlSlotsSummary.slots.filter(
    (slot) => slot.status === TemplateSlotStatus.INCOMPATIBLE,
  ).length;

  const handleSaveGroup = useCallback(
    async (module: string) => {
      await saveGroup(module);
      await revalidateServerConfig();
    },
    [saveGroup, revalidateServerConfig],
  );

  const configProps: TemplateSettingsTabProps = {
    schema,
    appConfig,
    patchedAppConfig,
    onUpdate: update,
    onSaveGroup: handleSaveGroup,
    onResetGroup: resetGroup,
    isGroupDirty,
    isGroupSaving,
    getGroupVersion,
    fieldErrorsByPath,
  };

  return (
    <AdminPageFrame
      title={i18n.t("admin.templates.title")}
      routeAnchor="admin-route-templates"
      actions={
        <MetricStack
          data-testid="templates-status-summary"
          rows={[
            {
              label: i18n.t("admin.templates.tab.content"),
              value: contentCountReady ? (
                <Badge
                  tone={catalogSummary.totalCount > 0 ? "success" : "neutral"}
                >
                  {formatNumber(catalogSummary.totalCount)}
                </Badge>
              ) : (
                "—"
              ),
            },
            {
              label: i18n.t("admin.templates.summary.pdf"),
              value: pdfCountReady ? (
                <Badge
                  tone={
                    incompatiblePdfCount > 0
                      ? "warning"
                      : pdfTemplatesSummary.templates.length > 0
                        ? "success"
                        : "neutral"
                  }
                >
                  {formatNumber(pdfTemplatesSummary.templates.length)}
                </Badge>
              ) : (
                "—"
              ),
            },
            {
              label: i18n.t("admin.templates.summary.registry"),
              value:
                hasLoadedConfig && registryEnabled !== null ? (
                  <Badge tone={registryEnabled ? "success" : "neutral"}>
                    {i18n.t(
                      registryEnabled
                        ? "admin.common.active"
                        : "admin.common.disabled",
                    )}
                  </Badge>
                ) : (
                  "—"
                ),
            },
          ]}
        />
      }
    >
      <Tabs
        value={activeTab}
        onValueChange={handleTopTabChange}
        layout="page"
        variant="default"
      >
        <AdminSubnav
          items={TOP_TAB_IDS.map((value) => {
            const tabDirty =
              value === "settings" &&
              (isGroupDirty("templates") || isGroupDirty("template_registry"));
            const hasPdfWarning = value === "pdf" && incompatiblePdfCount > 0;
            const hasMailWarning =
              value === "mail" && incompatibleMailCount > 0;
            const hasHtmlWarning =
              value === "html" && incompatibleHtmlCount > 0;
            return {
              value,
              label: topTabLabel(i18n, value),
              testId: `templates-tab-${value}`,
              badge:
                tabDirty ||
                hasPdfWarning ||
                hasMailWarning ||
                hasHtmlWarning ? (
                  <StatusDot tone="warning" />
                ) : undefined,
            };
          })}
        />
        <AdminPageScroll>
          <Stack>
            <TabsContent value="content" layout="stack">
              {activeTab === "content" ? (
                <ContentTemplatesSection
                  activeSubtab={contentSubtab}
                  onSubtabChange={setContentSubtab}
                />
              ) : null}
            </TabsContent>

            <TabsContent value="pdf" layout="stack">
              {activeTab === "pdf" ? (
                <PdfTemplatesSection
                  activeSubtab={pdfSubtab}
                  onSubtabChange={setPdfSubtab}
                />
              ) : null}
            </TabsContent>

            <TabsContent value="mail" layout="stack">
              {activeTab === "mail" ? <MailTemplatesTab /> : null}
            </TabsContent>

            <TabsContent value="html" layout="stack">
              {activeTab === "html" ? <HtmlTemplatesTab /> : null}
            </TabsContent>

            <TabsContent value="settings" layout="stack">
              {activeTab === "settings" ? (
                <SettingsTab {...configProps} />
              ) : null}
            </TabsContent>
          </Stack>
        </AdminPageScroll>
      </Tabs>
    </AdminPageFrame>
  );
}

export { TemplatesPage as Component };
