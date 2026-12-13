// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useQuery } from "@myoxus/core/components/hooks/use-query";
import {
  getGitSyncBindingsQuery,
  getGitSyncFileBindingsQuery,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { Loading } from "@myoxus/ui-facade";

import {
  Badge,
  Button,
  Group,
  MonoText,
  SettingsControlEmpty,
  SettingsListItemMeta,
  SettingsNotice,
  SettingsStatusText,
  Stack,
  SurfaceList,
  SurfaceListItem,
} from "../../../primitives";
import {
  formatFileSize,
  type GitSyncBinding,
  type GitSyncFileBinding,
  sourceFormatLabel,
} from "./types";

/**
 * Displays active document bindings (with source format badges) alongside
 * tracked non-Markdown file bindings for the active workspace.
 */
export function BindingPanel({ workspaceId }: { workspaceId: string }) {
  const t = useI18n();
  const {
    data: docData,
    error: docError,
    isLoading: loadingDoc,
    mutate: mutateDocBindings,
  } = useQuery(
    {
      query: getGitSyncBindingsQuery,
      variables: { workspaceId },
    },
    { suspense: false },
  );
  const {
    data: fileData,
    error: fileError,
    isLoading: loadingFile,
    mutate: mutateFileBindings,
  } = useQuery(
    {
      query: getGitSyncFileBindingsQuery,
      variables: { workspaceId, includeTombstoned: true },
    },
    { suspense: false },
  );

  if (docError || fileError) {
    return (
      <Stack>
        <SettingsNotice tone="error">
          {t["com.myoxus.error.unexpected-error.title"]()}
        </SettingsNotice>
        <Group justify="flex-start">
          <Button
            variant="secondary"
            onClick={() => {
              void mutateDocBindings();
              void mutateFileBindings();
            }}
          >
            {t["Retry"]()}
          </Button>
        </Group>
      </Stack>
    );
  }

  if ((loadingDoc && !docData) || (loadingFile && !fileData)) {
    return <Loading />;
  }

  const bindings: readonly GitSyncBinding[] =
    docData?.workspace?.gitSyncBindings ?? [];
  const fileBindings: readonly GitSyncFileBinding[] =
    fileData?.workspace?.gitSyncFileBindings ?? [];
  const activeDocBindings = bindings.filter((binding) => !binding.tombstone);

  return (
    <Stack>
      {activeDocBindings.length === 0 ? (
        <SettingsControlEmpty>
          {t["com.myoxus.integration.git-sync.no-bindings"]()}
        </SettingsControlEmpty>
      ) : (
        <SurfaceList
          label={t["com.myoxus.integration.git-sync.section.bindings"]()}
          data-myoxus-ui-role="git-sync-binding-list"
        >
          {activeDocBindings.map((binding) => (
            <SurfaceListItem
              key={binding.id}
              component="div"
              density="compact"
              data-myoxus-ui-role="git-sync-binding-item"
            >
              <Group justify="space-between" align="center">
                <Group gap="xs" align="center">
                  <MonoText>{binding.repoPath}</MonoText>
                  <Badge tone="neutral">
                    {sourceFormatLabel(t, binding.sourceFormat)}
                  </Badge>
                </Group>
                <SettingsListItemMeta>
                  <MonoText>{binding.docId}</MonoText>
                </SettingsListItemMeta>
              </Group>
            </SurfaceListItem>
          ))}
        </SurfaceList>
      )}

      <SettingsStatusText>
        {t["com.myoxus.integration.git-sync.bindings.files"]()}
      </SettingsStatusText>
      {fileBindings.length === 0 ? (
        <SettingsControlEmpty>
          {t["com.myoxus.integration.git-sync.bindings.no-file-bindings"]()}
        </SettingsControlEmpty>
      ) : (
        <SurfaceList
          label={t["com.myoxus.integration.git-sync.bindings.files"]()}
          data-myoxus-ui-role="git-sync-file-binding-list"
        >
          {fileBindings.map((binding) => (
            <SurfaceListItem
              key={binding.id}
              component="div"
              density="compact"
              data-myoxus-ui-role="git-sync-file-binding-item"
            >
              <Group justify="space-between" align="center">
                <Group gap="xs" align="center">
                  <MonoText>{binding.repoPath}</MonoText>
                  <Badge tone="neutral">{binding.mimeType}</Badge>
                  {binding.tombstoned ? (
                    <Badge tone="warning">
                      {t[
                        "com.myoxus.integration.git-sync.bindings.tombstoned"
                      ]()}
                    </Badge>
                  ) : null}
                </Group>
                <SettingsListItemMeta>
                  {formatFileSize(binding.fileSize)}
                </SettingsListItemMeta>
              </Group>
            </SurfaceListItem>
          ))}
        </SurfaceList>
      )}
    </Stack>
  );
}
