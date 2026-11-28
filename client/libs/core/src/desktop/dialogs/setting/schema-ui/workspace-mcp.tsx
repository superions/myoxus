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

type ToolCapability = {
  readonly scope: string;
  readonly toolName: string;
  readonly descriptionKey: string;
};

const TOOL_CATALOG: readonly ToolCapability[] = [
  {
    scope: "read:docs",
    toolName: "doc_read",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.doc-read",
  },
  {
    scope: "read:docs",
    toolName: "doc_keyword_search",
    descriptionKey:
      "com.myoxus.integration.mcp-server.tools.doc-keyword-search",
  },
  {
    scope: "write:docs",
    toolName: "doc_write",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.doc-write",
  },
  {
    scope: "write:docs",
    toolName: "doc_patch",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.doc-patch",
  },
  {
    scope: "write:docs",
    toolName: "doc_metadata_write",
    descriptionKey:
      "com.myoxus.integration.mcp-server.tools.doc-metadata-write",
  },
  {
    scope: "write:docs",
    toolName: "folder_write",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.folder-write",
  },
  {
    scope: "write:docs",
    toolName: "folder_entry_write",
    descriptionKey:
      "com.myoxus.integration.mcp-server.tools.folder-entry-write",
  },
  {
    scope: "read:docs",
    toolName: "blob_read",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.blob-read",
  },
  {
    scope: "write:docs",
    toolName: "blob_write",
    descriptionKey: "com.myoxus.integration.mcp-server.tools.blob-write",
  },
  {
    scope: "read:calendar",
    toolName: "calendar_events_list",
    descriptionKey: "com.myoxus.integration.calendar.name",
  },
  {
    scope: "read:calendar",
    toolName: "calendar_events_overlaps",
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
  const [freshToken, setFreshToken] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [revokingId, setRevokingId] = useState<string | null>(null);

  useEffect(() => {
    accessTokenService.revalidate();
  }, [accessTokenService]);

  const selectedScopes = useMemo(
    () => [
      ...BASE_READ_SCOPES,
      ...(writeDocs ? ["write:docs"] : []),
      ...(writeCalendar ? ["write:calendar"] : []),
      ...(writeWorkspaces ? ["write:workspaces"] : []),
    ],
    [writeCalendar, writeDocs, writeWorkspaces],
  );

  const handleCreate = useAsyncCallback(async () => {
    if (creating) return;
    setCreating(true);
    try {
      const created = await accessTokenService.createMcpApiKey(
        `mcp:${workspace.id}`,
        selectedScopes,
      );
      setFreshToken(created.key ?? null);
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    } finally {
      setCreating(false);
    }
  }, [accessTokenService, creating, selectedScopes, workspace.id]);

  const handleRevoke = useAsyncCallback(
    async (id: string) => {
      setRevokingId(id);
      try {
        await accessTokenService.revokeMcpApiKey(id);
        setFreshToken(null);
      } catch (err) {
        notify.error({ title: UserFriendlyError.fromAny(err).message });
      } finally {
        setRevokingId(null);
      }
    },
    [accessTokenService],
  );

  const workspaceName = useLiveData(workspace.name$) ?? workspace.id;
  const mcpEndpoint = `${server.baseUrl.replace(/\/$/, "")}/api/workspaces/${workspace.id}/mcp`;
  const configJson = useMemo(
    () =>
      JSON.stringify(
        {
          mcpServers: {
            myoxus: {
              url: mcpEndpoint,
              headers: {
                Authorization: `Bearer ${freshToken ?? "<YOUR_MCP_API_KEY>"}`,
              },
            },
          },
        },
        null,
        2,
      ),
    [freshToken, mcpEndpoint],
  );

  const scopeBadges = [
    ...BASE_READ_SCOPES,
    "write:docs",
    "write:calendar",
    "write:workspaces",
  ];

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
          <Button variant="primary" loading={creating} onClick={handleCreate}>
            {t["com.myoxus.integration.mcp-server.token.create"]()}
          </Button>
        }
      >
        <Stack gap="xs">
          <Group gap="xs" wrap="wrap">
            {scopeBadges.map((scope) => (
              <Badge key={scope}>{scope}</Badge>
            ))}
          </Group>

          <SettingsSwitchRow
            label={t["com.myoxus.integration.mcp-server.scope.write.title"]()}
            description={t[
              "com.myoxus.integration.mcp-server.scope.write.desc"
            ]()}
            checked={writeDocs}
            onChange={setWriteDocs}
          />
          <SettingsSwitchRow
            label={`${t["com.myoxus.integration.calendar.name"]()}: ${t["com.myoxus.integration.mcp-server.scope.write.title"]()}`}
            description={t[
              "com.myoxus.integration.mcp-server.scope.write.desc"
            ]()}
            checked={writeCalendar}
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
            onChange={setWriteWorkspaces}
          />

          {error ? (
            <ErrorMessage>
              {UserFriendlyError.fromAny(error).message}
            </ErrorMessage>
          ) : null}

          {loading && !keys ? (
            <Skeleton height={36} />
          ) : !keys || keys.length === 0 ? (
            <SettingsControlEmpty>
              {t["com.myoxus.integration.mcp-server.config.empty"]()}
            </SettingsControlEmpty>
          ) : (
            <Stack gap="xs">
              {keys.map((item) => (
                <Group key={item.id} justify="space-between" align="center">
                  <Stack gap={2}>
                    <MonoText>{item.name}</MonoText>
                    <SettingsListItemMeta>
                      {(item.scopes ?? []).join(", ")}
                    </SettingsListItemMeta>
                  </Stack>
                  <Button
                    variant="error"
                    size="compact"
                    loading={revokingId === item.id}
                    onClick={() => handleRevoke(item.id)}
                  >
                    {t["Delete"]()}
                  </Button>
                </Group>
              ))}
            </Stack>
          )}
        </Stack>
      </SettingsSection>

      <SettingsSection
        title={t["com.myoxus.integration.mcp-server.config.title"]()}
        description={t["com.myoxus.integration.mcp-server.config.note"]({
          name: workspaceName,
        })}
        actions={
          <CopyButton value={configJson} timeout={2000}>
            {({ copied, copy }) => (
              <Button
                prefix={copied ? <DoneIcon /> : <CopyIcon />}
                disabled={!freshToken}
                title={
                  freshToken
                    ? undefined
                    : t[
                        "com.myoxus.integration.mcp-server.copy-json.disabled-hint"
                      ]()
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
        <TerminalPanel>{configJson}</TerminalPanel>
      </SettingsSection>

      <Accordion>
        <AccordionItem value="mcp-tools">
          <AccordionControl>
            {t["com.myoxus.integration.mcp-server.tools.title"]()}
          </AccordionControl>
          <AccordionPanel>
            <Stack gap="xs">
              {TOOL_CATALOG.map((tool) => (
                <Stack key={tool.toolName} gap={2}>
                  <MonoText>{tool.toolName}</MonoText>
                  <SettingsListItemMeta>
                    {lookupI18n(t, tool.descriptionKey)}
                  </SettingsListItemMeta>
                </Stack>
              ))}
            </Stack>
          </AccordionPanel>
        </AccordionItem>
      </Accordion>
    </Stack>
  );
};
