// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * System page.
 *
 * Consolidates the system-level runtime and config surfaces into the
 * P-AR-3 tab model:
 * Overview, Mail, Telemetry, Metrics, Localization, Frontend and Logging.
 *
 * Rationale: every real server module must stay reachable from the admin GUI so
 * operators can enable/disable the feature explicitly — see LRN-20260316-133
 * ("disabled features always visible"). Captcha and CORS deliberately moved to
 * Security; this page keeps only system/runtime ownership.
 */
import type { GraphQLQuery } from "@myoxus/graphql";
import {
  type Language,
  SUPPORTED_LANGUAGE_CODES,
  SUPPORTED_LANGUAGE_LABEL_KEYS,
  useI18n,
} from "@myoxus/i18n";
import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Button,
  MetricStack,
  notify,
  SettingsHeadingGroup,
  SettingsSection,
  SettingsSectionHeading,
  SettingsSectionDescription,
  SettingsToolbar,
  SimpleGrid,
  Stack,
  StatCell,
  StatusDot,
  Tabs,
  TabsContent,
} from "@myoxus/ui-facade";
import { type ComponentType, type ReactNode } from "react";

import { PageConfigErrorBoundary } from "../../components/page-config-error-boundary";
import { useQuery } from "../../use-query";
import { AdminPageFrame, AdminPageScroll, AdminSubnav } from "../admin-shell";
import { useUrlSyncedAdminTab } from "../admin-tabs";
import { useServerConfig } from "../common";
import { ALL_CONFIG_DESCRIPTORS, type AppConfig } from "../settings/config";
import { AdminConfigFieldDispatcher } from "../settings/config-field-dispatcher";
import {
  type ConfigControlType,
  YamlOnlyBanner,
} from "../settings/config-form-fields";
import { ConfigPageSaveButtons } from "../settings/config-page-save-buttons";
import { SendTestEmail } from "../settings/operations/send-test-email";
import {
  type AdminConfigSchemaField,
  buildSchemaFieldMap,
} from "../settings/schema-utils";
import { useAppConfig } from "../settings/use-app-config";
import { useFieldErrors } from "../settings/use-field-errors";
import { getByPath } from "../settings/utils";
import { MetricsCategoriesGrid } from "./metrics-categories";
import { MetricsLiveStats } from "./metrics-live-stats";
import { SystemLoggingTab } from "./tabs/logging";
import { TelemetryCategoriesGrid } from "./telemetry-categories";
import { TelemetryLiveStats } from "./telemetry-live-stats";

// ---------------------------------------------------------------------------
// Section definitions
// ---------------------------------------------------------------------------

type FieldDef = {
  key: string;
  type?: ConfigControlType;
  label?: string;
  desc?: string;
  suffix?: string;
  options?: string[];
  labels?: Record<string, string>;
  min?: number;
  max?: number;
};

const WEB_FRONTEND_LOCALE_OPTIONS = [...SUPPORTED_LANGUAGE_CODES];
const SHARED_LOCALE_LABELS: Record<string, string> = {
  ...SUPPORTED_LANGUAGE_LABEL_KEYS,
};

const ADMIN_FRONTEND_LOCALE_OPTIONS = [
  "en",
  "de",
  "fr",
  "es",
] satisfies Language[];
const DATABASE_DEFAULT_CURRENCY_OPTIONS = [
  "EUR",
  "USD",
  "GBP",
  "CHF",
  "CAD",
  "AUD",
  "JPY",
];
const SMTP_TRANSPORT_OPTIONS = ["starttls", "implicit_tls", "plain"];
const SMTP_TRANSPORT_LABELS = {
  starttls: "admin.configWizard.smtp.transport.option.starttls",
  implicit_tls: "admin.configWizard.smtp.transport.option.implicit_tls",
  plain: "admin.configWizard.smtp.transport.option.plain",
};

type SystemConfigFieldProps = {
  module: string;
  field: FieldDef;
  sourceConfig: Record<string, unknown> | undefined;
  schemaField?: AdminConfigSchemaField | null;
  descriptor:
    | {
        desc?: string;
        suffix?: string;
      }
    | undefined;
  showGroupYamlBanner: boolean;
  error?: string;
  onErrorChange: (field: string, error?: string) => void;
  update: (path: string, value: unknown) => void;
  saveField: (field: string, value: unknown) => Promise<void>;
};

function SystemConfigField({
  module,
  field,
  sourceConfig,
  schemaField,
  descriptor,
  showGroupYamlBanner,
  error,
  onErrorChange,
  update,
  saveField,
}: SystemConfigFieldProps) {
  const fieldPath = `${module}/${field.key}`;
  const type = (field.type ??
    schemaField?.valueType ??
    "String") as ConfigControlType;

  return (
    <AdminConfigFieldDispatcher
      field={fieldPath}
      type={type}
      label={field.label}
      desc={field.desc ?? descriptor?.desc ?? ""}
      defaultValue={getByPath(sourceConfig, field.key)}
      onChange={update}
      databaseWritable={schemaField?.databaseWritable}
      restartRequired={Boolean(schemaField?.restart_required)}
      suppressYamlBanner={showGroupYamlBanner}
      error={error}
      onErrorChange={onErrorChange}
      sensitive={Boolean(schemaField?.sensitive)}
      immediateApply={Boolean(schemaField?.immediate_apply)}
      onSave={saveField}
      suffix={field.suffix ?? descriptor?.suffix}
      min={field.min ?? schemaField?.min ?? undefined}
      max={field.max ?? schemaField?.max ?? undefined}
      options={field.options}
      labels={field.labels}
    />
  );
}

type ModuleDef = {
  module: string;
  fields: FieldDef[];
  headingKey?: string;
  descriptionKey?: string;
};

type SystemSection = {
  id:
    | "overview"
    | "mail"
    | "telemetry"
    | "metrics"
    | "localization"
    | "frontend"
    | "logging";
  titleKey: string;
  modules: ModuleDef[];
  operations?: ComponentType<{ appConfig: AppConfig }>[];
  /**
   * Optional i18n key for a 1-2 sentence section-level explainer rendered at
   * the top of the tab, above all config fields. Use when the section name
   * alone is ambiguous (e.g. "Telemetry" vs "Metrics") and readers benefit
   * from a short orientation before the config grid.
   */
  explainerKey?: string;
  /** Optional custom content rendered before config rows. */
  renderContent?: () => ReactNode;
  /**
   * Optional extra content rendered **after** the module field rows and
   * **before** the Save/Cancel buttons.  Used by sections that need editors
   * for config types the generic `config form field` cannot handle (e.g. Object-typed
   * telemetry categories / sampling rates — P-Telemetry-E).
   */
  renderExtras?: (ctx: {
    appConfig: AppConfig;
    patchedAppConfig: AppConfig;
    update: (path: string, value: unknown) => void;
  }) => ReactNode;
  /**
   * Standalone tabs own their own data loading and save semantics. They are
   * still mounted inside System's tab shell, but bypass the generic config
   * field renderer to avoid fake Save/Cancel controls for GraphQL-backed UIs.
   */
  renderStandaloneContent?: () => ReactNode;
};

function formatDuration(totalSeconds?: number) {
  if (typeof totalSeconds !== "number") return "—";
  const days = Math.floor(totalSeconds / 86_400);
  const hours = Math.floor((totalSeconds % 86_400) / 3_600);
  const minutes = Math.floor((totalSeconds % 3_600) / 60);
  if (days > 0) return `${days}d ${hours}h ${minutes}m`;
  if (hours > 0) return `${hours}h ${minutes}m`;
  return `${minutes}m`;
}

const systemRuntimeUptimeQuery: GraphQLQuery<
  SystemRuntimeUptimeResponse,
  undefined
> = {
  id: "adminSystemRuntimeUptimeQuery",
  op: "adminSystemRuntimeUptime",
  query: `query adminSystemRuntimeUptime {
    admin {
      adminDashboard {
        runtime {
          processUptimeSeconds
        }
      }
    }
  }`,
};

type SystemRuntimeUptimeResponse = {
  admin?: {
    adminDashboard?: {
      runtime?: {
        processUptimeSeconds?: number | null;
      } | null;
    } | null;
  } | null;
};

function useSystemUptimeSeconds(): number | undefined {
  const { data } = useQuery({
    query: systemRuntimeUptimeQuery,
    variables: undefined,
  });
  const seconds = data?.admin?.adminDashboard?.runtime?.processUptimeSeconds;
  return typeof seconds === "number" ? seconds : undefined;
}

function SystemOverviewSnapshot({
  serverInfo,
  uptimeSeconds,
}: {
  serverInfo: {
    version?: string;
    name?: string;
    baseUrl?: string;
    deploymentType?: string;
  };
  uptimeSeconds?: number;
}) {
  const i18n = useI18n();
  const deploymentType =
    serverInfo.deploymentType === undefined
      ? "—"
      : formatDeploymentType(serverInfo.deploymentType, i18n);
  const facts = [
    {
      label: i18n.t("admin.system.overview.server-version"),
      value: serverInfo.version ?? "—",
    },
    {
      label: i18n.t("admin.system.overview.server-name"),
      value: serverInfo.name ?? "—",
    },
    {
      label: i18n.t("admin.system.overview.deployment"),
      value: deploymentType,
    },
    {
      label: i18n.t("admin.system.overview.base-url"),
      value: serverInfo.baseUrl ?? "—",
    },
    {
      label: i18n.t("admin.system.overview.app-build"),
      value:
        BUILD_CONFIG.appBuildType === "internal"
          ? `${BUILD_CONFIG.appVersion} (${BUILD_CONFIG.appBuildType})`
          : BUILD_CONFIG.appVersion,
    },
    {
      label: i18n.t("admin.system.overview.editor-version"),
      value: BUILD_CONFIG.editorVersion,
    },
    {
      label: i18n.t("admin.system.overview.uptime"),
      value: formatDuration(uptimeSeconds),
    },
  ];

  return (
    <SimpleGrid cols={4} data-testid="system-overview-snapshot">
      {facts.map((fact) => (
        <StatCell key={fact.label} label={fact.label} value={fact.value} />
      ))}
    </SimpleGrid>
  );
}

function formatDeploymentType(
  deploymentType: string,
  i18n: ReturnType<typeof useI18n>,
) {
  const normalized = deploymentType.toLowerCase();
  if (normalized === "standalone") {
    return i18n.t("admin.system.field.deployment-type.option.standalone");
  }
  if (normalized === "cloud") {
    return i18n.t("admin.system.field.deployment-type.option.cloud");
  }
  return deploymentType;
}

function SmtpCredentialActions({
  patchedAppConfig,
  update,
}: {
  patchedAppConfig: AppConfig;
  update: (path: string, value: unknown) => void;
}) {
  const i18n = useI18n();
  const mail = patchedAppConfig.mail ?? {};
  const hasPrimaryCredentials = Boolean(
    getByPath(mail, "smtp_user") || getByPath(mail, "smtp_pass"),
  );
  const hasFallbackCredentials = Boolean(
    getByPath(mail, "fallback_smtp.username") ||
    getByPath(mail, "fallback_smtp.password"),
  );
  if (!hasPrimaryCredentials && !hasFallbackCredentials) return null;

  return (
    <SettingsToolbar justify="flex-start">
      {hasPrimaryCredentials ? (
        <Button
          variant="outline"
          data-testid="clear-primary-smtp-credentials"
          onClick={() => {
            update("mail/smtp_user", null);
            update("mail/smtp_pass", null);
          }}
        >
          {i18n.t("admin.system.mail.clearPrimaryCredentials")}
        </Button>
      ) : null}
      {hasFallbackCredentials ? (
        <Button
          variant="outline"
          data-testid="clear-fallback-smtp-credentials"
          onClick={() => {
            update("mail/fallback_smtp.username", null);
            update("mail/fallback_smtp.password", null);
          }}
        >
          {i18n.t("admin.system.mail.clearFallbackCredentials")}
        </Button>
      ) : null}
    </SettingsToolbar>
  );
}

const SECTIONS: SystemSection[] = [
  {
    id: "overview",
    titleKey: "admin.system.overview.title",
    modules: [
      {
        module: "server",
        fields: [
          {
            key: "name",
            label: "admin.system.overview.server-name",
          },
          {
            key: "deployment_type",
            type: "Enum" as const,
            label: "admin.system.overview.deployment",
            options: ["standalone", "cloud"],
            labels: {
              standalone:
                "admin.system.field.deployment-type.option.standalone",
              cloud: "admin.system.field.deployment-type.option.cloud",
            },
            desc: "admin.system.field.deployment-type.desc",
          },
          {
            key: "origin",
            label: "admin.system.overview.base-url",
          },
          { key: "host", label: "admin.system.field.server-host.label" },
          {
            key: "port",
            type: "Number",
            min: 1,
            max: 65535,
            label: "admin.system.field.server-port.label",
          },
        ],
      },
      {
        module: "crypto",
        fields: [
          {
            key: "private_key",
            label: "admin.system.field.crypto-private-key.label",
          },
        ],
      },
      {
        module: "flags",
        fields: [
          {
            key: "allow_guest_demo_workspace",
            label: "admin.system.field.guest-demo.label",
          },
        ],
      },
    ],
  },
  {
    id: "mail",
    titleKey: "admin.system.mail",
    modules: [
      {
        module: "mail",
        headingKey: "admin.system.mail.primary.title",
        descriptionKey: "admin.system.mail.primary.description",
        fields: [
          {
            key: "smtp_host",
            label: "admin.system.mail.field.host",
          },
          {
            key: "smtp_port",
            label: "admin.system.mail.field.port",
          },
          {
            key: "smtp_transport",
            type: "Enum",
            label: "admin.system.mail.field.transport",
            options: SMTP_TRANSPORT_OPTIONS,
            labels: SMTP_TRANSPORT_LABELS,
          },
          {
            key: "smtp_verify_certificate",
            type: "Boolean",
            label: "admin.system.mail.field.verifyCertificate",
          },
          {
            key: "smtp_name",
            label: "admin.system.mail.field.heloHostname",
          },
          {
            key: "sender",
            label: "admin.system.mail.field.sender",
          },
          {
            key: "smtp_user",
            label: "admin.system.mail.field.usernameOptional",
          },
          {
            key: "smtp_pass",
            label: "admin.system.mail.field.passwordOptional",
          },
        ],
      },
      {
        module: "mail",
        headingKey: "admin.system.mail.fallback.title",
        descriptionKey: "admin.system.mail.fallback.description",
        fields: [
          {
            key: "fallback_domains",
            label: "admin.system.mail.field.fallbackDomains",
          },
          {
            key: "fallback_smtp.host",
            label: "admin.system.mail.field.host",
          },
          {
            key: "fallback_smtp.port",
            type: "Number",
            min: 1,
            max: 65535,
            label: "admin.system.mail.field.port",
          },
          {
            key: "fallback_smtp.transport",
            type: "Enum",
            label: "admin.system.mail.field.transport",
            options: SMTP_TRANSPORT_OPTIONS,
            labels: SMTP_TRANSPORT_LABELS,
          },
          {
            key: "fallback_smtp.verify_certificate",
            type: "Boolean",
            label: "admin.system.mail.field.verifyCertificate",
          },
          {
            key: "fallback_smtp.name",
            label: "admin.system.mail.field.heloHostname",
          },
          {
            key: "fallback_smtp.sender",
            label: "admin.system.mail.field.sender",
          },
          {
            key: "fallback_smtp.username",
            label: "admin.system.mail.field.usernameOptional",
          },
          {
            key: "fallback_smtp.password",
            label: "admin.system.mail.field.passwordOptional",
          },
        ],
      },
    ],
    operations: [SendTestEmail],
    renderExtras: ({ patchedAppConfig, update }) => (
      <SmtpCredentialActions
        patchedAppConfig={patchedAppConfig}
        update={update}
      />
    ),
  },
  {
    id: "telemetry",
    titleKey: "admin.system.telemetry",
    explainerKey: "admin.system.telemetry.explainer",
    modules: [
      {
        module: "telemetry",
        fields: [
          {
            key: "enabled",
            type: "Boolean",
            label: "admin.config.telemetry.enabled.label",
          },
          {
            key: "allowed_origins",
            type: "Array",
            label: "admin.config.telemetry.allowedOrigins.label",
          },
          {
            key: "dedupe_ttl_hours",
            type: "Number",
            label: "admin.config.telemetry.dedupe.ttlHours.label",
            suffix: "h",
            min: 1,
          },
          {
            key: "dedupe_max_entries",
            type: "Number",
            label: "admin.config.telemetry.dedupe.maxEntries.label",
            min: 1,
          },
          {
            key: "batch_max_events",
            type: "Number",
            label: "admin.config.telemetry.batch.maxEvents.label",
            min: 1,
          },
          {
            key: "flush_interval_seconds",
            type: "Number",
            label: "admin.config.telemetry.flushIntervalSeconds.label",
            suffix: "s",
            min: 1,
          },
          {
            key: "retention_raw_days",
            type: "Number",
            label: "admin.config.telemetry.retention.rawDays.label",
            suffix: "d",
            min: 1,
          },
          {
            key: "retention_daily_days",
            type: "Number",
            label: "admin.config.telemetry.retention.dailyDays.label",
            suffix: "d",
            min: 1,
          },
          {
            key: "ingest_rate_limit_per_ip_per_min",
            type: "Number",
            label: "admin.config.telemetry.ingestRateLimitPerIpPerMin.label",
            min: 1,
          },
        ],
      },
    ],
    renderContent: () => <TelemetryLiveStats />,
    renderExtras: ({ patchedAppConfig, update }) => (
      <TelemetryCategoriesGrid
        patchedAppConfig={patchedAppConfig}
        update={update}
      />
    ),
  },
  {
    id: "metrics",
    titleKey: "admin.system.metrics",
    explainerKey: "admin.system.metrics.explainer",
    modules: [
      {
        module: "metrics",
        fields: [
          {
            key: "enabled",
            type: "Boolean",
            label: "admin.config.metrics.enabled.label",
          },
          {
            key: "prometheus_enabled",
            type: "Boolean",
            label: "admin.config.metrics.prometheusEnabled.label",
          },
          {
            key: "persistence_enabled",
            type: "Boolean",
            label: "admin.config.metrics.persistenceEnabled.label",
          },
          {
            key: "flush_interval_seconds",
            type: "Number",
            label: "admin.config.metrics.flushIntervalSeconds.label",
            suffix: "s",
            min: 1,
          },
          {
            key: "retention_raw_days",
            type: "Number",
            label: "admin.config.metrics.retentionRawDays.label",
            suffix: "d",
            min: 1,
          },
          {
            key: "retention_daily_days",
            type: "Number",
            label: "admin.config.metrics.retentionDailyDays.label",
            suffix: "d",
            min: 1,
          },
          {
            key: "label_workspace_id_enabled",
            type: "Boolean",
            label: "admin.config.metrics.labelWorkspaceIdEnabled.label",
          },
          {
            key: "cardinality_limit_per_metric",
            type: "Number",
            label: "admin.config.metrics.cardinalityLimitPerMetric.label",
            min: 1,
          },
        ],
      },
    ],
    renderContent: () => <MetricsLiveStats />,
    renderExtras: ({ patchedAppConfig, update }) => (
      <MetricsCategoriesGrid
        patchedAppConfig={patchedAppConfig}
        update={update}
      />
    ),
  },
  {
    id: "localization",
    titleKey: "admin.system.localization.title",
    modules: [
      {
        module: "i18n",
        fields: [
          {
            key: "default_locale",
            type: "Enum" as const,
            options: WEB_FRONTEND_LOCALE_OPTIONS,
            labels: SHARED_LOCALE_LABELS,
            desc: "admin.system.locale.web-default-locale",
          },
          {
            key: "available_locales",
            type: "Array" as const,
            options: WEB_FRONTEND_LOCALE_OPTIONS,
            labels: SHARED_LOCALE_LABELS,
            label: "admin.system.locale.available-locales.label",
          },
          {
            key: "default_currency",
            type: "Enum" as const,
            options: DATABASE_DEFAULT_CURRENCY_OPTIONS,
            label: "admin.system.locale.default-currency",
            desc: "admin.system.locale.default-currency-desc",
          },
        ],
      },
      {
        module: "admin_i18n",
        fields: [
          {
            key: "default_locale",
            type: "Enum" as const,
            options: ADMIN_FRONTEND_LOCALE_OPTIONS,
            labels: SHARED_LOCALE_LABELS,
            desc: "admin.system.locale.admin-default-locale",
          },
        ],
      },
      {
        module: "journal",
        fields: [
          {
            key: "show_calendar_weeks",
            label: "admin.system.locale.show-calendar-weeks.label",
          },
          {
            key: "first_day_of_week",
            type: "Enum",
            options: ["monday", "sunday"],
            labels: {
              monday: "com.myoxus.common.week.monday",
              sunday: "com.myoxus.common.week.sunday",
            },
            label: "admin.system.locale.first-day-of-week.label",
            desc: "com.myoxus.common.week.first-day.desc",
          },
        ],
      },
    ],
  },
  {
    id: "frontend",
    titleKey: "admin.system.frontend.title",
    modules: [
      {
        module: "client",
        fields: [
          {
            key: "download_url",
            type: "String",
            label: "admin.system.field.download-url.label",
            desc: "admin.system.field.download-url.desc",
          },
          {
            key: "version_control.enabled",
            label: "admin.system.field.version-control-enabled.label",
          },
          {
            key: "version_control.required_version",
            label: "admin.system.field.version-control-required.label",
          },
          {
            key: "clipboard_http_fallback",
            label: "admin.system.field.clipboard-http-fallback.label",
          },
        ],
      },
    ],
  },
  {
    id: "logging",
    titleKey: "admin.logging.title",
    explainerKey: "admin.system.logging.explainer",
    modules: [],
    renderStandaloneContent: () => <SystemLoggingTab />,
  },
];

const TELEMETRY_SECTION = SECTIONS.find((s) => s.id === "telemetry")!;
const METRICS_SECTION = SECTIONS.find((s) => s.id === "metrics")!;

const SYSTEM_TABS = [
  { id: "overview", section: SECTIONS.find((s) => s.id === "overview")! },
  { id: "mail", section: SECTIONS.find((s) => s.id === "mail")! },
  { id: "observability", section: null },
  {
    id: "localization",
    section: SECTIONS.find((s) => s.id === "localization")!,
  },
  { id: "frontend", section: SECTIONS.find((s) => s.id === "frontend")! },
  { id: "logging", section: SECTIONS.find((s) => s.id === "logging")! },
] as const;

const SYSTEM_TAB_IDS = SYSTEM_TABS.map((tab) => tab.id);

// ---------------------------------------------------------------------------
// Page component
// ---------------------------------------------------------------------------

export function SystemPage() {
  const i18n = useI18n();
  const [activeTab, setActiveTab] = useUrlSyncedAdminTab(
    SYSTEM_TAB_IDS,
    "overview",
  );
  const serverInfo = useServerConfig();
  const uptimeSeconds = useSystemUptimeSeconds();
  const {
    appConfig,
    patchedAppConfig,
    schema,
    update,
    saveGroup,
    saveField,
    resetGroup,
    isGroupDirty,
    isGroupSaving,
    getGroupVersion,
    fieldErrorsByPath = {},
    isLoading,
    schemaError,
    valuesError,
  } = useAppConfig();

  const { hasFieldError, onFieldErrorChange } = useFieldErrors();

  /** Renders the field rows and optional Save/Cancel for one section. */
  function renderSection(
    section: SystemSection,
    options?: { hideSaveButtons?: boolean },
  ) {
    if (section.renderStandaloneContent) {
      return section.renderStandaloneContent();
    }

    const moduleKeys = [...new Set(section.modules.map((m) => m.module))];
    const dirty = moduleKeys.some((m) => isGroupDirty(m));
    const saving = moduleKeys.some((m) => isGroupSaving(m));
    const hasErrors = hasFieldError(moduleKeys);
    const versionKey = moduleKeys
      .map((m) => `${m}-${getGroupVersion(m)}`)
      .join("_");

    const sectionYamlOnlyCount = section.modules.reduce((count, moduleDef) => {
      const sfMap = buildSchemaFieldMap(schema, moduleDef.module);
      return (
        count +
        moduleDef.fields.filter((f) => sfMap[f.key]?.databaseWritable === false)
          .length
      );
    }, 0);
    const showGroupYamlBanner = sectionYamlOnlyCount >= 2;

    const handleSave = async () => {
      for (const m of moduleKeys) {
        if (isGroupDirty(m)) {
          await saveGroup(m);
        }
      }
    };

    const handleReset = () => {
      for (const m of moduleKeys) {
        if (isGroupDirty(m)) {
          resetGroup(m);
        }
      }
    };

    const renderModuleFields = (moduleDef: ModuleDef) => {
      const { module, fields } = moduleDef;
      const sourceConfig = patchedAppConfig[module] ?? appConfig[module];
      const schemaFieldMap = buildSchemaFieldMap(schema, module);

      return fields.map((field) => {
        const descriptor = ALL_CONFIG_DESCRIPTORS[module]?.[field.key];
        const schemaField = schemaFieldMap[field.key];
        const fieldPath = `${module}/${field.key}`;
        return (
          <SystemConfigField
            key={fieldPath}
            module={module}
            field={field}
            sourceConfig={sourceConfig}
            schemaField={schemaField}
            descriptor={descriptor}
            showGroupYamlBanner={showGroupYamlBanner}
            error={fieldErrorsByPath[fieldPath]?.message}
            onErrorChange={onFieldErrorChange}
            update={update}
            saveField={saveField}
          />
        );
      });
    };
    const hasNamedModuleGroups = section.modules.some(
      (moduleDef) => moduleDef.headingKey,
    );

    return (
      <Stack component="section" data-testid={`system-section-${section.id}`}>
        <SettingsHeadingGroup>
          <SettingsSectionHeading level={3}>
            {section.id === "overview"
              ? i18n.t("admin.system.overview.eyebrow")
              : i18n.t(section.titleKey)}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {section.explainerKey ? i18n.t(section.explainerKey) : undefined}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>
        <Stack key={versionKey}>
          {section.id === "overview" ? (
            <SystemOverviewSnapshot
              serverInfo={serverInfo ?? {}}
              uptimeSeconds={uptimeSeconds}
            />
          ) : null}
          {section.renderContent?.()}
          {showGroupYamlBanner ? <YamlOnlyBanner /> : null}
          {hasNamedModuleGroups ? (
            <Accordion
              variant="default"
              multiple
              defaultValue={[`${section.id}-${section.modules[0]?.module}-0`]}
              data-testid={`system-control-list-${section.id}`}
            >
              {section.modules.map((moduleDef, index) => (
                <AccordionItem
                  key={`${moduleDef.module}-${moduleDef.headingKey ?? index}`}
                  value={`${section.id}-${moduleDef.module}-${index}`}
                >
                  <AccordionControl>
                    {moduleDef.headingKey
                      ? i18n.t(moduleDef.headingKey)
                      : moduleDef.module}
                  </AccordionControl>
                  <AccordionPanel>
                    <Stack>
                      {moduleDef.descriptionKey ? (
                        <SettingsSectionDescription>
                          {i18n.t(moduleDef.descriptionKey)}
                        </SettingsSectionDescription>
                      ) : null}
                      <SimpleGrid cols={2}>
                        {renderModuleFields(moduleDef)}
                      </SimpleGrid>
                    </Stack>
                  </AccordionPanel>
                </AccordionItem>
              ))}
            </Accordion>
          ) : (
            <SimpleGrid
              cols={2}
              data-testid={`system-control-list-${section.id}`}
            >
              {section.modules.flatMap(renderModuleFields)}
            </SimpleGrid>
          )}

          {/* Operations (e.g. SendTestEmail) */}
          {section.operations?.length ? (
            <SettingsToolbar justify="flex-start">
              {section.operations.map((Op, idx) => (
                <Op key={idx} appConfig={patchedAppConfig as AppConfig} />
              ))}
            </SettingsToolbar>
          ) : null}

          {/* Section-specific extras (e.g. telemetry categories grid + live stats) */}
          {section.renderExtras?.({
            appConfig: appConfig as AppConfig,
            patchedAppConfig: patchedAppConfig as AppConfig,
            update,
          })}

          {/* Save / Cancel */}
          {options?.hideSaveButtons ? null : (
            <ConfigPageSaveButtons
              dirty={dirty}
              hasFieldError={hasErrors}
              saving={saving}
              onReset={handleReset}
              onSave={() => {
                handleSave().catch((err) => {
                  notify.error({
                    title: i18n.t("admin.common.save-failed"),
                    message: err?.message ?? String(err),
                  });
                });
              }}
            />
          )}
        </Stack>
      </Stack>
    );
  }

  const hasLoadedSummary =
    !isLoading &&
    !schemaError &&
    !valuesError &&
    Object.keys(appConfig ?? {}).length > 0;
  const serverCfg = appConfig.server as Record<string, unknown> | undefined;
  const mailCfg = appConfig.mail as Record<string, unknown> | undefined;
  const loggingCfg = appConfig.logging as Record<string, unknown> | undefined;
  const deploymentRaw =
    (typeof serverCfg?.deployment_type === "string"
      ? serverCfg.deployment_type
      : undefined) ?? serverInfo?.deploymentType;
  const smtpConfigured =
    typeof mailCfg?.smtp_host === "string" &&
    mailCfg.smtp_host.trim().length > 0;
  const logLevelRaw = (() => {
    if (typeof loggingCfg?.level !== "string") return null;
    const firstToken = loggingCfg.level.split(",")[0]?.trim() ?? "";
    const levelToken = firstToken.includes("=")
      ? (firstToken.split("=").pop()?.trim() ?? "")
      : firstToken;
    return levelToken.length > 0 ? levelToken.toUpperCase() : null;
  })();

  return (
    <AdminPageFrame
      title={i18n.t("admin.system.title")}
      routeAnchor="admin-route-system"
      actions={
        <MetricStack
          data-testid="system-status-summary"
          rows={[
            {
              label: i18n.t("admin.system.overview.deployment"),
              value: deploymentRaw ? (
                <Badge tone="neutral">
                  {formatDeploymentType(deploymentRaw, i18n)}
                </Badge>
              ) : (
                "—"
              ),
            },
            {
              label: i18n.t("admin.system.tab.mail"),
              value: hasLoadedSummary ? (
                <Badge tone={smtpConfigured ? "success" : "neutral"}>
                  {i18n.t(
                    smtpConfigured
                      ? "admin.security.oauth.configured"
                      : "admin.security.oauth.not-configured",
                  )}
                </Badge>
              ) : (
                "—"
              ),
            },
            {
              label: i18n.t("admin.logging.title"),
              value:
                hasLoadedSummary && logLevelRaw ? (
                  <Badge tone="info">{logLevelRaw}</Badge>
                ) : (
                  "—"
                ),
            },
          ]}
        />
      }
    >
      <PageConfigErrorBoundary>
        <Tabs
          value={activeTab}
          onValueChange={setActiveTab}
          layout="page"
          variant="default"
        >
          <AdminSubnav
            items={SYSTEM_TABS.map((tab) => {
              const tabSections =
                tab.id === "observability"
                  ? [TELEMETRY_SECTION, METRICS_SECTION]
                  : tab.section
                    ? [tab.section]
                    : [];
              const tabDirty = tabSections.some((section) =>
                section.modules.some((m) => isGroupDirty(m.module)),
              );
              return {
                value: tab.id,
                label: i18n.t(`admin.system.tab.${tab.id}` as never),
                testId: `system-tab-${tab.id}`,
                badge: tabDirty ? <StatusDot tone="warning" /> : undefined,
              };
            })}
          />

          <AdminPageScroll>
            <Stack>
              {SYSTEM_TABS.map((tab) => (
                <TabsContent
                  key={tab.id}
                  value={tab.id}
                  data-testid={`panel-${tab.id}`}
                  forceMount
                  layout="stack"
                >
                  {tab.id === "observability"
                    ? (() => {
                        const obsModules = [
                          ...new Set(
                            [TELEMETRY_SECTION, METRICS_SECTION].flatMap((s) =>
                              s.modules.map((m) => m.module),
                            ),
                          ),
                        ];
                        const obsDirty = obsModules.some((m) =>
                          isGroupDirty(m),
                        );
                        const obsSaving = obsModules.some((m) =>
                          isGroupSaving(m),
                        );
                        const obsHasErrors = hasFieldError(obsModules);
                        return (
                          <Stack>
                            <SettingsSection>
                              {renderSection(TELEMETRY_SECTION, {
                                hideSaveButtons: true,
                              })}
                            </SettingsSection>
                            <SettingsSection>
                              {renderSection(METRICS_SECTION, {
                                hideSaveButtons: true,
                              })}
                            </SettingsSection>
                            <ConfigPageSaveButtons
                              dirty={obsDirty}
                              hasFieldError={obsHasErrors}
                              saving={obsSaving}
                              onReset={() => {
                                for (const m of obsModules) {
                                  if (isGroupDirty(m)) resetGroup(m);
                                }
                              }}
                              onSave={() => {
                                (async () => {
                                  for (const m of obsModules) {
                                    if (isGroupDirty(m)) await saveGroup(m);
                                  }
                                })().catch((err) => {
                                  notify.error({
                                    title: i18n.t("admin.common.save-failed"),
                                    message: err?.message ?? String(err),
                                  });
                                });
                              }}
                            />
                          </Stack>
                        );
                      })()
                    : renderSection(tab.section)}
                </TabsContent>
              ))}
            </Stack>
          </AdminPageScroll>
        </Tabs>
      </PageConfigErrorBoundary>
    </AdminPageFrame>
  );
}

export { SystemPage as Component };
