// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  deleteGitSyncSshHostKeyMutation,
  disableGitSyncSshHostKeyMutation,
  getGitSyncSshHostKeysQuery,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  Button,
  notify,
  SettingsHeadingGroup,
  SettingsNotice,
  SettingsSectionDescription,
  SettingsSectionHeading,
  SettingsToolbar,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
} from "@myoxus/ui-facade";

import { useMutateQueryResource, useMutation } from "../../use-mutation";
import { useQuery } from "../../use-query";
import { formatAdminDateTime } from "../../utils/locale-format";

/**
 * Displays and manages server-pinned SSH known-host keys used by Git Sync
 * SSH transports.
 */
export function SshHostKeysSection() {
  const i18n = useI18n();
  const revalidate = useMutateQueryResource();
  const { data, isLoading, error } = useQuery({
    query: getGitSyncSshHostKeysQuery,
  });
  const { trigger: disableHostKey, isMutating: disabling } = useMutation({
    mutation: disableGitSyncSshHostKeyMutation,
  });
  const { trigger: deleteHostKey, isMutating: deleting } = useMutation({
    mutation: deleteGitSyncSshHostKeyMutation,
  });
  const keys = data?.gitSyncSshHostKeys ?? [];

  async function mutateHostKey(
    action: "disable" | "delete",
    key: { host: string; port: number; keyType: string },
  ) {
    try {
      const variables = {
        host: key.host,
        port: key.port,
        keyType: key.keyType,
      };
      if (action === "disable") {
        await disableHostKey(variables);
      } else {
        await deleteHostKey(variables);
      }
      await revalidate(getGitSyncSshHostKeysQuery);
      notify.success({
        title:
          action === "disable"
            ? i18n.t("admin.git-sync.ssh-host-keys.disable-success")
            : i18n.t("admin.git-sync.ssh-host-keys.delete-success"),
      });
    } catch (err) {
      notify.error({
        title: i18n.t("admin.git-sync.ssh-host-keys.action-failed", {
          message: err instanceof Error ? err.message : String(err),
        }),
      });
    }
  }

  return (
    <Stack component="section">
      <SettingsHeadingGroup>
        <SettingsSectionHeading level={3}>
          {i18n.t("admin.git-sync.ssh-host-keys.title")}
        </SettingsSectionHeading>
        <SettingsSectionDescription>
          {i18n.t("admin.git-sync.ssh-host-keys.description")}
        </SettingsSectionDescription>
      </SettingsHeadingGroup>
      {isLoading ? (
        <SettingsNotice tone="info">
          {i18n.t("admin.common.loading")}
        </SettingsNotice>
      ) : error ? (
        <SettingsNotice tone="error">
          {i18n.t("admin.git-sync.ssh-host-keys.load-failed")}
        </SettingsNotice>
      ) : keys.length === 0 ? (
        <SettingsNotice tone="info">
          {i18n.t("admin.git-sync.ssh-host-keys.empty")}
        </SettingsNotice>
      ) : (
        <TableScrollContainer>
          <Table aria-label={i18n.t("admin.git-sync.ssh-host-keys.table-aria")}>
            <TableHeader>
              <TableRow>
                <TableHead>
                  {i18n.t("admin.git-sync.ssh-host-keys.host")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.git-sync.ssh-host-keys.fingerprint")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.git-sync.ssh-host-keys.last-seen")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.git-sync.ssh-host-keys.source")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.git-sync.ssh-host-keys.status")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.git-sync.ssh-host-keys.actions")}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {keys.map((key) => (
                <TableRow key={`${key.host}:${key.port}:${key.keyType}`}>
                  <TableCell mono>{`${key.host}:${key.port}`}</TableCell>
                  <TableCell mono truncate>
                    {key.fingerprintSha256}
                  </TableCell>
                  <TableCell>
                    {formatAdminDateTime(i18n.language, key.lastSeenAt)}
                  </TableCell>
                  <TableCell>{key.source}</TableCell>
                  <TableCell>
                    <Badge tone={key.enabled ? "success" : "neutral"}>
                      {key.enabled
                        ? i18n.t("admin.git-sync.ssh-host-keys.enabled")
                        : i18n.t("admin.git-sync.ssh-host-keys.disabled")}
                    </Badge>
                  </TableCell>
                  <TableCell>
                    <SettingsToolbar justify="flex-start">
                      <Button
                        type="button"
                        variant="secondary"
                        disabled={!key.enabled || disabling || deleting}
                        onClick={() => mutateHostKey("disable", key)}
                      >
                        {i18n.t("admin.git-sync.ssh-host-keys.disable")}
                      </Button>
                      <Button
                        type="button"
                        variant="secondary"
                        disabled={disabling || deleting}
                        onClick={() => mutateHostKey("delete", key)}
                      >
                        {i18n.t("admin.git-sync.ssh-host-keys.delete")}
                      </Button>
                    </SettingsToolbar>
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
