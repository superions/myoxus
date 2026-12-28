// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import {
  AccessTokenService,
  ServerService,
  UserFeatureService,
} from "@myoxus/core/modules/server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import { CopyIcon, DoneIcon, McpIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { Fragment, useEffect, useMemo, useState } from "react";

import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Button,
  CopyButton,
  Divider,
  ErrorMessage,
  Group,
  MonoText,
  MyoxusTitle,
  notify,
  SettingsControlEmpty,
  SettingsListItemMeta,
  SettingsNotice,
  SettingsSection,
  SettingsStatusText,
  SettingsSwitchRow,
  Skeleton,
  Stack,
  TerminalPanel,
} from "../primitives";
import { IntegrationSettingHeader } from "../workspace-setting/integration/setting";

/**
 * Canonical 16 personal MCP API-key scopes matching
 * `MANUAL_MCP_API_KEY_SCOPES` on the Rust server.
 */
const CANONICAL_MCP_SCOPES = [
  "read:workspaces",
  "write:workspaces",
  "read:docs",
  "write:docs",
  "read:databases",
  "write:databases",
  "read:document_graph",
  "read:templates",
  "read:automations",
  "write:automations",
  "read:calendar",
  "write:calendar",
  "read:users",
  "write:users",
  "read:organization",
  "write:organization",
] as const;

type McpScope = (typeof CANONICAL_MCP_SCOPES)[number];

/** Least-privilege readonly defaults selected for new personal MCP keys. */
const DEFAULT_SELECTED_SCOPES: readonly McpScope[] = [
  "read:workspaces",
  "read:docs",
];

/** Elevated scopes that require an active global administrator. */
const ADMIN_ONLY_SCOPES: readonly McpScope[] = [
  "read:users",
  "write:users",
  "read:organization",
  "write:organization",
];

const ADMIN_ONLY_SCOPE_SET = new Set<string>(ADMIN_ONLY_SCOPES);

type StandardScopeGroupId =
  | "documents"
  | "workspaces"
  | "databases"
  | "calendar"
  | "automations"
  | "graph-templates";

type ScopeGroupDefinition = {
  readonly id: StandardScopeGroupId;
  readonly scopes: readonly McpScope[];
};

const STANDARD_SCOPE_GROUPS: readonly ScopeGroupDefinition[] = [
  {
    id: "documents",
    scopes: ["read:docs", "write:docs"],
  },
  {
    id: "workspaces",
    scopes: ["read:workspaces", "write:workspaces"],
  },
  {
    id: "databases",
    scopes: ["read:databases", "write:databases"],
  },
  {
    id: "calendar",
    scopes: ["read:calendar", "write:calendar"],
  },
  {
    id: "automations",
    scopes: ["read:automations", "write:automations"],
  },
  {
    id: "graph-templates",
    scopes: ["read:document_graph", "read:templates"],
  },
];

const SCOPE_GROUP_TITLE_KEYS = {
  documents: "com.myoxus.integration.mcp-server.scope-group.documents.title",
  workspaces: "com.myoxus.integration.mcp-server.scope-group.workspaces.title",
  databases: "com.myoxus.integration.mcp-server.scope-group.databases.title",
  calendar: "com.myoxus.integration.calendar.name",
  automations: "com.myoxus.database.automation.title",
  "graph-templates":
    "com.myoxus.integration.mcp-server.scope-group.graph-templates.title",
} as const;

const SCOPE_TITLE_KEYS = {
  "read:workspaces": "com.myoxus.integration.mcp-server.scope.read.title",
  "write:workspaces": "com.myoxus.integration.mcp-server.scope.write.title",
  "read:docs": "com.myoxus.integration.mcp-server.scope.read.title",
  "write:docs": "com.myoxus.integration.mcp-server.scope.write.title",
  "read:databases": "com.myoxus.integration.mcp-server.scope.read.title",
  "write:databases": "com.myoxus.integration.mcp-server.scope.write.title",
  "read:calendar": "com.myoxus.integration.mcp-server.scope.read.title",
  "write:calendar": "com.myoxus.integration.mcp-server.scope.write.title",
  "read:automations": "com.myoxus.integration.mcp-server.scope.read.title",
  "write:automations": "com.myoxus.integration.mcp-server.scope.write.title",
  "read:document_graph":
    "com.myoxus.integration.mcp-server.scope.document-graph-read.title",
  "read:templates":
    "com.myoxus.integration.mcp-server.scope.templates-read.title",
  "read:users": "com.myoxus.integration.mcp-server.scope.users-read.title",
  "write:users": "com.myoxus.integration.mcp-server.scope.users-write.title",
  "read:organization":
    "com.myoxus.integration.mcp-server.scope.organization-read.title",
  "write:organization":
    "com.myoxus.integration.mcp-server.scope.organization-write.title",
} as const;

const SCOPE_DESC_KEYS = {
  "read:workspaces":
    "com.myoxus.integration.mcp-server.scope.workspaces-read.desc",
  "write:workspaces":
    "com.myoxus.integration.mcp-server.scope.workspace-write.desc",
  "read:docs": "com.myoxus.integration.mcp-server.scope.docs-read.desc",
  "write:docs": "com.myoxus.integration.mcp-server.scope.write.desc",
  "read:databases":
    "com.myoxus.integration.mcp-server.scope.databases-read.desc",
  "write:databases":
    "com.myoxus.integration.mcp-server.scope.databases-write.desc",
  "read:calendar": "com.myoxus.integration.mcp-server.scope.calendar-read.desc",
  "write:calendar":
    "com.myoxus.integration.mcp-server.scope.calendar-write.desc",
  "read:automations":
    "com.myoxus.integration.mcp-server.scope.automations-read.desc",
  "write:automations":
    "com.myoxus.integration.mcp-server.scope.automations-write.desc",
  "read:document_graph":
    "com.myoxus.integration.mcp-server.scope.document-graph-read.desc",
  "read:templates":
    "com.myoxus.integration.mcp-server.scope.templates-read.desc",
  "read:users": "com.myoxus.integration.mcp-server.scope.users-read.desc",
  "write:users": "com.myoxus.integration.mcp-server.scope.users-write.desc",
  "read:organization":
    "com.myoxus.integration.mcp-server.scope.organization-read.desc",
  "write:organization":
    "com.myoxus.integration.mcp-server.scope.organization-write.desc",
} as const;

type CapabilityCategoryId =
  | "documents"
  | "presentations"
  | "workbooks"
  | "search-graph"
  | "governance-office"
  | "databases"
  | "calendar-automations"
  | "workspace-ops"
  | "admin";

type CapabilityCategory = {
  readonly id: CapabilityCategoryId;
  readonly adminOnly?: boolean;
  readonly scopes: readonly McpScope[];
  readonly tools: readonly string[];
};

/**
 * Categorized overview of shipped server MCP capabilities and representative
 * canonical tool names verified against `server/crates/mcp/src/tool_registry/`.
 */
const CAPABILITY_OVERVIEW: readonly CapabilityCategory[] = [
  {
    id: "documents",
    scopes: ["read:docs", "write:docs"],
    tools: [
      "read_doc",
      "list_pages",
      "create_page",
      "update_doc",
      "doc_patch",
      "folder_tree",
      "folder_create",
      "document_tags_set",
      "blob_list",
      "blob_upload",
      "comment_thread_list",
      "document_template_instantiate",
    ],
  },
  {
    id: "presentations",
    scopes: ["read:workspaces", "read:docs", "write:docs"],
    tools: [
      "presentation_template_list",
      "presentation_create",
      "presentation_get",
      "presentation_slide_get",
      "presentation_patch",
      "presentation_preview",
      "presentation_import_pptx",
      "presentation_export_pptx",
    ],
  },
  {
    id: "workbooks",
    scopes: ["read:docs", "write:docs"],
    tools: [
      "workbook_list",
      "workbook_get",
      "workbook_read_range",
      "workbook_formula_get",
      "workbook_create",
      "workbook_edit",
      "workbook_import",
      "workbook_export",
      "workbook_calc_table_read",
      "workbook_calc_table_insert",
    ],
  },
  {
    id: "search-graph",
    scopes: [
      "read:docs",
      "write:docs",
      "read:document_graph",
      "read:templates",
    ],
    tools: [
      "search_docs",
      "rag_context_match",
      "document_graph_read",
      "document_unlinked_mentions",
      "document_metadata_index_query",
      "doc_custom_properties_update",
      "doc_review_planning_configure",
      "template_suggestions",
      "okf_bundle_validate",
      "okf_bundle_export",
      "okf_bundle_import",
      "okf_verification_record",
    ],
  },
  {
    id: "governance-office",
    scopes: ["read:workspaces", "read:docs", "write:docs"],
    tools: [
      "doc_permissions_get",
      "doc_access_update",
      "doc_version_list",
      "doc_version_diff",
      "doc_version_restore",
      "trash_list",
      "diagram_mermaid_validate",
      "diagram_template_list",
      "document_import_office",
      "document_export_office",
      "pdf_export_create",
      "workspace_export_bundle",
      "transcription_submit",
    ],
  },
  {
    id: "databases",
    scopes: ["read:databases", "write:databases", "read:templates"],
    tools: [
      "database_list",
      "database_get",
      "database_query",
      "database_search",
      "database_create",
      "database_row_create",
      "database_row_update",
      "database_rows_bulk_update",
      "workspace_tasks_list",
      "project_create",
      "task_recurrence_configure",
      "database_row_reminder_set",
      "database_assistants_list",
      "database_assistant_execute",
    ],
  },
  {
    id: "calendar-automations",
    scopes: [
      "read:calendar",
      "write:calendar",
      "read:automations",
      "write:automations",
    ],
    tools: [
      "calendar_events_list",
      "calendar_conflicts_check",
      "calendar_free_busy",
      "calendar_event_create",
      "calendar_event_update",
      "calendar_event_delete",
      "calendar_event_rsvp_update",
      "calendar_ics_export",
      "calendar_ics_import",
      "automation_list",
      "automation_get",
      "automation_create",
      "automation_disable",
      "automation_run_list",
      "automation_run_retry",
    ],
  },
  {
    id: "workspace-ops",
    scopes: ["read:workspaces", "write:workspaces", "read:docs", "write:docs"],
    tools: [
      "list_workspaces",
      "workspace_get",
      "workspace_update",
      "workspace_member_list",
      "git_sync_status",
      "git_sync_runs_list",
      "git_sync_conflicts_list",
      "git_sync_trigger",
      "workspace_content_op_preflight",
      "workspace_content_op_execute",
      "workspace_content_op_undo",
      "document_branding_update",
      "pdf_export_settings_update",
      "notification_list",
      "notification_mark_read",
    ],
  },
  {
    id: "admin",
    adminOnly: true,
    scopes: [
      "read:users",
      "write:users",
      "read:organization",
      "write:organization",
    ],
    tools: [
      "user_list",
      "user_get",
      "user_create",
      "user_update",
      "user_suspend",
      "user_set_admin",
      "organization_get",
      "organization_unit_list",
      "organization_unit_create",
      "organization_unit_move",
      "organization_unit_member_add",
      "organization_unit_member_set_role",
    ],
  },
];

const CAPABILITY_TITLE_KEYS = {
  documents: "com.myoxus.integration.mcp-server.capabilities.documents.title",
  presentations:
    "com.myoxus.integration.mcp-server.capabilities.presentations.title",
  workbooks: "com.myoxus.integration.mcp-server.capabilities.workbooks.title",
  "search-graph":
    "com.myoxus.integration.mcp-server.capabilities.search-graph.title",
  "governance-office":
    "com.myoxus.integration.mcp-server.capabilities.governance-office.title",
  databases: "com.myoxus.integration.mcp-server.scope-group.databases.title",
  "calendar-automations":
    "com.myoxus.integration.mcp-server.capabilities.calendar-automations.title",
  "workspace-ops":
    "com.myoxus.integration.mcp-server.capabilities.workspace-ops.title",
  admin: "com.myoxus.integration.mcp-server.scope-group.admin.title",
} as const;

const CAPABILITY_DESC_KEYS = {
  documents: "com.myoxus.integration.mcp-server.capabilities.documents.desc",
  presentations:
    "com.myoxus.integration.mcp-server.capabilities.presentations.desc",
  workbooks: "com.myoxus.integration.mcp-server.capabilities.workbooks.desc",
  "search-graph":
    "com.myoxus.integration.mcp-server.capabilities.search-graph.desc",
  "governance-office":
    "com.myoxus.integration.mcp-server.capabilities.governance-office.desc",
  databases: "com.myoxus.integration.mcp-server.capabilities.databases.desc",
  "calendar-automations":
    "com.myoxus.integration.mcp-server.capabilities.calendar-automations.desc",
  "workspace-ops":
    "com.myoxus.integration.mcp-server.capabilities.workspace-ops.desc",
  admin: "com.myoxus.integration.mcp-server.capabilities.admin.desc",
} as const;

function scopeBadgeTone(scope: string): "warning" | "info" | "neutral" {
  if (ADMIN_ONLY_SCOPE_SET.has(scope)) return "warning";
  if (scope.startsWith("write:")) return "info";
  return "neutral";
}

type RevealedMcpApiKey = {
  id: string;
  name: string;
  key?: string | null;
  scopes?: string[];
};

/**
 * Cleanroom MCP integration settings panel.
 * API keys belong to the authenticated person (`ApiKey.user_id`); the label
 * `mcp:<workspace_id>` identifies the originating workspace context only and
 * never implies workspace-scoped authorization.
 */
export const McpServerSettingPanel = () => {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const server = useService(ServerService).server;
  const accessTokenService = useService(AccessTokenService);
  const userFeatureService = useService(UserFeatureService);

  const keys = useLiveData(accessTokenService.mcpApiKeys$);
  const loading = useLiveData(accessTokenService.isRevalidating$);
  const error = useLiveData(accessTokenService.error$);
  const isGlobalAdmin =
    useLiveData(userFeatureService.userFeature.isAdmin$) === true;

  const [selectedScopeSet, setSelectedScopeSet] = useState<Set<McpScope>>(
    () => new Set<McpScope>(DEFAULT_SELECTED_SCOPES),
  );
  const [revealedApiKey, setRevealedApiKey] =
    useState<RevealedMcpApiKey | null>(null);
  const [mutating, setMutating] = useState(false);

  const apiKeyName = `mcp:${workspace.id}`;
  const workspaceName = useLiveData(workspace.name$) ?? workspace.id;

  useEffect(() => {
    accessTokenService.revalidate();
    userFeatureService.userFeature.revalidate();
  }, [accessTokenService, userFeatureService]);

  useEffect(() => {
    if (isGlobalAdmin) return;
    setSelectedScopeSet((prev) => {
      let hasAdminScope = false;
      for (const scope of prev) {
        if (ADMIN_ONLY_SCOPE_SET.has(scope)) {
          hasAdminScope = true;
          break;
        }
      }
      if (!hasAdminScope) return prev;
      const next = new Set<McpScope>();
      for (const scope of prev) {
        if (!ADMIN_ONLY_SCOPE_SET.has(scope)) {
          next.add(scope);
        }
      }
      return next;
    });
  }, [isGlobalAdmin]);

  const mcpApiKey = useMemo(
    () => keys?.find((key) => key.name === apiKeyName) ?? null,
    [apiKeyName, keys],
  );

  const displayedApiKey =
    revealedApiKey && (!mcpApiKey || revealedApiKey.id === mcpApiKey.id)
      ? revealedApiKey
      : mcpApiKey;
  const hasMcpToken = Boolean(displayedApiKey);
  const isRedactedDisplay = hasMcpToken && !revealedApiKey?.key;

  const selectedScopes = useMemo(
    () =>
      CANONICAL_MCP_SCOPES.filter(
        (scope) =>
          selectedScopeSet.has(scope) &&
          (isGlobalAdmin || !ADMIN_ONLY_SCOPE_SET.has(scope)),
      ),
    [isGlobalAdmin, selectedScopeSet],
  );

  const visibleCapabilities = useMemo(
    () =>
      CAPABILITY_OVERVIEW.filter(
        (category) => !category.adminOnly || isGlobalAdmin,
      ),
    [isGlobalAdmin],
  );

  const handleToggleScope = (scope: McpScope, checked: boolean) => {
    if (!isGlobalAdmin && ADMIN_ONLY_SCOPE_SET.has(scope)) {
      return;
    }
    setSelectedScopeSet((prev) => {
      const next = new Set(prev);
      if (checked) {
        next.add(scope);
      } else {
        next.delete(scope);
      }
      return next;
    });
  };

  const handleGenerateAccessToken = useAsyncCallback(async () => {
    if (mutating || selectedScopes.length === 0) return;
    setMutating(true);
    try {
      if (mcpApiKey) {
        await accessTokenService.revokeMcpApiKey(mcpApiKey.id);
      }
      const created = await accessTokenService.createMcpApiKey(apiKeyName, [
        ...selectedScopes,
      ]);
      setRevealedApiKey(created);
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setMutating(false);
    }
  }, [accessTokenService, apiKeyName, mcpApiKey, mutating, selectedScopes]);

  const handleRevokeAccessToken = useAsyncCallback(async () => {
    const targetId = mcpApiKey?.id ?? revealedApiKey?.id;
    if (!targetId || mutating) return;
    setMutating(true);
    try {
      await accessTokenService.revokeMcpApiKey(targetId);
      setRevealedApiKey(null);
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setMutating(false);
    }
  }, [accessTokenService, mcpApiKey?.id, mutating, revealedApiKey?.id]);

  const configJson = useMemo(() => {
    if (!displayedApiKey) return null;
    const mcpEndpoint = `${server.baseUrl.replace(/\/$/, "")}/mcp`;
    return JSON.stringify(
      {
        mcpServers: {
          [`myoxus_workspace_${workspace.id}`]: {
            type: "streamable-http",
            url: mcpEndpoint,
            note: t["com.myoxus.integration.mcp-server.config.note"]({
              name: workspaceName,
            }),
            headers: {
              Authorization: `Bearer ${revealedApiKey?.key ?? "[REDACTED]"}`,
            },
          },
        },
      },
      null,
      2,
    );
  }, [
    displayedApiKey,
    revealedApiKey?.key,
    server.baseUrl,
    t,
    workspace.id,
    workspaceName,
  ]);

  if (keys === null && loading) {
    return (
      <Stack gap="md">
        <IntegrationSettingHeader
          icon={<McpIcon />}
          name={t["com.myoxus.integration.mcp-server.name"]()}
          desc={t["com.myoxus.integration.mcp-server.desc"]()}
        />
        <Skeleton height="3rem" />
      </Stack>
    );
  }

  if (keys === null && error !== null) {
    return (
      <Stack gap="md">
        <IntegrationSettingHeader
          icon={<McpIcon />}
          name={t["com.myoxus.integration.mcp-server.name"]()}
          desc={t["com.myoxus.integration.mcp-server.desc"]()}
        />
        <ErrorMessage>{UserFriendlyError.fromAny(error).message}</ErrorMessage>
      </Stack>
    );
  }

  return (
    <Stack gap="md">
      <IntegrationSettingHeader
        icon={<McpIcon />}
        name={t["com.myoxus.integration.mcp-server.name"]()}
        desc={t["com.myoxus.integration.mcp-server.desc"]()}
      />

      <SettingsSection
        title={t["com.myoxus.integration.mcp-server.token.title"]()}
        description={t["com.myoxus.integration.mcp-server.token.description"]()}
        actions={
          hasMcpToken ? (
            <Button
              variant="error"
              loading={mutating}
              disabled={mutating}
              onClick={handleRevokeAccessToken}
            >
              {t["Delete"]()}
            </Button>
          ) : (
            <Button
              variant="primary"
              loading={mutating}
              disabled={mutating || selectedScopes.length === 0}
              onClick={handleGenerateAccessToken}
            >
              {t["com.myoxus.integration.mcp-server.token.create"]()}
            </Button>
          )
        }
      >
        <Stack gap="sm">
          {error ? (
            <ErrorMessage>
              {UserFriendlyError.fromAny(error).message}
            </ErrorMessage>
          ) : null}

          {displayedApiKey ? (
            <>
              <Group justify="space-between" align="center" wrap="wrap">
                <Stack gap="xs">
                  <Group gap="xs" align="center" wrap="wrap">
                    <MonoText>{displayedApiKey.name}</MonoText>
                    <Badge tone="success">
                      {t["com.myoxus.common.active"]()}
                    </Badge>
                  </Group>
                  {displayedApiKey.scopes &&
                  displayedApiKey.scopes.length > 0 ? (
                    <Group
                      gap="xs"
                      wrap="wrap"
                      data-myoxus-ui-role="mcp-active-scope-list"
                    >
                      {displayedApiKey.scopes.map((scope) => (
                        <Badge
                          key={scope}
                          tone={scopeBadgeTone(scope)}
                          data-myoxus-ui-role="mcp-active-scope-badge"
                        >
                          <MonoText>{scope}</MonoText>
                        </Badge>
                      ))}
                    </Group>
                  ) : null}
                </Stack>
                <Button
                  variant="secondary"
                  size="compact"
                  loading={mutating}
                  disabled={mutating || selectedScopes.length === 0}
                  onClick={handleGenerateAccessToken}
                >
                  {t["com.myoxus.integration.mcp-server.token.create"]()}
                </Button>
              </Group>
              <Divider />
            </>
          ) : null}

          <Stack gap="xs">
            <SettingsListItemMeta>
              {t["com.myoxus.integration.mcp-server.scopes.selected-label"]()}
            </SettingsListItemMeta>
            {selectedScopes.length > 0 ? (
              <Group gap="xs" wrap="wrap" data-myoxus-ui-role="mcp-scope-list">
                {selectedScopes.map((scope) => (
                  <Badge
                    key={scope}
                    tone={scopeBadgeTone(scope)}
                    data-myoxus-ui-role="mcp-scope-badge"
                  >
                    <MonoText>{scope}</MonoText>
                  </Badge>
                ))}
              </Group>
            ) : (
              <SettingsStatusText tone="warning">
                {t["com.myoxus.integration.mcp-server.scopes.empty-warning"]()}
              </SettingsStatusText>
            )}
          </Stack>

          <Divider />

          <Stack gap="sm">
            {STANDARD_SCOPE_GROUPS.map((group, groupIndex) => (
              <Fragment key={group.id}>
                {groupIndex > 0 ? <Divider /> : null}
                <Stack gap="2xs" data-myoxus-ui-role="mcp-scope-group">
                  <MyoxusTitle order={4} typographySlot="heading-small">
                    {t[SCOPE_GROUP_TITLE_KEYS[group.id]]()}
                  </MyoxusTitle>
                  <Stack gap={0}>
                    {group.scopes.map((scope, scopeIndex) => (
                      <SettingsSwitchRow
                        key={scope}
                        label={
                          <>
                            {t[SCOPE_TITLE_KEYS[scope]]()}
                            {" · "}
                            <MonoText>{scope}</MonoText>
                          </>
                        }
                        description={t[SCOPE_DESC_KEYS[scope]]()}
                        checked={selectedScopeSet.has(scope)}
                        disabled={mutating}
                        separated={scopeIndex < group.scopes.length - 1}
                        testId={`mcp-scope-switch:${scope}`}
                        onChange={(checked) =>
                          handleToggleScope(scope, checked)
                        }
                      />
                    ))}
                  </Stack>
                </Stack>
              </Fragment>
            ))}

            {isGlobalAdmin ? (
              <>
                <Divider />
                <Accordion data-myoxus-ui-role="mcp-admin-scope-accordion">
                  <AccordionItem value="admin-scopes">
                    <AccordionControl>
                      <Group gap="xs" align="center" wrap="wrap">
                        <span>
                          {t[
                            "com.myoxus.integration.mcp-server.scope-group.admin.title"
                          ]()}
                        </span>
                        <Badge tone="warning">
                          {t[
                            "com.myoxus.integration.mcp-server.scope-group.admin.badge"
                          ]()}
                        </Badge>
                      </Group>
                    </AccordionControl>
                    <AccordionPanel>
                      <Stack gap="sm">
                        <SettingsNotice tone="warning">
                          {t[
                            "com.myoxus.integration.mcp-server.scope-group.admin.warning"
                          ]()}
                        </SettingsNotice>
                        <Stack gap={0}>
                          {ADMIN_ONLY_SCOPES.map((scope, scopeIndex) => (
                            <SettingsSwitchRow
                              key={scope}
                              label={
                                <>
                                  {t[SCOPE_TITLE_KEYS[scope]]()}
                                  {" · "}
                                  <MonoText>{scope}</MonoText>
                                </>
                              }
                              description={t[SCOPE_DESC_KEYS[scope]]()}
                              checked={selectedScopeSet.has(scope)}
                              disabled={mutating}
                              separated={
                                scopeIndex < ADMIN_ONLY_SCOPES.length - 1
                              }
                              testId={`mcp-scope-switch:${scope}`}
                              onChange={(checked) =>
                                handleToggleScope(scope, checked)
                              }
                            />
                          ))}
                        </Stack>
                      </Stack>
                    </AccordionPanel>
                  </AccordionItem>
                </Accordion>
              </>
            ) : null}
          </Stack>
        </Stack>
      </SettingsSection>

      <SettingsSection
        title={t["com.myoxus.integration.mcp-server.config.title"]()}
        description={t["com.myoxus.integration.mcp-server.config.note"]({
          name: workspaceName,
        })}
        actions={
          <CopyButton value={configJson ?? ""} timeout={2000}>
            {({ copied, copy }) => (
              <Button
                prefix={copied ? <DoneIcon /> : <CopyIcon />}
                disabled={!configJson || mutating || isRedactedDisplay}
                tooltip={
                  isRedactedDisplay
                    ? t[
                        "com.myoxus.integration.mcp-server.copy-json.disabled-hint"
                      ]()
                    : undefined
                }
                onClick={() => {
                  copy();
                  notify.success({ title: t["Copied to clipboard"]() });
                }}
              >
                {t["com.myoxus.integration.mcp-server.config.copy-json"]()}
              </Button>
            )}
          </CopyButton>
        }
      >
        {configJson ? (
          <TerminalPanel>{configJson}</TerminalPanel>
        ) : (
          <SettingsControlEmpty>
            {t["com.myoxus.integration.mcp-server.config.empty"]()}
          </SettingsControlEmpty>
        )}
      </SettingsSection>

      <SettingsSection
        title={t["com.myoxus.integration.mcp-server.tools.title"]()}
        description={t[
          "com.myoxus.integration.mcp-server.capabilities.description"
        ]()}
      >
        <Accordion multiple data-myoxus-ui-role="mcp-tool-list">
          {visibleCapabilities.map((category) => (
            <AccordionItem key={category.id} value={category.id}>
              <AccordionControl>
                <Group
                  gap="xs"
                  justify="space-between"
                  align="center"
                  wrap="wrap"
                >
                  <span>{t[CAPABILITY_TITLE_KEYS[category.id]]()}</span>
                  <Group gap="xs" wrap="wrap">
                    {category.scopes.map((scope) => (
                      <Badge key={scope} tone={scopeBadgeTone(scope)}>
                        <MonoText>{scope}</MonoText>
                      </Badge>
                    ))}
                  </Group>
                </Group>
              </AccordionControl>
              <AccordionPanel>
                <Stack gap="xs">
                  <SettingsListItemMeta>
                    {t[CAPABILITY_DESC_KEYS[category.id]]()}
                  </SettingsListItemMeta>
                  <MonoText>{category.tools.join(", ")}</MonoText>
                </Stack>
              </AccordionPanel>
            </AccordionItem>
          ))}
        </Accordion>
      </SettingsSection>
    </Stack>
  );
};
