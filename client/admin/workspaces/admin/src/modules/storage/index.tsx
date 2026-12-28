// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Storage page — tabbed layout for the canonical backend, limits, and directories.
 *
 * Tab: Workspace Storage — local paths, quotas, upload limits, and live server directories.
 * Tab: Blob Storage — the server-owned storage backend used for all binary data.
 * Tab: Orphaned Workspaces — ownerless workspace recovery and deletion.
 *
 * P-AR-3-05 collapses the historical "Orphaned Workspaces" top-level route
 * into Storage because orphan handling is an operational storage cleanup flow,
 * not a separate product domain.
 */
import { serverDirectoriesQuery } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  Button,
  Group,
  MetricStack,
  SettingsEmptyState,
  SettingsNotice,
  SettingsSkeleton,
  SettingsField,
  SettingsHeadingGroup,
  SettingsSectionHeading,
  SettingsSectionDescription,
  SimpleGrid,
  Stack,
  StatusDot,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
  Tabs,
  TabsContent,
} from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

import { SizeUnitInput } from "../../components/shared/size-unit-input";
import { useQuery } from "../../use-query";
import { formatAdminBytes } from "../../utils/locale-format";
import { AdminPageFrame, AdminPageScroll, AdminSubnav } from "../admin-shell";
import { useUrlSyncedAdminTab } from "../admin-tabs";
import { useRevalidateServerConfig } from "../common";
import { ALL_CONFIG_DESCRIPTORS, type AppConfig } from "../settings/config";
import {
  ConfigNumberField,
  ConfigSelectField,
  ConfigTextField,
} from "../settings/config-form-fields";
import { ConfigPageSaveButtons } from "../settings/config-page-save-buttons";
import { buildSchemaFieldMap } from "../settings/schema-utils";
import { type AdminConfigSchemaSnapshot } from "../settings/use-admin-config-contract";
import {
  type AppConfigUpdates,
  useAppConfig,
} from "../settings/use-app-config";
import { isFieldSetDirty } from "../settings/utils";
import { BLOB_GC_FIELD_KEYS, BlobGcContent } from "./blob-gc";
import { OrphanedWorkspacesContent } from "./orphaned-workspaces";

// ---------------------------------------------------------------------------
// Shared props type for config tab components
// ---------------------------------------------------------------------------

type ConfigTabProps = {
  schema: AdminConfigSchemaSnapshot | null | undefined;
  appConfig: AppConfig;
  patchedAppConfig: AppConfig;
  onUpdate: (path: string, value: any) => void;
  onSaveGroup: (module: string) => Promise<void>;
  onResetGroup: (module: string) => void;
  isGroupDirty: (module: string) => boolean;
  isGroupSaving: (module: string) => boolean;
  getGroupVersion: (module: string) => number;
  fieldErrorsByPath: Record<string, { message: string }>;
  updates?: AppConfigUpdates;
};

// ---------------------------------------------------------------------------
// Provider Tab — the server's canonical storage backend
// ---------------------------------------------------------------------------

const SERVER_DIRECTORY_LABEL_KEYS: Record<string, string> = {
  "blob storage": "admin.storage.dir.name.blob-storage",
  logs: "admin.storage.dir.name.logs",
  "git sync": "admin.storage.dir.name.git-sync",
};

function resolveServerDirectoryLabel(
  i18n: { t: (key: string) => string },
  rawName: string,
): string {
  const key = SERVER_DIRECTORY_LABEL_KEYS[rawName.trim().toLowerCase()];
  if (!key) return rawName;
  const translated = i18n.t(key);
  return translated === key ? rawName : translated;
}

const STORAGE_BACKEND_LABEL_KEYS: Record<string, string> = {
  local: "admin.storage.backend.local",
  s3: "admin.storage.backend.s3",
  r2: "admin.storage.backend.r2",
};

function resolveStorageBackendLabel(
  i18n: { t: (key: string) => string },
  rawBackend: string,
): string {
  const normalized = rawBackend.trim().toLowerCase();
  if (!Object.hasOwn(STORAGE_BACKEND_LABEL_KEYS, normalized)) {
    return rawBackend.trim();
  }
  const key = STORAGE_BACKEND_LABEL_KEYS[normalized]!;
  const translated = i18n.t(key);
  return translated === key ? rawBackend.trim() : translated;
}

type ProviderFieldDef = {
  key: string;
  type?: "String" | "Number" | "Enum";
  label?: string;
  desc?: string;
  options?: string[];
  labels?: Record<string, string>;
  placeholder?: string;
  /** Field only applies to S3-compatible providers. */
  s3Only?: boolean;
};

const PROVIDER_FIELDS: ProviderFieldDef[] = [
  {
    key: "backend",
    label: "admin.storage.field.blob-provider.label",
    desc: "admin.storage.field.blob-provider.desc",
    type: "Enum",
    options: ["local", "s3", "r2"],
    labels: STORAGE_BACKEND_LABEL_KEYS,
  },
  {
    key: "endpoint",
    type: "String",
    desc: "admin.storage.field.blob-endpoint.desc",
    placeholder: "https://s3.amazonaws.com",
    s3Only: true,
  },
  {
    key: "region",
    type: "String",
    desc: "admin.storage.field.blob-region.desc",
    placeholder: "us-east-1",
    s3Only: true,
  },
  {
    key: "access_key",
    type: "String",
    desc: "admin.storage.field.blob-access-key-id.desc",
    s3Only: true,
  },
  {
    key: "secret_key",
    type: "String",
    desc: "admin.storage.field.blob-secret-key.desc",
    s3Only: true,
  },
  {
    key: "bucket",
    type: "String",
    desc: "admin.storage.field.blob-bucket.desc",
    s3Only: true,
  },
  {
    key: "prefix",
    type: "String",
    label: "admin.config.storage.prefix.label",
    desc: "admin.config.storage.prefix.desc",
    placeholder: "myoxus/",
  },
];

const PROVIDER_FIELD_KEYS = PROVIDER_FIELDS.map((field) => field.key);

function ProvidersTab(props: ConfigTabProps) {
  const i18n = useI18n();
  const module = "storage";
  const fieldErrorsByPath = props.fieldErrorsByPath ?? {};
  const dirty = isFieldSetDirty(
    props.updates,
    module,
    PROVIDER_FIELD_KEYS,
    props.isGroupDirty(module),
  );
  const saving = props.isGroupSaving(module);
  const sourceConfig =
    props.patchedAppConfig[module] ?? props.appConfig[module];
  const schemaFieldMap = buildSchemaFieldMap(props.schema, module);
  const version = props.getGroupVersion(module);

  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const hasErrors = Object.keys(fieldErrors).length > 0;

  const onFieldErrorChange = useCallback((field: string, error?: string) => {
    setFieldErrors((prev) => {
      if (error) {
        if (prev[field] === error) return prev;
        return { ...prev, [field]: error };
      }
      if (!(field in prev)) return prev;
      const next = { ...prev };
      delete next[field];
      return next;
    });
  }, []);

  return (
    <Stack component="section">
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={2}>
          {i18n.t("admin.storage.section.providers")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.storage.section.providers-description")}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      <Stack key={`${module}-${version}`}>
        <SimpleGrid cols={2}>
          {PROVIDER_FIELDS.filter(
            (field) => sourceConfig?.backend !== "local" || !field.s3Only,
          ).map((field) => {
            const descriptor = ALL_CONFIG_DESCRIPTORS[module]?.[field.key];
            if (!descriptor) return null;
            const schemaField = schemaFieldMap[field.key];
            const defaultValue =
              sourceConfig?.[field.key] ??
              (field.type === "Enum" ? field.options?.[0] : undefined);
            const fieldPath = `${module}/${field.key}`;
            if (field.type === "Enum") {
              return (
                <ConfigSelectField
                  key={fieldPath}
                  field={fieldPath}
                  label={field.label}
                  desc={field.desc ?? descriptor.desc}
                  defaultValue={defaultValue}
                  onChange={props.onUpdate}
                  options={field.options ?? []}
                  labels={field.labels}
                  databaseWritable={schemaField?.databaseWritable}
                  restartRequired={Boolean(schemaField?.restart_required)}
                  error={fieldErrorsByPath[fieldPath]?.message}
                  onErrorChange={onFieldErrorChange}
                />
              );
            }
            return (
              <ConfigTextField
                key={fieldPath}
                field={fieldPath}
                label={field.label}
                desc={field.desc ?? descriptor.desc}
                defaultValue={defaultValue}
                onChange={props.onUpdate}
                sensitive={Boolean(schemaField?.sensitive)}
                databaseWritable={schemaField?.databaseWritable}
                restartRequired={Boolean(schemaField?.restart_required)}
                placeholder={field.placeholder}
                error={fieldErrorsByPath[fieldPath]?.message}
                onErrorChange={onFieldErrorChange}
              />
            );
          })}
        </SimpleGrid>
        <ConfigPageSaveButtons
          dirty={dirty}
          hasFieldError={hasErrors}
          saving={saving}
          onReset={() => props.onResetGroup(module)}
          onSave={() => props.onSaveGroup(module)}
        />
      </Stack>
    </Stack>
  );
}

// ---------------------------------------------------------------------------
// Limits & Quotas Tab (module: storage)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Paths & Locations Tab (module: storage)
// ---------------------------------------------------------------------------

const PATHS_FIELDS: Array<{
  key: string;
  label?: string;
  desc: string;
}> = [
  {
    key: "root",
    label: "admin.storage.field.storage-root.label",
    desc: "admin.storage.field.storage-root.desc",
  },
];

const PATHS_FIELD_KEYS = PATHS_FIELDS.map((field) => field.key);

function PathsTab(props: ConfigTabProps) {
  const i18n = useI18n();
  const module = "storage";
  const fieldErrorsByPath = props.fieldErrorsByPath ?? {};
  const sourceConfig =
    props.patchedAppConfig[module] ?? props.appConfig[module];
  const schemaFieldMap = buildSchemaFieldMap(props.schema, module);
  const version = props.getGroupVersion(module);

  return (
    <Stack component="section">
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={2}>
          {i18n.t("admin.storage.tab.paths")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.storage.section.paths-description")}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      <Stack key={`${module}-paths-${version}`}>
        <SimpleGrid cols={2}>
          {PATHS_FIELDS.map((field) => {
            const descriptor = ALL_CONFIG_DESCRIPTORS[module]?.[field.key];
            if (!descriptor) return null;
            const schemaField = schemaFieldMap[field.key];
            const fieldPath = `${module}/${field.key}`;
            return (
              <ConfigTextField
                key={fieldPath}
                field={fieldPath}
                label={field.label}
                desc={field.desc}
                defaultValue={sourceConfig?.[field.key]}
                onChange={props.onUpdate}
                sensitive={Boolean(schemaField?.sensitive)}
                databaseWritable={schemaField?.databaseWritable}
                restartRequired={Boolean(schemaField?.restart_required)}
                error={fieldErrorsByPath[fieldPath]?.message}
              />
            );
          })}
        </SimpleGrid>
      </Stack>
    </Stack>
  );
}

// ---------------------------------------------------------------------------
// Limits & Quotas Tab (module: storage)
// ---------------------------------------------------------------------------

const LIMITS_FIELDS: string[] = [
  "default_workspace_quota_mb",
  "max_upload_mb",
  "signed_url_ttl_seconds",
  "min_free_space_mb",
  "multipart_threshold_mb",
];

function LimitsTab(props: ConfigTabProps) {
  const i18n = useI18n();
  const module = "storage";
  const dirty = isFieldSetDirty(
    props.updates,
    module,
    [...PATHS_FIELD_KEYS, ...LIMITS_FIELDS],
    props.isGroupDirty(module),
  );
  const saving = props.isGroupSaving(module);
  const sourceConfig =
    props.patchedAppConfig[module] ?? props.appConfig[module];
  const schemaFieldMap = buildSchemaFieldMap(props.schema, module);
  const version = props.getGroupVersion(module);

  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const hasErrors = Object.keys(fieldErrors).length > 0;

  const onFieldErrorChange = useCallback((field: string, error?: string) => {
    setFieldErrors((prev) => {
      if (error) {
        if (prev[field] === error) return prev;
        return { ...prev, [field]: error };
      }
      if (!(field in prev)) return prev;
      const next = { ...prev };
      delete next[field];
      return next;
    });
  }, []);

  return (
    <Stack component="section">
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={2}>
          {i18n.t("admin.storage.tab.limits")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.storage.section.limits-description")}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      <Stack key={`${module}-${version}`}>
        <SimpleGrid cols={2}>
          {LIMITS_FIELDS.map((field) => {
            const descriptor = ALL_CONFIG_DESCRIPTORS[module]?.[field];
            if (!descriptor) return null;
            const schemaField = schemaFieldMap[field];

            if (field === "default_workspace_quota_mb") {
              const mbValue =
                sourceConfig?.[field] != null
                  ? Number(sourceConfig[field])
                  : null;
              const desc = i18n.t(descriptor.desc);
              return (
                <SettingsField key={`${module}/${field}`} label={desc}>
                  <SizeUnitInput
                    ariaLabel={desc}
                    unitAriaLabel={i18n.t("admin.config.input.size-unit")}
                    value={mbValue}
                    onChange={(mb) => props.onUpdate(`${module}/${field}`, mb)}
                    allowGb={true}
                    disabled={schemaField?.databaseWritable === false}
                  />
                </SettingsField>
              );
            }

            return (
              <ConfigNumberField
                key={`${module}/${field}`}
                field={`${module}/${field}`}
                desc={descriptor.desc}
                defaultValue={sourceConfig?.[field]}
                onChange={props.onUpdate}
                suffix={descriptor.suffix}
                min={schemaField?.min ?? undefined}
                max={schemaField?.max ?? undefined}
                databaseWritable={schemaField?.databaseWritable}
                restartRequired={Boolean(schemaField?.restart_required)}
                onErrorChange={onFieldErrorChange}
              />
            );
          })}
        </SimpleGrid>

        <ConfigPageSaveButtons
          dirty={dirty}
          hasFieldError={hasErrors}
          saving={saving}
          onReset={() => props.onResetGroup(module)}
          onSave={() => props.onSaveGroup(module)}
        />
      </Stack>
    </Stack>
  );
}

// ---------------------------------------------------------------------------
// Directories Tab — live disk usage for server-managed directories
// ---------------------------------------------------------------------------

/**
 * Format a byte count as a locale-aware string with 2 decimal places for
 * kilobytes and above (`1073741824` → `"1.00\u00a0GB"` / `"1,00\u00a0GB"`).
 */
export function formatBytes(bytes: number, language?: string): string {
  const normalized = Number.isFinite(bytes) ? Math.max(0, bytes) : 0;
  return formatAdminBytes(language, normalized, {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  });
}

export function DirectoriesTab() {
  const i18n = useI18n();
  const { data, error, isLoading, isValidating, mutate } = useQuery(
    { query: serverDirectoriesQuery },
    { revalidateOnFocus: false },
  );

  const directories = data?.admin?.serverDirectories ?? [];

  return (
    <Stack component="section">
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={2}>
          {i18n.t("admin.storage.section.directories")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.storage.section.directories-description")}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      {error ? (
        <SettingsNotice
          tone="error"
          title={i18n.t("com.myoxus.settings.common.load-error")}
        >
          {error.message}
          <Group>
            <Button
              disabled={isValidating}
              onClick={() => void mutate(undefined, { throwOnError: false })}
            >
              {i18n.t("admin.error.retry")}
            </Button>
          </Group>
        </SettingsNotice>
      ) : isLoading ? (
        <SettingsSkeleton />
      ) : directories.length === 0 ? (
        <SettingsEmptyState
          title={i18n.t("admin.storage.section.directories-empty")}
        />
      ) : (
        <TableScrollContainer>
          <Table data-testid="directories-table">
            <TableHeader>
              <TableRow>
                <TableHead>{i18n.t("admin.storage.dir.name")}</TableHead>
                <TableHead>{i18n.t("admin.storage.dir.path")}</TableHead>
                <TableHead>{i18n.t("admin.storage.dir.status")}</TableHead>
                <TableHead ta="right">
                  {i18n.t("admin.storage.dir.size")}
                </TableHead>
                <TableHead ta="right">
                  {i18n.t("admin.storage.dir.free-space")}
                </TableHead>
                <TableHead ta="right">
                  {i18n.t("admin.storage.dir.capacity")}
                </TableHead>
                <TableHead ta="right">
                  {i18n.t("admin.storage.dir.entries")}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {directories.map((dir) => (
                <TableRow key={dir.name} data-testid={`dir-row-${dir.name}`}>
                  <TableCell>
                    {resolveServerDirectoryLabel(i18n, dir.name)}
                  </TableCell>
                  <TableCell mono muted truncate>
                    {dir.path}
                  </TableCell>
                  <TableCell>
                    {dir.exists ? (
                      <Badge tone="success">
                        {i18n.t("admin.storage.dir.status-exists")}
                      </Badge>
                    ) : (
                      <Badge tone="error">
                        {i18n.t("admin.storage.dir.status-missing")}
                      </Badge>
                    )}
                  </TableCell>
                  <TableCell tabular ta="right">
                    {formatBytes(dir.totalBytes, i18n.language)}
                  </TableCell>
                  <TableCell tabular ta="right">
                    {formatBytes(dir.freeBytes, i18n.language)}
                  </TableCell>
                  <TableCell tabular ta="right">
                    {formatBytes(dir.capacityBytes, i18n.language)}
                  </TableCell>
                  <TableCell tabular ta="right">
                    {dir.entryCount}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableScrollContainer>
      )}
    </Stack>
  );
}

// ---------------------------------------------------------------------------
// Main Page
// ---------------------------------------------------------------------------

const TAB_IDS = [
  "workspace-storage",
  "blob-storage",
  "blob-gc",
  "orphaned",
] as const;

function resolveReportedFreeBytes(
  directories: readonly {
    name: string;
    exists: boolean;
    freeBytes: number;
  }[],
): number | null {
  const existing = directories.filter(
    (dir) =>
      dir.exists &&
      typeof dir.freeBytes === "number" &&
      Number.isFinite(dir.freeBytes),
  );
  if (existing.length === 0) return null;
  const blobDir = existing.find((dir) => dir.name === "Blob Storage");
  if (blobDir) return blobDir.freeBytes;
  return Math.min(...existing.map((dir) => dir.freeBytes));
}

export function StoragePage() {
  const i18n = useI18n();
  const [activeTab, setActiveTab] = useUrlSyncedAdminTab(
    TAB_IDS,
    "workspace-storage",
  );
  const {
    data: directoriesData,
    error: directoriesError,
    isLoading: directoriesLoading,
  } = useQuery({ query: serverDirectoriesQuery }, { revalidateOnFocus: false });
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
    updates,
    isLoading,
    schemaError,
    valuesError,
  } = useAppConfig();
  const revalidateServerConfig = useRevalidateServerConfig();

  const handleSaveGroup = useCallback(
    async (module: string) => {
      await saveGroup(module);
      await revalidateServerConfig();
    },
    [saveGroup, revalidateServerConfig],
  );

  const configProps: ConfigTabProps = {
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
    updates,
  };
  const workspaceStorageDirty = isFieldSetDirty(
    updates,
    "storage",
    [...PATHS_FIELD_KEYS, ...LIMITS_FIELDS],
    isGroupDirty("storage"),
  );
  const blobStorageDirty = isFieldSetDirty(
    updates,
    "storage",
    PROVIDER_FIELD_KEYS,
    isGroupDirty("storage"),
  );
  const blobGcDirty = isFieldSetDirty(
    updates,
    "storage",
    BLOB_GC_FIELD_KEYS,
    isGroupDirty("storage"),
  );

  const hasLoadedSummary =
    !isLoading &&
    !schemaError &&
    !valuesError &&
    Object.keys(appConfig ?? {}).length > 0;
  const storageCfg = appConfig.storage as Record<string, unknown> | undefined;
  const backendRaw =
    typeof storageCfg?.backend === "string" &&
    storageCfg.backend.trim().length > 0
      ? storageCfg.backend.trim()
      : null;
  const backendLabel = backendRaw
    ? resolveStorageBackendLabel(i18n, backendRaw)
    : null;
  const reportedFreeBytes =
    !directoriesLoading && !directoriesError
      ? resolveReportedFreeBytes(
          directoriesData?.admin?.serverDirectories ?? [],
        )
      : null;
  const defaultQuotaMb =
    typeof storageCfg?.default_workspace_quota_mb === "number" &&
    Number.isFinite(storageCfg.default_workspace_quota_mb)
      ? storageCfg.default_workspace_quota_mb
      : null;
  const formatMb = (value: number) =>
    `${new Intl.NumberFormat(i18n.language).format(value)}\u00a0MB`;

  return (
    <AdminPageFrame
      title={i18n.t("admin.storage.title")}
      routeAnchor="admin-route-storage"
      actions={
        <MetricStack
          data-testid="storage-status-summary"
          rows={[
            {
              label: i18n.t("admin.storage.tab.blob-storage"),
              value:
                hasLoadedSummary && backendLabel ? (
                  <Badge tone="info">{backendLabel}</Badge>
                ) : (
                  "—"
                ),
            },
            {
              label: i18n.t("admin.storage.dir.free-space"),
              value:
                reportedFreeBytes !== null ? (
                  <Badge tone="neutral">
                    {formatBytes(reportedFreeBytes, i18n.language)}
                  </Badge>
                ) : (
                  "—"
                ),
            },
            {
              label: i18n.t("admin.storage.tab.limits"),
              value:
                hasLoadedSummary && defaultQuotaMb !== null ? (
                  <Badge tone="neutral">
                    {defaultQuotaMb > 0
                      ? formatMb(defaultQuotaMb)
                      : i18n.t("admin.common.disabled")}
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
          items={[
            {
              value: "workspace-storage",
              label: i18n.t("admin.storage.tab.workspace-storage"),
              testId: "storage-tab-workspace-storage",
              badge: workspaceStorageDirty ? (
                <StatusDot tone="warning" />
              ) : undefined,
            },
            {
              value: "blob-storage",
              label: i18n.t("admin.storage.tab.blob-storage"),
              testId: "storage-tab-blob-storage",
              badge: blobStorageDirty ? (
                <StatusDot tone="warning" />
              ) : undefined,
            },
            {
              value: "blob-gc",
              label: i18n.t("admin.storage.tab.blob-gc"),
              testId: "storage-tab-blob-gc",
              badge: blobGcDirty ? <StatusDot tone="warning" /> : undefined,
            },
            {
              value: "orphaned",
              label: i18n.t("admin.storage.tab.orphaned-workspaces"),
              testId: "storage-tab-orphaned",
            },
          ]}
        />
        <AdminPageScroll>
          <Stack>
            <TabsContent value="workspace-storage" layout="stack" forceMount>
              <PathsTab {...configProps} />
              <LimitsTab {...configProps} />
              <DirectoriesTab />
            </TabsContent>

            <TabsContent value="blob-storage" layout="stack" forceMount>
              <ProvidersTab {...configProps} />
            </TabsContent>

            <TabsContent value="blob-gc" layout="stack" forceMount>
              <BlobGcContent {...configProps} />
            </TabsContent>

            <TabsContent value="orphaned" layout="stack" forceMount>
              <OrphanedWorkspacesContent />
            </TabsContent>
          </Stack>
        </AdminPageScroll>
      </Tabs>
    </AdminPageFrame>
  );
}
export { StoragePage as Component };
