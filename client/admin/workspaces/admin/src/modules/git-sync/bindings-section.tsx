// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  GetGitSyncBindingsQuery,
  GetGitSyncFileBindingsQuery,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Badge,
  SettingsEmptyState,
  SettingsSectionHeading,
  SettingsStatusText,
  SettingsToolbar,
  Stack,
  StatusDot,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
} from "@myoxus/ui-facade";

import {
  formatFileSize,
  GIT_SYNC_SOURCE_FORMAT_LABELS,
} from "./git-sync-labels";

export type AdminGitSyncDocBinding = NonNullable<
  GetGitSyncBindingsQuery["workspace"]
>["gitSyncBindings"][number];
export type AdminGitSyncFileBinding = NonNullable<
  GetGitSyncFileBindingsQuery["workspace"]
>["gitSyncFileBindings"][number];

/**
 * Displays document bindings (with source format badges) and tracked file
 * binding rows (path, MIME type, size, tombstoned badge) for the selected
 * workspace.
 */
export function BindingsSection({
  docBindings,
  fileBindings,
}: {
  docBindings: readonly AdminGitSyncDocBinding[];
  fileBindings: readonly AdminGitSyncFileBinding[];
}) {
  const i18n = useI18n();

  return (
    <Stack>
      <SettingsSectionHeading level={2}>
        {i18n.t("admin.git-sync.activity.bindings.title")}
      </SettingsSectionHeading>
      <SettingsToolbar justify="space-between">
        <SettingsStatusText>
          {i18n.t("admin.git-sync.activity.bindings.summary", {
            docs: String(docBindings.length),
            files: String(fileBindings.length),
          })}
        </SettingsStatusText>
        <StatusDot
          tone="info"
          label={i18n.t("admin.git-sync.activity.bindings.includes-tombstones")}
        />
      </SettingsToolbar>

      {docBindings.length > 0 ? (
        <TableScrollContainer>
          <Table aria-label={i18n.t("admin.git-sync.activity.doc-bindings")}>
            <TableHeader>
              <TableRow>
                <TableHead>{i18n.t("admin.storage.dir.path")}</TableHead>
                <TableHead>
                  {i18n.t("com.myoxus.database.export.format")}
                </TableHead>
                <TableHead>
                  {i18n.t(
                    "com.myoxus.integration.git-sync.conflict.baseline-path",
                  )}
                </TableHead>
                <TableHead>{i18n.t("admin.common.status")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {docBindings.map((binding) => (
                <TableRow key={binding.id}>
                  <TableCell mono>{binding.repoPath}</TableCell>
                  <TableCell>
                    <Badge tone="neutral">
                      {binding.sourceFormat
                        ? i18n.t(
                            GIT_SYNC_SOURCE_FORMAT_LABELS[binding.sourceFormat],
                          )
                        : i18n.t(
                            "com.myoxus.integration.git-sync.source-format.markdown",
                          )}
                    </Badge>
                  </TableCell>
                  <TableCell mono>
                    {binding.baselineRepoPath ?? i18n.t("admin.common.none")}
                  </TableCell>
                  <TableCell>
                    <Badge tone={binding.tombstone ? "warning" : "success"}>
                      {binding.tombstone
                        ? i18n.t(
                            "com.myoxus.integration.git-sync.bindings.tombstoned",
                          )
                        : i18n.t("admin.common.active")}
                    </Badge>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableScrollContainer>
      ) : null}

      <SettingsSectionHeading level={3}>
        {i18n.t("com.myoxus.integration.git-sync.bindings.files")}
      </SettingsSectionHeading>
      {fileBindings.length === 0 ? (
        <SettingsEmptyState
          title={i18n.t(
            "com.myoxus.integration.git-sync.bindings.no-file-bindings",
          )}
        />
      ) : (
        <TableScrollContainer>
          <Table aria-label={i18n.t("admin.git-sync.activity.file-bindings")}>
            <TableHeader>
              <TableRow>
                <TableHead>{i18n.t("admin.storage.dir.path")}</TableHead>
                <TableHead>
                  {i18n.t("com.myoxus.integration.git-sync.bindings.mime-type")}
                </TableHead>
                <TableHead>{i18n.t("admin.storage.dir.size")}</TableHead>
                <TableHead>{i18n.t("admin.common.status")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {fileBindings.map((binding) => (
                <TableRow
                  key={binding.id}
                  data-testid={`admin-file-binding-${binding.id}`}
                >
                  <TableCell mono>{binding.repoPath}</TableCell>
                  <TableCell mono>{binding.mimeType}</TableCell>
                  <TableCell>
                    {formatFileSize(binding.fileSize, i18n.language)}
                  </TableCell>
                  <TableCell>
                    <Badge tone={binding.tombstoned ? "warning" : "success"}>
                      {binding.tombstoned
                        ? i18n.t(
                            "com.myoxus.integration.git-sync.bindings.tombstoned",
                          )
                        : i18n.t("admin.common.active")}
                    </Badge>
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
