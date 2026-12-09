/**
 * Template Registry administration page.
 *
 * Provides a dedicated top-level admin page for managing the central template
 * catalog, importing template bundles, managing versions/revisions, viewing
 * workspace template assignments, and configuring registry settings.
 *
 * Registry tabs consume live server capabilities through the shared GraphQL API.
 * Settings tab uses the same useAppConfig + config form field pattern as Git Sync.
 */
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  MetricStack,
  Stack,
  StatusDot,
  Tabs,
  TabsContent,
} from "@myoxus/ui-facade";
import { useCallback } from "react";

import { AdminPageFrame, AdminPageScroll, AdminSubnav } from "../admin-shell";
import { useUrlSyncedAdminTab } from "../admin-tabs";
import { useRevalidateServerConfig } from "../common";
import { type AppConfig } from "../settings/config";
import type { AdminConfigSchemaSnapshot } from "../settings/use-admin-config-contract";
import { useAppConfig } from "../settings/use-app-config";
import { ArchiveTab } from "./archive-tab";
import { AssignmentsTab } from "./assignments-tab";
import { templateProvisioningModeLabel } from "./badges";
import { CatalogTab } from "./catalog-tab";
import { DefaultPoliciesTab } from "./default-policies-tab";
import { ImportTab } from "./import-tab";
import { JobsTab } from "./jobs-tab";
import { SettingsTab } from "./settings-tab";
import { VersionsTab } from "./versions-tab";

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
// Main Page
// ---------------------------------------------------------------------------

const TAB_IDS = [
  "catalog",
  "default-policies",
  "import",
  "versions",
  "assignments",
  "jobs",
  "archive",
  "settings",
] as const;

const TAB_LABEL_KEYS: Record<(typeof TAB_IDS)[number], string> = {
  catalog: "admin.templates.tab.catalog",
  "default-policies": "admin.templates.tab.default-policies",
  import: "admin.templates.tab.import",
  versions: "admin.templates.tab.versions",
  assignments: "admin.templates.tab.assignments",
  jobs: "admin.templates.tab.jobs",
  archive: "admin.templates.tab.archive",
  settings: "admin.templates.tab.settings",
};

export function TemplatesPage() {
  const i18n = useI18n();
  const [activeTab, setActiveTab] = useUrlSyncedAdminTab(TAB_IDS, "catalog");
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

  const hasLoadedSummary =
    !isLoading &&
    !schemaError &&
    !valuesError &&
    Object.keys(appConfig ?? {}).length > 0;
  const registryCfg = appConfig.template_registry as
    Record<string, unknown> | undefined;
  const registryEnabled =
    typeof registryCfg?.enabled === "boolean" ? registryCfg.enabled : null;
  const reconcileModeRaw =
    typeof registryCfg?.reconcile_default_mode === "string"
      ? registryCfg.reconcile_default_mode
      : null;
  const driftScanEnabled =
    typeof registryCfg?.drift_scan_enabled === "boolean"
      ? registryCfg.drift_scan_enabled
      : null;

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
              label: i18n.t("admin.templates.summary.registry"),
              value:
                hasLoadedSummary && registryEnabled !== null ? (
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
            {
              label: i18n.t("admin.templates.badge.reconcile"),
              value:
                hasLoadedSummary && reconcileModeRaw ? (
                  <Badge tone="neutral">
                    {templateProvisioningModeLabel(i18n, reconcileModeRaw)}
                  </Badge>
                ) : (
                  "—"
                ),
            },
            {
              label: i18n.t("admin.templates.summary.drift-scan"),
              value:
                hasLoadedSummary && driftScanEnabled !== null ? (
                  <Badge tone={driftScanEnabled ? "success" : "neutral"}>
                    {i18n.t(
                      driftScanEnabled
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
        onValueChange={setActiveTab}
        layout="page"
        variant="default"
      >
        <AdminSubnav
          items={TAB_IDS.map((value) => {
            const tabDirty =
              value === "settings" &&
              (isGroupDirty("templates") || isGroupDirty("template_registry"));
            return {
              value,
              label: i18n.t(TAB_LABEL_KEYS[value] as never),
              testId: `templates-tab-${value}`,
              badge: tabDirty ? <StatusDot tone="warning" /> : undefined,
            };
          })}
        />
        <AdminPageScroll>
          <Stack>
            <TabsContent value="catalog" layout="stack">
              <CatalogTab />
            </TabsContent>

            <TabsContent value="default-policies" layout="stack">
              <DefaultPoliciesTab />
            </TabsContent>

            <TabsContent value="import" layout="stack">
              <ImportTab />
            </TabsContent>

            <TabsContent value="versions" layout="stack">
              <VersionsTab />
            </TabsContent>

            <TabsContent value="assignments" layout="stack">
              <AssignmentsTab />
            </TabsContent>

            <TabsContent value="jobs" layout="stack">
              <JobsTab />
            </TabsContent>

            <TabsContent value="archive" layout="stack">
              <ArchiveTab />
            </TabsContent>

            <TabsContent value="settings" layout="stack">
              <SettingsTab {...configProps} />
            </TabsContent>
          </Stack>
        </AdminPageScroll>
      </Tabs>
    </AdminPageFrame>
  );
}

export { TemplatesPage as Component };
