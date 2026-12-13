// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useAsyncCallback } from "@myoxus/core/components/hooks/myoxus-async-hooks";
import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import { UserFriendlyError } from "@myoxus/error";
import {
  getGitSyncConflictsQuery,
  getGitSyncFileConflictsQuery,
  GitSyncConflictResolution,
  resolveGitSyncConflictMutation,
  resolveGitSyncFileConflictMutation,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { Loading } from "@myoxus/ui-facade";
import { useState } from "react";

import {
  Badge,
  Button,
  Group,
  MonoText,
  MyoxusTextarea,
  notify,
  SettingsControlEmpty,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsListItemMeta,
  SettingsNotice,
  SettingsStatusText,
  Stack,
  SurfaceList,
  SurfaceListItem,
} from "../../../primitives";
import {
  type GitSyncConflict,
  type GitSyncFileConflict,
  resolutionLabel,
  sourceFormatLabel,
} from "./types";

/**
 * Unified document, structural, and binary file conflict panel.
 *
 * Resolution actions are rendered strictly from server-authoritative
 * `allowedResolutions` without client-side capability duplication.
 */
export function ConflictPanel({
  workspaceId,
  onResolved,
}: {
  workspaceId: string;
  onResolved?: () => Promise<unknown>;
}) {
  const t = useI18n();
  const {
    data: docData,
    error: docError,
    isLoading: loadingDoc,
    mutate: mutateDocConflicts,
  } = useQuery(
    {
      query: getGitSyncConflictsQuery,
      variables: { workspaceId },
    },
    { suspense: false },
  );
  const {
    data: fileData,
    error: fileError,
    isLoading: loadingFile,
    mutate: mutateFileConflicts,
  } = useQuery(
    {
      query: getGitSyncFileConflictsQuery,
      variables: { workspaceId, resolved: false },
    },
    { suspense: false },
  );

  const { trigger: resolveDocConflict, isMutating: resolvingDoc } = useMutation(
    {
      mutation: resolveGitSyncConflictMutation,
    },
  );
  const { trigger: resolveFileConflict, isMutating: resolvingFile } =
    useMutation({
      mutation: resolveGitSyncFileConflictMutation,
    });

  const [manualMergeById, setManualMergeById] = useState<
    Record<string, string>
  >({});

  const docConflicts: readonly GitSyncConflict[] =
    docData?.workspace?.gitSyncConflicts ?? [];
  const fileConflicts: readonly GitSyncFileConflict[] =
    fileData?.workspace?.gitSyncFileConflicts ?? [];
  const busy = resolvingDoc || resolvingFile;

  const handleResolveDoc = useAsyncCallback(
    async (conflictId: string, resolution: GitSyncConflictResolution) => {
      const mergedContent =
        resolution === GitSyncConflictResolution.ManualMerge
          ? manualMergeById[conflictId]
          : undefined;
      if (
        resolution === GitSyncConflictResolution.ManualMerge &&
        !mergedContent?.trim()
      ) {
        notify.error({
          title:
            t[
              "com.myoxus.integration.git-sync.conflict.manual-merge-required"
            ](),
        });
        return;
      }
      try {
        await resolveDocConflict({
          input: {
            conflictId,
            resolution,
            ...(mergedContent !== undefined ? { mergedContent } : {}),
          },
        });
        setManualMergeById((previous) => {
          const next = { ...previous };
          delete next[conflictId];
          return next;
        });
        notify.success({
          title: t["com.myoxus.integration.git-sync.conflict-resolved"](),
        });
        await Promise.all([mutateDocConflicts(), onResolved?.()]);
      } catch (err) {
        notify.error({
          error: UserFriendlyError.fromAny(err),
        });
      }
    },
    [manualMergeById, mutateDocConflicts, onResolved, resolveDocConflict, t],
  );

  const handleResolveFile = useAsyncCallback(
    async (conflictId: string, resolution: GitSyncConflictResolution) => {
      try {
        await resolveFileConflict({
          input: { conflictId, resolution },
        });
        notify.success({
          title: t["com.myoxus.integration.git-sync.conflict-resolved"](),
        });
        await Promise.all([mutateFileConflicts(), onResolved?.()]);
      } catch (err) {
        notify.error({
          error: UserFriendlyError.fromAny(err),
        });
      }
    },
    [mutateFileConflicts, onResolved, resolveFileConflict, t],
  );

  const queryError = docError ?? fileError;
  if (queryError) {
    return (
      <Stack>
        <SettingsNotice tone="error">
          {t["com.myoxus.error.unexpected-error.title"]()}
        </SettingsNotice>
        <Group justify="flex-start">
          <Button
            variant="secondary"
            onClick={() => {
              void mutateDocConflicts();
              void mutateFileConflicts();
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

  if (docConflicts.length === 0 && fileConflicts.length === 0) {
    return (
      <SettingsControlEmpty>
        {t["com.myoxus.integration.git-sync.no-conflicts"]()}
      </SettingsControlEmpty>
    );
  }

  return (
    <Stack>
      {docConflicts.length > 0 ? (
        <SurfaceList
          label={t[
            "com.myoxus.integration.git-sync.conflict.doc-conflicts-title"
          ]()}
          data-myoxus-ui-role="git-sync-conflict-list"
        >
          {docConflicts.map((conflict) => {
            const allowed = conflict.allowedResolutions ?? [];
            const canManualMerge = allowed.includes(
              GitSyncConflictResolution.ManualMerge,
            );
            const showBaselinePath = Boolean(
              conflict.baselineRepoPath &&
              conflict.baselineRepoPath !== conflict.repoPath,
            );
            const hasStructuralPaths = Boolean(
              conflict.myoxusRepoPath ||
              conflict.gitRepoPath ||
              showBaselinePath,
            );
            const hasContentSnippets = Boolean(
              conflict.myoxusContent || conflict.gitContent,
            );
            return (
              <SurfaceListItem
                key={conflict.id}
                component="div"
                data-myoxus-ui-role="git-sync-conflict-item"
              >
                <Stack>
                  <Group justify="space-between" align="center">
                    <Stack>
                      <Group gap="xs" align="center">
                        <MonoText>{conflict.repoPath}</MonoText>
                        <Badge tone="neutral">
                          {sourceFormatLabel(t, conflict.sourceFormat)}
                        </Badge>
                        <Badge tone="warning">{conflict.conflictType}</Badge>
                      </Group>
                    </Stack>
                  </Group>
                  {hasStructuralPaths || hasContentSnippets ? (
                    <SettingsDefinitionList>
                      {conflict.myoxusRepoPath ? (
                        <SettingsDefinitionItem
                          label={t[
                            "com.myoxus.integration.git-sync.conflict.myoxus-path"
                          ]()}
                          mono
                        >
                          {conflict.myoxusRepoPath}
                        </SettingsDefinitionItem>
                      ) : null}
                      {conflict.gitRepoPath ? (
                        <SettingsDefinitionItem
                          label={t[
                            "com.myoxus.integration.git-sync.conflict.git-path"
                          ]()}
                          mono
                        >
                          {conflict.gitRepoPath}
                        </SettingsDefinitionItem>
                      ) : null}
                      {showBaselinePath ? (
                        <SettingsDefinitionItem
                          label={t[
                            "com.myoxus.integration.git-sync.conflict.baseline-path"
                          ]()}
                          mono
                        >
                          {conflict.baselineRepoPath}
                        </SettingsDefinitionItem>
                      ) : null}
                      {conflict.myoxusContent ? (
                        <SettingsDefinitionItem
                          label={t[
                            "com.myoxus.integration.git-sync.conflict.myoxus-content"
                          ]()}
                          mono
                        >
                          {conflict.myoxusContent.slice(0, 240)}
                        </SettingsDefinitionItem>
                      ) : null}
                      {conflict.gitContent ? (
                        <SettingsDefinitionItem
                          label={t[
                            "com.myoxus.integration.git-sync.conflict.git-content"
                          ]()}
                          mono
                        >
                          {conflict.gitContent.slice(0, 240)}
                        </SettingsDefinitionItem>
                      ) : null}
                    </SettingsDefinitionList>
                  ) : null}
                  {canManualMerge ? (
                    <MyoxusTextarea
                      aria-label={t[
                        "com.myoxus.integration.git-sync.conflict.manual-merge-label"
                      ]()}
                      placeholder={t[
                        "com.myoxus.integration.git-sync.conflict.manual-merge-placeholder"
                      ]()}
                      value={manualMergeById[conflict.id] ?? ""}
                      onChange={(value) =>
                        setManualMergeById((previous) => ({
                          ...previous,
                          [conflict.id]: value,
                        }))
                      }
                    />
                  ) : null}
                  <Group data-myoxus-ui-role="git-sync-conflict-actions">
                    {allowed.map((resolution) => (
                      <Button
                        key={resolution}
                        variant={
                          resolution === GitSyncConflictResolution.ManualMerge
                            ? "primary"
                            : "secondary"
                        }
                        disabled={
                          busy ||
                          (resolution ===
                            GitSyncConflictResolution.ManualMerge &&
                            !manualMergeById[conflict.id]?.trim())
                        }
                        onClick={() =>
                          void handleResolveDoc(conflict.id, resolution)
                        }
                      >
                        {resolutionLabel(t, resolution)}
                      </Button>
                    ))}
                  </Group>
                </Stack>
              </SurfaceListItem>
            );
          })}
        </SurfaceList>
      ) : null}

      {fileConflicts.length > 0 ? (
        <Stack>
          <SettingsStatusText>
            {t[
              "com.myoxus.integration.git-sync.conflict.file-conflicts-title"
            ]()}
          </SettingsStatusText>
          <SurfaceList
            label={t[
              "com.myoxus.integration.git-sync.conflict.file-conflicts-title"
            ]()}
            data-myoxus-ui-role="git-sync-file-conflict-list"
          >
            {fileConflicts.map((conflict) => {
              const allowed = conflict.allowedResolutions ?? [];
              return (
                <SurfaceListItem
                  key={conflict.id}
                  component="div"
                  data-myoxus-ui-role="git-sync-file-conflict-item"
                >
                  <Stack>
                    <Group gap="xs" align="center">
                      <MonoText>{conflict.repoPath}</MonoText>
                      <Badge tone="warning">{conflict.conflictType}</Badge>
                    </Group>
                    <SettingsListItemMeta>
                      {t[
                        "com.myoxus.integration.git-sync.conflict.file-conflict-hashes"
                      ]({
                        git: conflict.gitHash ?? "--",
                        myoxus: conflict.myoxusHash ?? "--",
                      })}
                    </SettingsListItemMeta>
                    <Group data-myoxus-ui-role="git-sync-file-conflict-actions">
                      {allowed.map((resolution) => (
                        <Button
                          key={resolution}
                          variant="secondary"
                          disabled={busy}
                          onClick={() =>
                            void handleResolveFile(conflict.id, resolution)
                          }
                        >
                          {resolutionLabel(t, resolution)}
                        </Button>
                      ))}
                    </Group>
                  </Stack>
                </SurfaceListItem>
              );
            })}
          </SurfaceList>
        </Stack>
      ) : null}
    </Stack>
  );
}
