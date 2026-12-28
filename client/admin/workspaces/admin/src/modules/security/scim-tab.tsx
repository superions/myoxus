// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Admin Security SCIM 2.0 (RFC 7643/7644) provisioning management tab.
 *
 * Composes Mantine strictly through `@myoxus/ui-facade`:
 * - toggles `auth.scim.enabled` via `adminUpdateConfig`
 * - displays the derived `/scim/v2` endpoint URL with one-click copy
 * - manages hashed, rotatable bearer tokens (plaintext shown strictly once in
 *   a modal after creation/rotation and cleared immediately on close; readback
 *   shows only the non-secret prefix per `LRN-20261023-SERVICE-CREDENTIALS`).
 */
import { UserFriendlyError } from "@myoxus/error";
import {
  adminConfigValuesQuery,
  adminCreateScimTokenMutation,
  adminRevokeScimTokenMutation,
  adminRotateScimTokenMutation,
  type AdminScimTokensQuery,
  adminScimTokensQuery,
  adminUpdateConfigMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  CheckIcon,
  CopyIcon,
  PlusIcon,
  RefreshCwIcon,
  Trash2Icon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  ErrorMessage,
  Group,
  Input,
  Modal,
  MyoxusText,
  notify,
  Paper,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsHeadingGroup,
  SettingsNotice,
  SettingsSection,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsSwitchRow,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
  Text,
} from "@myoxus/ui-facade";
import { useCallback, useMemo, useState } from "react";
import { mutate } from "swr";

import { AdminConfirmModal } from "../../components/shared/admin-confirm-modal";
import { useMutation } from "../../use-mutation";
import { ADMIN_GRAPHQL_CACHE_NAMESPACE, useQuery } from "../../use-query";
import { useRevalidateServerConfig } from "../common";
import type { AppConfig } from "../settings/config";
import { getByPath } from "../settings/utils";

type ScimTokenItem = AdminScimTokensQuery["admin"]["scimTokens"][number];

export interface ScimSettingsTabProps {
  appConfig: AppConfig;
}

function formatScimTimestamp(
  language: string,
  raw: string | null | undefined,
  fallback: string,
): string {
  if (!raw) return fallback;
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return raw;
  return new Intl.DateTimeFormat(language || undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

export function ScimSettingsTab({ appConfig }: ScimSettingsTabProps) {
  const i18n = useI18n();
  const revalidateServerConfig = useRevalidateServerConfig();

  const serverOrigin =
    (getByPath(appConfig, "server.origin") as string | undefined)?.trim() ||
    (typeof window !== "undefined" ? window.location.origin : "");
  const scimBaseUrl = useMemo(
    () => `${serverOrigin.replace(/\/+$/, "")}/scim/v2`,
    [serverOrigin],
  );
  const scimEnabled = Boolean(getByPath(appConfig, "auth.scim.enabled"));

  const {
    data: tokensData,
    error: tokensError,
    isLoading: tokensLoading,
    mutate: revalidateTokens,
  } = useQuery({ query: adminScimTokensQuery });

  const { trigger: updateConfig, isMutating: togglingEnabled } = useMutation({
    mutation: adminUpdateConfigMutation,
  });
  const { trigger: createToken, isMutating: creatingToken } = useMutation({
    mutation: adminCreateScimTokenMutation,
  });
  const { trigger: rotateToken, isMutating: rotatingToken } = useMutation({
    mutation: adminRotateScimTokenMutation,
  });
  const { trigger: revokeToken, isMutating: revokingToken } = useMutation({
    mutation: adminRevokeScimTokenMutation,
  });

  const [copiedField, setCopiedField] = useState<string | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [labelDraft, setLabelDraft] = useState("");
  const [revealedSecret, setRevealedSecret] = useState<{
    label: string;
    plaintextToken: string;
  } | null>(null);
  const [rotateTarget, setRotateTarget] = useState<ScimTokenItem | null>(null);
  const [revokeTarget, setRevokeTarget] = useState<ScimTokenItem | null>(null);

  const tokens = tokensData?.admin.scimTokens ?? [];

  const handleCopy = useCallback(
    async (field: string, value: string) => {
      try {
        await navigator.clipboard?.writeText(value);
        setCopiedField(field);
        notify.success({ title: i18n.t("admin.actions.copied") });
        setTimeout(() => {
          setCopiedField((prev) => (prev === field ? null : prev));
        }, 2000);
      } catch (err) {
        notify.error({ title: UserFriendlyError.fromAny(err).message });
      }
    },
    [i18n],
  );

  const handleToggleEnabled = useCallback(
    async (next: boolean) => {
      try {
        await updateConfig({
          updates: [{ module: "auth", key: "scim.enabled", value: next }],
        });
        await mutate(
          (key) =>
            Array.isArray(key) &&
            key[0] === ADMIN_GRAPHQL_CACHE_NAMESPACE &&
            key[1] === adminConfigValuesQuery.id,
        );
        await revalidateServerConfig();
        notify.success({
          title: i18n.t(
            next
              ? "admin.security.scim.enabled-toast"
              : "admin.security.scim.disabled-toast",
          ),
        });
      } catch (err) {
        notify.error({ title: UserFriendlyError.fromAny(err).message });
      }
    },
    [i18n, revalidateServerConfig, updateConfig],
  );

  const handleCreateToken = useCallback(async () => {
    const label = labelDraft.trim();
    if (!label || creatingToken) return;
    try {
      const res = await createToken({ label });
      setCreateOpen(false);
      setLabelDraft("");
      setRevealedSecret({
        label: res.admin.createScimToken.token.label,
        plaintextToken: res.admin.createScimToken.plaintextToken,
      });
      await revalidateTokens();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    }
  }, [createToken, creatingToken, labelDraft, revalidateTokens]);

  const handleConfirmRotate = useCallback(async () => {
    if (!rotateTarget || rotatingToken) return;
    try {
      const res = await rotateToken({ id: rotateTarget.id });
      setRotateTarget(null);
      setRevealedSecret({
        label: res.admin.rotateScimToken.token.label,
        plaintextToken: res.admin.rotateScimToken.plaintextToken,
      });
      await revalidateTokens();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    }
  }, [revalidateTokens, rotateTarget, rotateToken, rotatingToken]);

  const handleConfirmRevoke = useCallback(async () => {
    if (!revokeTarget || revokingToken) return;
    try {
      await revokeToken({ id: revokeTarget.id });
      setRevokeTarget(null);
      notify.success({
        title: i18n.t("admin.security.scim.token-revoked-toast"),
      });
      await revalidateTokens();
    } catch (err) {
      notify.error({ title: UserFriendlyError.fromAny(err).message });
    }
  }, [i18n, revalidateTokens, revokeTarget, revokeToken, revokingToken]);

  return (
    <Stack gap="lg" data-testid="admin-scim-tab">
      {/* 1. Enablement & Endpoint Overview */}
      <SettingsSection>
        <SettingsHeadingGroup>
          <SettingsSectionHeading>
            {i18n.t("admin.security.scim.title")}
          </SettingsSectionHeading>
          <SettingsSectionDescription>
            {i18n.t("admin.security.scim.description")}
          </SettingsSectionDescription>
        </SettingsHeadingGroup>

        <SettingsSwitchRow
          rowTestId="scim-enabled-switch-row"
          label={
            <Group gap="xs">
              <span>{i18n.t("admin.security.scim.enable-label")}</span>
              <Badge
                tone={scimEnabled ? "success" : "neutral"}
                data-testid="scim-status-badge"
              >
                {i18n.t(
                  scimEnabled ? "admin.common.active" : "admin.common.disabled",
                )}
              </Badge>
            </Group>
          }
          description={i18n.t("admin.security.scim.enable-description")}
          checked={scimEnabled}
          disabled={togglingEnabled}
          separated
          aria-label={i18n.t("admin.security.scim.enable-label")}
          onChange={(checked) => void handleToggleEnabled(checked)}
        />

        <SettingsDefinitionList>
          <SettingsDefinitionItem
            label={i18n.t("admin.security.scim.endpoint-label")}
            mono
          >
            <Group gap="xs" wrap="nowrap">
              <Text size="sm" data-testid="scim-endpoint-url">
                {scimBaseUrl}
              </Text>
              <Button
                size="compact"
                variant="plain"
                data-testid="scim-copy-endpoint-button"
                prefix={
                  copiedField === "endpoint" ? (
                    <CheckIcon aria-hidden="true" />
                  ) : (
                    <CopyIcon aria-hidden="true" />
                  )
                }
                onClick={() => void handleCopy("endpoint", scimBaseUrl)}
              >
                {i18n.t(
                  copiedField === "endpoint"
                    ? "admin.actions.copied"
                    : "admin.actions.copy",
                )}
              </Button>
            </Group>
          </SettingsDefinitionItem>
        </SettingsDefinitionList>

        <SettingsNotice tone="info">
          {i18n.t("admin.security.scim.security-notice")}
        </SettingsNotice>
      </SettingsSection>

      {/* 2. Bearer Tokens Table */}
      <SettingsSection>
        <SettingsHeadingGroup>
          <Group justify="space-between" align="flex-start" wrap="wrap">
            <Stack gap="0.25rem">
              <SettingsSectionHeading>
                {i18n.t("admin.security.scim.tokens-title")}
              </SettingsSectionHeading>
              <SettingsSectionDescription>
                {i18n.t("admin.security.scim.tokens-description")}
              </SettingsSectionDescription>
            </Stack>
            <Button
              variant="primary"
              prefix={<PlusIcon aria-hidden="true" />}
              data-testid="scim-generate-token-button"
              onClick={() => {
                setLabelDraft("");
                setCreateOpen(true);
              }}
            >
              {i18n.t("admin.security.scim.generate-token")}
            </Button>
          </Group>
        </SettingsHeadingGroup>

        {tokensError ? (
          <ErrorMessage>
            {UserFriendlyError.fromAny(tokensError).message}
          </ErrorMessage>
        ) : null}

        {tokens.length === 0 && !tokensLoading ? (
          <SettingsNotice tone="info" data-testid="scim-tokens-empty">
            {i18n.t("admin.security.scim.tokens-empty")}
          </SettingsNotice>
        ) : (
          <TableScrollContainer minWidth="40rem">
            <Table data-testid="scim-tokens-table">
              <TableHeader>
                <TableRow>
                  <TableHead>
                    {i18n.t("admin.security.scim.col.label")}
                  </TableHead>
                  <TableHead>
                    {i18n.t("admin.security.scim.col.prefix")}
                  </TableHead>
                  <TableHead>
                    {i18n.t("admin.security.scim.col.status")}
                  </TableHead>
                  <TableHead>
                    {i18n.t("admin.security.scim.col.created")}
                  </TableHead>
                  <TableHead>
                    {i18n.t("admin.security.scim.col.last-used")}
                  </TableHead>
                  <TableHead>
                    {i18n.t("admin.security.scim.col.actions")}
                  </TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {tokens.map((token) => (
                  <TableRow
                    key={token.id}
                    data-testid={`scim-token-row-${token.id}`}
                  >
                    <TableCell>
                      <MyoxusText typographySlot="body-small">
                        {token.label}
                      </MyoxusText>
                    </TableCell>
                    <TableCell>
                      <MyoxusText typographySlot="mono">
                        {`${token.tokenPrefix}••••••••`}
                      </MyoxusText>
                    </TableCell>
                    <TableCell>
                      <Badge
                        tone={token.active ? "success" : "neutral"}
                        data-testid={`scim-token-status-${token.id}`}
                      >
                        {i18n.t(
                          token.active
                            ? "admin.common.active"
                            : "admin.security.scim.status-revoked",
                        )}
                      </Badge>
                    </TableCell>
                    <TableCell>
                      <MyoxusText typographySlot="caption" tone="secondary">
                        {formatScimTimestamp(
                          i18n.language,
                          token.createdAt,
                          "—",
                        )}
                      </MyoxusText>
                    </TableCell>
                    <TableCell>
                      <MyoxusText typographySlot="caption" tone="secondary">
                        {formatScimTimestamp(
                          i18n.language,
                          token.lastUsedAt,
                          i18n.t("admin.security.scim.never-used"),
                        )}
                      </MyoxusText>
                    </TableCell>
                    <TableCell>
                      <Group gap="xs" wrap="nowrap">
                        <Button
                          size="compact"
                          variant="secondary"
                          disabled={!token.active}
                          prefix={<RefreshCwIcon aria-hidden="true" />}
                          data-testid={`scim-rotate-token-${token.id}`}
                          onClick={() => setRotateTarget(token)}
                        >
                          {i18n.t("admin.security.scim.action-rotate")}
                        </Button>
                        <Button
                          size="compact"
                          variant="error"
                          disabled={!token.active}
                          prefix={<Trash2Icon aria-hidden="true" />}
                          data-testid={`scim-revoke-token-${token.id}`}
                          onClick={() => setRevokeTarget(token)}
                        >
                          {i18n.t("admin.security.scim.action-revoke")}
                        </Button>
                      </Group>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </TableScrollContainer>
        )}
      </SettingsSection>

      {/* Modal: Generate new SCIM token */}
      <Modal
        open={createOpen}
        onOpenChange={setCreateOpen}
        title={i18n.t("admin.security.scim.create-modal-title")}
        width="28.75rem"
      >
        <Stack gap="md" data-testid="scim-create-token-modal">
          <MyoxusText typographySlot="body-small" tone="secondary">
            {i18n.t("admin.security.scim.create-modal-description")}
          </MyoxusText>
          <Input
            value={labelDraft}
            placeholder={i18n.t("admin.security.scim.label-placeholder")}
            maxLength={120}
            data-testid="scim-token-label-input"
            onChange={setLabelDraft}
            onEnter={() => void handleCreateToken()}
          />
          <Group justify="flex-end" gap="xs">
            <Button variant="secondary" onClick={() => setCreateOpen(false)}>
              {i18n.t("admin.common.cancel")}
            </Button>
            <Button
              variant="primary"
              loading={creatingToken}
              disabled={!labelDraft.trim() || creatingToken}
              data-testid="scim-create-token-confirm"
              onClick={() => void handleCreateToken()}
            >
              {i18n.t("admin.security.scim.generate-token")}
            </Button>
          </Group>
        </Stack>
      </Modal>

      {/* Modal: One-time plaintext token reveal (cleared immediately on close) */}
      <Modal
        open={Boolean(revealedSecret)}
        onOpenChange={(next) => {
          if (!next) setRevealedSecret(null);
        }}
        title={i18n.t("admin.security.scim.secret-modal-title")}
        width="32.5rem"
      >
        {revealedSecret ? (
          <Stack gap="md" data-testid="scim-secret-reveal-modal">
            <SettingsNotice tone="warning">
              {i18n.t("admin.security.scim.secret-once-warning")}
            </SettingsNotice>
            <Paper withBorder p="sm" radius="md">
              <Group justify="space-between" align="center" gap="xs">
                <MyoxusText
                  typographySlot="mono"
                  data-testid="scim-plaintext-token"
                >
                  {revealedSecret.plaintextToken}
                </MyoxusText>
                <Button
                  size="compact"
                  variant="secondary"
                  data-testid="scim-copy-secret-button"
                  prefix={
                    copiedField === "secret" ? (
                      <CheckIcon aria-hidden="true" />
                    ) : (
                      <CopyIcon aria-hidden="true" />
                    )
                  }
                  onClick={() =>
                    void handleCopy("secret", revealedSecret.plaintextToken)
                  }
                >
                  {i18n.t(
                    copiedField === "secret"
                      ? "admin.actions.copied"
                      : "admin.actions.copy",
                  )}
                </Button>
              </Group>
            </Paper>
            <Group justify="flex-end">
              <Button
                variant="primary"
                data-testid="scim-secret-done-button"
                onClick={() => setRevealedSecret(null)}
              >
                {i18n.t("admin.security.scim.secret-done")}
              </Button>
            </Group>
          </Stack>
        ) : null}
      </Modal>

      {/* Confirm modal: Rotate token */}
      <AdminConfirmModal
        open={Boolean(rotateTarget)}
        title={i18n.t("admin.security.scim.rotate-confirm-title")}
        confirmText={i18n.t("admin.security.scim.action-rotate")}
        confirmButtonOptions={{
          variant: "primary",
          loading: rotatingToken,
          disabled: rotatingToken,
          "data-testid": "scim-rotate-confirm-button",
        }}
        onConfirm={() => void handleConfirmRotate()}
        onCancel={() => setRotateTarget(null)}
      >
        <MyoxusText typographySlot="body-small" tone="secondary">
          {rotateTarget
            ? i18n.t("admin.security.scim.rotate-confirm-body", {
                label: rotateTarget.label,
              })
            : ""}
        </MyoxusText>
      </AdminConfirmModal>

      {/* Confirm modal: Revoke token */}
      <AdminConfirmModal
        open={Boolean(revokeTarget)}
        title={i18n.t("admin.security.scim.revoke-confirm-title")}
        confirmText={i18n.t("admin.security.scim.action-revoke")}
        confirmButtonOptions={{
          variant: "error",
          loading: revokingToken,
          disabled: revokingToken,
          "data-testid": "scim-revoke-confirm-button",
        }}
        onConfirm={() => void handleConfirmRevoke()}
        onCancel={() => setRevokeTarget(null)}
      >
        <MyoxusText typographySlot="body-small" tone="secondary">
          {revokeTarget
            ? i18n.t("admin.security.scim.revoke-confirm-body", {
                label: revokeTarget.label,
              })
            : ""}
        </MyoxusText>
      </AdminConfirmModal>
    </Stack>
  );
}
