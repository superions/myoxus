// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { AccessTokenService, ServerService } from "@myoxus/core/modules/server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import { CopyIcon, DoneIcon, McpIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { useEffect, useMemo, useState } from "react";

import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Button,
  CopyButton,
  ErrorMessage,
  Group,
  MonoText,
  notify,
  SettingsControlEmpty,
  SettingsListItemMeta,
  SettingsSection,
  SettingsSwitchRow,
  Skeleton,
  Stack,
  TerminalPanel,
} from "../primitives";
import { IntegrationSettingHeader } from "../workspace-setting/integration/setting";

const BASE_READ_SCOPES = [
  "read:workspaces",
  "read:docs",
  "read:calendar",
] as const;

const MCP_CALENDAR_WRITE_SCOPE = "write:calendar";

type ToolCapability = {
  readonly scope: string;
  readonly toolName: string;
  readonly descriptionKey: string;
};

const TOOL_CATALOG: readonly ToolCapability[] = [
  {
    scope: "read:docs",
    toolName: "read_doc",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.doc-read",
  },
  {
    scope: "read:docs",
    toolName: "search_docs",
    descriptionKey:
      "com.myoxus.integration.mcp-server.tools.doc-keyword-search",
  },
  {
    scope: "write:docs",
    toolName: "create_page / update_doc / delete_page / doc_version_create",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.doc-write",
  },
  {
    scope: "write:docs",
    toolName: "doc_patch",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.doc-patch",
  },
  {
    scope: "write:docs",
    toolName: "doc_metadata_update / doc_metadata_transition",
    descriptionKey:
      "com.myoxus.integration.mcp-server.tools.doc-metadata-write",
  },
  {
    scope: "write:docs",
    toolName: "folder_create / folder_update / folder_delete",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.folder-write",
  },
  {
    scope: "write:docs",
    toolName:
      "folder_entry_list / folder_entry_create / folder_entry_update / folder_entry_delete",
    descriptionKey:
      "com.myoxus.integration.mcp-server.tools.folder-entry-write",
  },
  {
    scope: "read:docs",
    toolName: "blob_list / blob_get_metadata / blob_read",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.blob-read",
  },
  {
    scope: "write:docs",
    toolName: "blob_upload / blob_delete",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.blob-write",
  },
  {
    scope: "read:calendar",
    toolName: "calendar_events_list",
    descriptionKey: "com.myoxus.integration.calendar.name",
  },
  {
    scope: "read:calendar",
    toolName: "calendar_conflicts_check",
    descriptionKey:
      "com.myoxus.integration.calendar.event-dialog.overlaps-with",
  },
  {
    scope: "write:calendar",
    toolName: "calendar_event_create",
    descriptionKey: "com.myoxus.integration.calendar.add-event",
  },
  {
    scope: "write:calendar",
    toolName: "calendar_event_update",
    descriptionKey: "com.myoxus.integration.calendar.event-edit",
  },
  {
    scope: "write:calendar",
    toolName: "calendar_event_delete",
    descriptionKey: "com.myoxus.integration.calendar.event-delete",
  },
];

function lookupI18n(t: ReturnType<typeof useI18n>, key: string): string {
  const fn = (t as unknown as Record<string, (() => string) | undefined>)[key];
  return typeof fn === "function" ? fn() : key;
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

  const keys = useLiveData(accessTokenService.mcpApiKeys$);
  const loading = useLiveData(accessTokenService.isRevalidating$);
  const error = useLiveData(accessTokenService.error$);

  const [writeDocs, setWriteDocs] = useState(true);
  const [writeCalendar, setWriteCalendar] = useState(true);
  const [writeWorkspaces, setWriteWorkspaces] = useState(false);
  const [revealedApiKey, setRevealedApiKey] =
    useState<RevealedMcpApiKey | null>(null);
  const [mutating, setMutating] = useState(false);

  const apiKeyName = `mcp:${workspace.id}`;
  const workspaceName = useLiveData(workspace.name$) ?? workspace.id;

  useEffect(() => {
    accessTokenService.revalidate();
  }, [accessTokenService]);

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
    () => [
      ...BASE_READ_SCOPES,
      ...(writeDocs ? ["write:docs"] : []),
      ...(writeCalendar ? [MCP_CALENDAR_WRITE_SCOPE] : []),
      ...(writeWorkspaces ? ["write:workspaces"] : []),
    ],
    [writeCalendar, writeDocs, writeWorkspaces],
  );

  const displayedScopes = useMemo(
    () =>
      displayedApiKey?.scopes && displayedApiKey.scopes.length > 0
        ? displayedApiKey.scopes
        : selectedScopes,
    [displayedApiKey?.scopes, selectedScopes],
  );

  const handleGenerateAccessToken = useAsyncCallback(async () => {
    if (mutating) return;
    setMutating(true);
    try {
      if (mcpApiKey) {
        await accessTokenService.revokeMcpApiKey(mcpApiKey.id);
      }
      const created = await accessTokenService.createMcpApiKey(
        apiKeyName,
        selectedScopes,
      );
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
        <Skeleton height={48} />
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
              disabled={mutating}
              onClick={handleGenerateAccessToken}
            >
              {t["com.myoxus.integration.mcp-server.token.create"]()}
            </Button>
          )
        }
      >
        <Stack gap="xs">
          <Group gap="xs" wrap="wrap" data-myoxus-ui-role="mcp-scope-list">
            {displayedScopes.map((scope) => (
              <Badge key={scope} data-myoxus-ui-role="mcp-scope-badge">
                <MonoText>{scope}</MonoText>
              </Badge>
            ))}
          </Group>

          <SettingsSwitchRow
            label={t["com.myoxus.integration.mcp-server.scope.write.title"]()}
            description={t[
              "com.myoxus.integration.mcp-server.scope.write.desc"
            ]()}
            checked={writeDocs}
            disabled={hasMcpToken || mutating}
            onChange={setWriteDocs}
          />
          <SettingsSwitchRow
            label={`${t["com.myoxus.integration.calendar.name"]()}: ${t["com.myoxus.integration.mcp-server.scope.write.title"]()}`}
            description={<MonoText>{MCP_CALENDAR_WRITE_SCOPE}</MonoText>}
            checked={writeCalendar}
            disabled={hasMcpToken || mutating}
            onChange={setWriteCalendar}
          />
          <SettingsSwitchRow
            label={t[
              "com.myoxus.integration.mcp-server.scope.workspace-write.title"
            ]()}
            description={t[
              "com.myoxus.integration.mcp-server.scope.workspace-write.desc"
            ]()}
            checked={writeWorkspaces}
            disabled={hasMcpToken || mutating}
            onChange={setWriteWorkspaces}
          />

          {error ? (
            <ErrorMessage>
              {UserFriendlyError.fromAny(error).message}
            </ErrorMessage>
          ) : null}

          {displayedApiKey ? (
            <Group justify="space-between" align="center">
              <Stack gap="2xs">
                <MonoText>{displayedApiKey.name}</MonoText>
                <SettingsListItemMeta>
                  {(displayedApiKey.scopes ?? []).join(", ")}
                </SettingsListItemMeta>
              </Stack>
              <Button
                variant="secondary"
                size="compact"
                loading={mutating}
                disabled={mutating}
                onClick={handleGenerateAccessToken}
              >
                {t["com.myoxus.integration.mcp-server.token.create"]()}
              </Button>
            </Group>
          ) : null}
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
      >
        <Accordion multiple data-myoxus-ui-role="mcp-tool-list">
          {TOOL_CATALOG.map((tool) => (
            <AccordionItem key={tool.toolName} value={tool.toolName}>
              <AccordionControl>
                <MonoText>{tool.toolName}</MonoText>
              </AccordionControl>
              <AccordionPanel>
                <SettingsListItemMeta>
                  {lookupI18n(t, tool.descriptionKey)}
                </SettingsListItemMeta>
              </AccordionPanel>
            </AccordionItem>
          ))}
        </Accordion>
      </SettingsSection>
    </Stack>
  );
};
