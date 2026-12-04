/**
 * PDF Export / Brand Assets / ICC — Admin page.
 *
 * Top-level page for the PDF-Export V2 admin surface. Hosts six tabs:
 *
 *  - **Templates** — list, upload, detail, archive of PDF templates
 *    (`pdf_templates` rows). Template content is operator-editable;
 *    workspace assignment lives in the next tab.
 *  - **Workspaces** — workspace ↔ template assignments and per-workspace
 *    default selection.
 *  - **Brand Assets** — per-workspace logo, colors, paper-size,
 *    locale, color profile, image quality, ligatures.
 *  - **ICC Profiles** — color profiles for L1 brand color management.
 *  - **Render Jobs** — admin view of PDF render jobs (queued / running /
 *    failed) for diagnostics.
 *  - **Settings** — global PDF export limits + doc-versioning auto-trigger
 *    rules.
 *
 * The page follows the same architecture as `modules/templates/index.tsx`
 * (Document-Templates) and consumes the shared Myoxus UI facade for visible
 * tabs and chrome so the visual language stays consistent across the admin app.
 *
 * Architecture refs:
 *  - `docs/dev/server/pdf-export-v2-architecture.md` §1 (L1 brand, L2
 *    template capabilities, L3 workspace assignment)
 *  - `docs/ops/data/pdf-export-templates.md` (operator runbook)
 */
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  MetricStack,
  SettingsDetailHeader,
  Stack,
  Tabs,
  TabsContent,
} from "@myoxus/ui-facade";

import { AdminPageFrame, AdminPageScroll, AdminSubnav } from "../admin-shell";
import { useUrlSyncedAdminTab } from "../admin-tabs";
import {
  useAdminPdfExportJobsQuery,
  usePdfIccProfilesQuery,
  usePdfTemplatesQuery,
} from "./api";
import { BrandAssetsTab } from "./components/brand-assets-tab";
import { IccProfilesTab } from "./components/icc-profiles-tab";
import { JobsTab } from "./components/jobs-tab";
import { SettingsTab } from "./components/settings-tab";
import { TemplatesTab } from "./components/templates-tab";
import { WorkspacesTab } from "./components/workspaces-tab";

const TAB_IDS = [
  "templates",
  "workspaces",
  "brand",
  "icc",
  "jobs",
  "settings",
] as const;

const TAB_LABEL_KEYS: Record<(typeof TAB_IDS)[number], string> = {
  templates: "admin.pdf-export.tab.templates",
  workspaces: "admin.pdf-export.tab.workspaces",
  brand: "admin.pdf-export.tab.brand",
  icc: "admin.pdf-export.tab.icc",
  jobs: "admin.pdf-export.tab.jobs",
  settings: "admin.pdf-export.tab.settings",
};

/**
 * Top-level admin page for PDF Export V2 administration.
 *
 * Always renders all six PDF export tabs (the "disabled features stay visible"
 * rule from `feedback_disabled_features_always_visible.md` —
 * disabling PDF export at the workspace level must not hide the admin
 * surface, otherwise it cannot be re-enabled).
 */
export function PdfExportPage() {
  const i18n = useI18n();
  const [activeTab, setActiveTab] = useUrlSyncedAdminTab(TAB_IDS, "templates");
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
        <MetricStack
          data-testid="pdf-export-status-summary"
          rows={[
            {
              label: i18n.t("admin.pdf-export.summary.active-templates"),
              value: templatesReady ? (
                <Badge
                  tone={
                    templatesQuery.templates.length > 0 ? "success" : "neutral"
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
            label: i18n.t(TAB_LABEL_KEYS[value] as never),
            testId: `pdf-export-tab-${value}`,
          }))}
        />
        <AdminPageScroll>
          <Stack>
            <TabsContent value="templates">
              <Stack component="section">
                <SettingsDetailHeader
                  title={i18n.t("admin.pdf-export.tab.templates")}
                  description={i18n.t(
                    "admin.pdf-export.tab.templates.description",
                  )}
                  headingLevel={2}
                  divider={false}
                />
                <TemplatesTab />
              </Stack>
            </TabsContent>

            <TabsContent value="workspaces">
              <Stack component="section">
                <SettingsDetailHeader
                  title={i18n.t("admin.pdf-export.tab.workspaces")}
                  description={i18n.t(
                    "admin.pdf-export.tab.workspaces.description",
                  )}
                  headingLevel={2}
                  divider={false}
                />
                <WorkspacesTab />
              </Stack>
            </TabsContent>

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
              <Stack component="section">
                <SettingsDetailHeader
                  title={i18n.t("admin.pdf-export.tab.icc")}
                  description={i18n.t("admin.pdf-export.tab.icc.description")}
                  headingLevel={2}
                  divider={false}
                />
                <IccProfilesTab />
              </Stack>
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

export { PdfExportPage as Component };
