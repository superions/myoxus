/**
 * PDF Export / Brand Assets / ICC — Admin page.
 *
 * Top-level operational page for the PDF-Export V2 admin surface. Hosts four
 * operational tabs (PDF template management and workspace assignments live
 * under `/adminfrontend/templates?tab=pdf` with backward-compatible legacy
 * `?tab=templates` and `?tab=workspaces` redirects):
 *
 *  - **Brand Assets** — per-workspace logo, colors, paper-size,
 *    locale, color profile, image quality, ligatures.
 *  - **ICC Profiles** — color profiles for L1 brand color management.
 *  - **Render Jobs** — admin view of PDF render jobs (queued / running /
 *    failed) for diagnostics.
 *  - **Settings** — global PDF export limits + doc-versioning auto-trigger
 *    rules.
 */
import { useI18n } from "@myoxus/i18n";
import { ExternalLinkIcon } from "@myoxus/icons/react";
import { ROUTES } from "@myoxus/routes";
import {
  Badge,
  Button,
  Group,
  MetricStack,
  SettingsDetailHeader,
  Stack,
  Tabs,
  TabsContent,
} from "@myoxus/ui-facade";
import { useCallback, useEffect } from "react";
import { Navigate, useInRouterContext, useLocation, useNavigate } from "react-router";

import { AdminPageFrame, AdminPageScroll, AdminSubnav } from "../admin-shell";
import { ADMIN_TAB_SYNC_EVENT, useUrlSyncedAdminTab } from "../admin-tabs";
import {
  useAdminPdfExportJobsQuery,
  usePdfIccProfilesQuery,
  usePdfTemplatesQuery,
} from "./api";
import { BrandAssetsTab } from "./components/brand-assets-tab";
import { IccProfilesTab } from "./components/icc-profiles-tab";
import { JobsTab } from "./components/jobs-tab";
import { SettingsTab } from "./components/settings-tab";

const TAB_IDS = ["brand", "icc", "jobs", "settings"] as const;
type PdfExportTabId = (typeof TAB_IDS)[number];

function pdfExportTabLabel(
  i18n: ReturnType<typeof useI18n>,
  value: PdfExportTabId,
): string {
  switch (value) {
    case "brand":
      return i18n.t("admin.pdf-export.tab.brand");
    case "icc":
      return i18n.t("admin.pdf-export.tab.icc");
    case "jobs":
      return i18n.t("admin.pdf-export.tab.jobs");
    case "settings":
      return i18n.t("admin.pdf-export.tab.settings");
  }
}

const PDF_TEMPLATES_URL = `${ROUTES.admin.templates}?tab=pdf`;

function legacyPdfTemplatesRedirectTarget(search: string): string | null {
  const tab = new URLSearchParams(search).get("tab");
  if (tab === "templates") {
    return PDF_TEMPLATES_URL;
  }
  if (tab === "workspaces") {
    return `${ROUTES.admin.templates}?tab=pdf&subtab=workspaces`;
  }
  return null;
}

function ManagePdfTemplatesButton({
  label,
  onNavigate,
}: {
  label: string;
  onNavigate: () => void;
}) {
  return (
    <Button
      variant="secondary"
      prefix={<ExternalLinkIcon aria-hidden />}
      onClick={onNavigate}
      data-testid="pdf-export-manage-templates-link"
    >
      {label}
    </Button>
  );
}

function PdfExportPageContent({
  onManageTemplates,
}: {
  onManageTemplates: () => void;
}) {
  const i18n = useI18n();
  const [activeTab, setActiveTab] = useUrlSyncedAdminTab(TAB_IDS, "brand");
  const templatesQuery = usePdfTemplatesQuery(false);
  const iccProfilesQuery = usePdfIccProfilesQuery();
  // Match JobsTab's `{ limit: 100 }` SWR key without starting background polling on non-Jobs tabs.
  const jobsQuery = useAdminPdfExportJobsQuery(
    { limit: 100 },
    { refreshInterval: 0 },
  );

  const formatNumber = (value: number) =>
    new Intl.NumberFormat(i18n.language).format(value);

  const templatesReady = !templatesQuery.error && !templatesQuery.isLoading;
  const iccReady = !iccProfilesQuery.error && !iccProfilesQuery.isLoading;
  const jobsReady = !jobsQuery.error && !jobsQuery.isLoading;

  const failedJobs = jobsQuery.jobs.filter(
    (job) => job.status === "failed",
  ).length;
  const activeJobs = jobsQuery.jobs.filter(
    (job) => job.status === "queued" || job.status === "running",
  ).length;
  const recentJobs = jobsQuery.jobs.length;

  const jobsSummaryValue = !jobsReady ? (
    "—"
  ) : failedJobs > 0 ? (
    <Badge tone="error">
      {i18n.t("admin.pdf-export.summary.jobs-failed", {
        count: formatNumber(failedJobs),
      })}
    </Badge>
  ) : activeJobs > 0 ? (
    <Badge tone="info">
      {i18n.t("admin.pdf-export.summary.jobs-active", {
        count: formatNumber(activeJobs),
      })}
    </Badge>
  ) : (
    <Badge tone={recentJobs > 0 ? "success" : "neutral"}>
      {i18n.t("admin.pdf-export.summary.jobs-recent", {
        count: formatNumber(recentJobs),
      })}
    </Badge>
  );

  return (
    <AdminPageFrame
      title={i18n.t("admin.pdf-export.title")}
      routeAnchor="admin-route-pdf-export"
      testId="pdf-export-admin-module"
      actions={
        <Group gap="lg" align="center" wrap="wrap">
          <ManagePdfTemplatesButton
            label={i18n.t("admin.pdf-export.action.manage-templates")}
            onNavigate={onManageTemplates}
          />
          <MetricStack
            data-testid="pdf-export-status-summary"
            rows={[
              {
                label: i18n.t("admin.pdf-export.summary.active-templates"),
                value: templatesReady ? (
                  <Badge
                    tone={
                      templatesQuery.templates.length > 0
                        ? "success"
                        : "neutral"
                    }
                  >
                    {formatNumber(templatesQuery.templates.length)}
                  </Badge>
                ) : (
                  "—"
                ),
              },
              {
                label: i18n.t("admin.pdf-export.tab.icc"),
                value: iccReady ? (
                  <Badge
                    tone={
                      iccProfilesQuery.profiles.length > 0 ? "info" : "neutral"
                    }
                  >
                    {formatNumber(iccProfilesQuery.profiles.length)}
                  </Badge>
                ) : (
                  "—"
                ),
              },
              {
                label: i18n.t("admin.pdf-export.tab.jobs"),
                value: jobsSummaryValue,
              },
            ]}
          />
        </Group>
      }
    >
      <Tabs
        value={activeTab}
        onValueChange={setActiveTab}
        layout="page"
        variant="default"
      >
        <AdminSubnav
          items={TAB_IDS.map((value) => ({
            value,
            label: pdfExportTabLabel(i18n, value),
            testId: `pdf-export-tab-${value}`,
          }))}
        />
        <AdminPageScroll>
          <Stack>
            <TabsContent value="brand">
              <Stack component="section">
                <SettingsDetailHeader
                  title={i18n.t("admin.pdf-export.tab.brand")}
                  description={i18n.t("admin.pdf-export.tab.brand.description")}
                  headingLevel={2}
                  divider={false}
                />
                <BrandAssetsTab />
              </Stack>
            </TabsContent>

            <TabsContent value="icc">
              <IccProfilesTab />
            </TabsContent>

            <TabsContent value="jobs">
              <Stack component="section">
                <SettingsDetailHeader
                  title={i18n.t("admin.pdf-export.tab.jobs")}
                  description={i18n.t("admin.pdf-export.tab.jobs.description")}
                  headingLevel={2}
                  divider={false}
                />
                <JobsTab />
              </Stack>
            </TabsContent>

            <TabsContent value="settings">
              <Stack component="section">
                <SettingsDetailHeader
                  title={i18n.t("admin.pdf-export.tab.settings")}
                  description={i18n.t(
                    "admin.pdf-export.tab.settings.description",
                  )}
                  headingLevel={2}
                  divider={false}
                />
                <SettingsTab />
              </Stack>
            </TabsContent>
          </Stack>
        </AdminPageScroll>
      </Tabs>
    </AdminPageFrame>
  );
}

function RouterPdfExportPage() {
  const location = useLocation();
  const navigate = useNavigate();
  const redirectTarget = legacyPdfTemplatesRedirectTarget(location.search);

  const handleManageTemplates = useCallback(() => {
    void navigate(PDF_TEMPLATES_URL);
  }, [navigate]);

  if (redirectTarget) {
    return <Navigate to={redirectTarget} replace />;
  }

  return <PdfExportPageContent onManageTemplates={handleManageTemplates} />;
}

function FallbackPdfExportPage() {
  const search = typeof window !== "undefined" ? window.location.search : "";
  const redirectTarget = legacyPdfTemplatesRedirectTarget(search);

  useEffect(() => {
    if (!redirectTarget || typeof window === "undefined") return;
    window.history.replaceState(window.history.state, "", redirectTarget);
    window.dispatchEvent(new Event(ADMIN_TAB_SYNC_EVENT));
  }, [redirectTarget]);

  const handleManageTemplates = useCallback(() => {
    if (typeof window === "undefined") return;
    window.history.pushState(window.history.state, "", PDF_TEMPLATES_URL);
    window.dispatchEvent(new Event(ADMIN_TAB_SYNC_EVENT));
  }, []);

  if (redirectTarget) {
    return null;
  }

  return <PdfExportPageContent onManageTemplates={handleManageTemplates} />;
}

/**
 * Top-level admin page for PDF Export V2 operational administration.
 */
export function PdfExportPage() {
  return useInRouterContext() ? (
    <RouterPdfExportPage />
  ) : (
    <FallbackPdfExportPage />
  );
}

export { PdfExportPage as Component };
