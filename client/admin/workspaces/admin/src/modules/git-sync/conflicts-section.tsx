// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type GetGitSyncConflictsQuery,
  type GetGitSyncFileConflictsQuery,
  GitSyncConflictResolution,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Button,
  Group,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsEmptyState,
  SettingsListItemMeta,
  SettingsSectionHeading,
  SettingsStatusText,
  SettingsToolbar,
  Stack,
  Textarea,
} from "@myoxus/ui-facade";

import { useState } from "react";

import {
  conflictTypeLabel,
  GIT_SYNC_SOURCE_FORMAT_LABELS,
} from "./git-sync-labels";

const CONTENT_PREVIEW_LIMIT = 240;

function formatContentPreview(content: string, expanded: boolean): string {
  if (expanded || content.length <= CONTENT_PREVIEW_LIMIT) {
    return content;
  }
  return `${content.slice(0, CONTENT_PREVIEW_LIMIT)}…`;
}

export type AdminGitSyncDocConflict = NonNullable<
  GetGitSyncConflictsQuery["workspace"]
>["gitSyncConflicts"][number];
export type AdminGitSyncFileConflict = NonNullable<
  GetGitSyncFileConflictsQuery["workspace"]
>["gitSyncFileConflicts"][number];

export function resolveLabel(
  i18n: ReturnType<typeof useI18n>,
  resolution: GitSyncConflictResolution,
) {
  const labels = {
    [GitSyncConflictResolution.MyoxusWins]:
      "admin.git-sync.activity.resolve.MyoxusWins",
    [GitSyncConflictResolution.GitWins]:
      "admin.git-sync.activity.resolve.GitWins",
    [GitSyncConflictResolution.Dismissed]:
      "admin.git-sync.activity.resolve.Dismissed",
    [GitSyncConflictResolution.ManualMerge]:
      "admin.git-sync.activity.resolve.ManualMerge",
  } as const;
  return i18n.t(labels[resolution]);
}

/**
 * Renders document, structural, and non-Markdown file conflicts strictly from
 * server-authoritative `allowedResolutions` without client capability guesses.
 */
export function ConflictsSection({
  docConflicts,
  fileConflicts,
  manualMergeByConflict,
  onManualMergeChange,
  disabled,
  onRequestResolution,
}: {
  docConflicts: readonly AdminGitSyncDocConflict[];
  fileConflicts: readonly AdminGitSyncFileConflict[];
  manualMergeByConflict: Record<string, string>;
  onManualMergeChange: (conflictId: string, value: string) => void;
  disabled: boolean;
  onRequestResolution: (
    conflictId: string,
    resolution: GitSyncConflictResolution,
    kind: "document" | "file",
    repoPath: string,
  ) => void;
}) {
  const i18n = useI18n();
  const [expandedById, setExpandedById] = useState<Record<string, boolean>>({});

  return (
    <>
      <Stack>
        <SettingsSectionHeading level={2}>
          {i18n.t("admin.git-sync.activity.doc-conflicts.title")}
        </SettingsSectionHeading>
        {docConflicts.length === 0 ? (
          <SettingsEmptyState
            title={i18n.t("admin.git-sync.activity.no-doc-conflicts")}
          />
        ) : (
          <Accordion
            multiple
            keepMounted={false}
            aria-label={i18n.t("admin.git-sync.activity.doc-conflicts.aria")}
          >
            {docConflicts.map((conflict) => {
              const allowed = conflict.allowedResolutions ?? [];
              const canManualMerge = allowed.includes(
                GitSyncConflictResolution.ManualMerge,
              );
              const hasStructuralPaths = Boolean(
                conflict.myoxusRepoPath ||
                conflict.gitRepoPath ||
                (conflict.baselineRepoPath &&
                  conflict.baselineRepoPath !== conflict.repoPath),
              );
              const hasContentSnippets = Boolean(
                conflict.myoxusContent || conflict.gitContent,
              );
              const isExpanded = Boolean(expandedById[conflict.id]);
              const hasLongContent =
                (conflict.myoxusContent?.length ?? 0) > CONTENT_PREVIEW_LIMIT ||
                (conflict.gitContent?.length ?? 0) > CONTENT_PREVIEW_LIMIT;
              return (
                <AccordionItem key={conflict.id} value={conflict.id}>
                  <AccordionControl>
                    <Group>
                      <SettingsStatusText mono>
                        {conflict.repoPath}
                      </SettingsStatusText>
                      {conflict.sourceFormat ? (
                        <Badge tone="neutral">
                          {i18n.t(
                            GIT_SYNC_SOURCE_FORMAT_LABELS[
                              conflict.sourceFormat
                            ],
                          )}
                        </Badge>
                      ) : null}
                      <Badge tone="warning">
                        {conflictTypeLabel(i18n, conflict.conflictType)}
                      </Badge>
                    </Group>
                  </AccordionControl>
                  <AccordionPanel>
                    <Stack>
                      {hasStructuralPaths || hasContentSnippets ? (
                        <SettingsDefinitionList>
                          {hasStructuralPaths ? (
                            <>
                              {conflict.myoxusRepoPath ? (
                                <SettingsDefinitionItem
                                  label={i18n.t(
                                    "com.myoxus.integration.git-sync.conflict.myoxus-path",
                                  )}
                                  mono
                                >
                                  {conflict.myoxusRepoPath}
                                </SettingsDefinitionItem>
                              ) : null}
                              {conflict.gitRepoPath ? (
                                <SettingsDefinitionItem
                                  label={i18n.t(
                                    "com.myoxus.integration.git-sync.conflict.git-path",
                                  )}
                                  mono
                                >
                                  {conflict.gitRepoPath}
                                </SettingsDefinitionItem>
                              ) : null}
                              {conflict.baselineRepoPath ? (
                                <SettingsDefinitionItem
                                  label={i18n.t(
                                    "com.myoxus.integration.git-sync.conflict.baseline-path",
                                  )}
                                  mono
                                >
                                  {conflict.baselineRepoPath}
                                </SettingsDefinitionItem>
                              ) : null}
                            </>
                          ) : null}
                          {conflict.myoxusContent ? (
                            <SettingsDefinitionItem
                              label={i18n.t(
                                "admin.git-sync.activity.myoxus-content",
                              )}
                              mono
                            >
                              {formatContentPreview(
                                conflict.myoxusContent,
                                isExpanded,
                              )}
                            </SettingsDefinitionItem>
                          ) : null}
                          {conflict.gitContent ? (
                            <SettingsDefinitionItem
                              label={i18n.t(
                                "admin.git-sync.activity.git-content",
                              )}
                              mono
                            >
                              {formatContentPreview(
                                conflict.gitContent,
                                isExpanded,
                              )}
                            </SettingsDefinitionItem>
                          ) : null}
                        </SettingsDefinitionList>
                      ) : null}
                      {hasLongContent ||
                      (canManualMerge && hasContentSnippets) ? (
                        <SettingsToolbar justify="flex-start">
                          {hasLongContent ? (
                            <Button
                              type="button"
                              variant="secondary"
                              data-testid={`admin-conflict-toggle-content-${conflict.id}`}
                              onClick={() =>
                                setExpandedById((previous) => ({
                                  ...previous,
                                  [conflict.id]: !previous[conflict.id],
                                }))
                              }
                            >
                              {i18n.t(
                                isExpanded
                                  ? "com.myoxus.integration.git-sync.conflict.hide-full-content"
                                  : "com.myoxus.integration.git-sync.conflict.show-full-content",
                              )}
                            </Button>
                          ) : null}
                          {canManualMerge && conflict.myoxusContent ? (
                            <Button
                              type="button"
                              variant="secondary"
                              disabled={disabled}
                              data-testid={`admin-conflict-copy-myoxus-${conflict.id}`}
                              onClick={() =>
                                onManualMergeChange(
                                  conflict.id,
                                  conflict.myoxusContent ?? "",
                                )
                              }
                            >
                              {i18n.t(
                                "com.myoxus.integration.git-sync.conflict.copy-myoxus-to-merge",
                              )}
                            </Button>
                          ) : null}
                          {canManualMerge && conflict.gitContent ? (
                            <Button
                              type="button"
                              variant="secondary"
                              disabled={disabled}
                              data-testid={`admin-conflict-copy-git-${conflict.id}`}
                              onClick={() =>
                                onManualMergeChange(
                                  conflict.id,
                                  conflict.gitContent ?? "",
                                )
                              }
                            >
                              {i18n.t(
                                "com.myoxus.integration.git-sync.conflict.copy-git-to-merge",
                              )}
                            </Button>
                          ) : null}
                        </SettingsToolbar>
                      ) : null}
                      {canManualMerge ? (
                        <Textarea
                          label={i18n.t(
                            "admin.git-sync.activity.manual-merge.label",
                          )}
                          placeholder={i18n.t(
                            "admin.git-sync.activity.manual-merge.placeholder",
                          )}
                          minRows={3}
                          mono
                          disabled={disabled}
                          value={manualMergeByConflict[conflict.id] ?? ""}
                          onChange={(value) =>
                            onManualMergeChange(conflict.id, value)
                          }
                        />
                      ) : null}
                      <SettingsToolbar justify="flex-start">
                        {allowed.map((resolution) => {
                          const isManual =
                            resolution ===
                            GitSyncConflictResolution.ManualMerge;
                          return (
                            <Button
                              key={resolution}
                              type="button"
                              variant={isManual ? "primary" : "ghost"}
                              disabled={
                                disabled ||
                                (isManual &&
                                  !manualMergeByConflict[conflict.id]?.trim())
                              }
                              onClick={() =>
                                onRequestResolution(
                                  conflict.id,
                                  resolution,
                                  "document",
                                  conflict.repoPath,
                                )
                              }
                            >
                              {resolveLabel(i18n, resolution)}
                            </Button>
                          );
                        })}
                      </SettingsToolbar>
                    </Stack>
                  </AccordionPanel>
                </AccordionItem>
              );
            })}
          </Accordion>
        )}
      </Stack>

      <Stack>
        <SettingsSectionHeading level={2}>
          {i18n.t("admin.git-sync.activity.file-conflicts.title")}
        </SettingsSectionHeading>
        {fileConflicts.length === 0 ? (
          <SettingsEmptyState
            title={i18n.t("admin.git-sync.activity.no-file-conflicts")}
          />
        ) : (
          <Accordion
            multiple
            keepMounted={false}
            aria-label={i18n.t("admin.git-sync.activity.file-conflicts.aria")}
          >
            {fileConflicts.map((conflict) => {
              const allowed = conflict.allowedResolutions ?? [];
              return (
                <AccordionItem key={conflict.id} value={conflict.id}>
                  <AccordionControl>
                    <Group>
                      <SettingsStatusText mono>
                        {conflict.repoPath}
                      </SettingsStatusText>
                      <Badge tone="warning">
                        {conflictTypeLabel(i18n, conflict.conflictType)}
                      </Badge>
                    </Group>
                  </AccordionControl>
                  <AccordionPanel>
                    <Stack>
                      <SettingsListItemMeta>
                        {i18n.t(
                          "admin.git-sync.activity.file-conflict-hashes",
                          {
                            git: conflict.gitHash ?? "—",
                            myoxus: conflict.myoxusHash ?? "—",
                          },
                        )}
                      </SettingsListItemMeta>
                      <SettingsToolbar justify="flex-start">
                        {allowed.map((resolution) => (
                          <Button
                            key={resolution}
                            type="button"
                            variant="ghost"
                            disabled={disabled}
                            onClick={() =>
                              onRequestResolution(
                                conflict.id,
                                resolution,
                                "file",
                                conflict.repoPath,
                              )
                            }
                          >
                            {resolveLabel(i18n, resolution)}
                          </Button>
                        ))}
                      </SettingsToolbar>
                    </Stack>
                  </AccordionPanel>
                </AccordionItem>
              );
            })}
          </Accordion>
        )}
      </Stack>
    </>
  );
}
