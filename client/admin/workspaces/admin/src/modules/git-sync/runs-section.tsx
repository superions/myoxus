// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { GetGitSyncRunsQuery } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { CopyIcon } from "@myoxus/icons/react";
import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Group,
  IconButton,
  MonoText,
  notify,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsEmptyState,
  SettingsListItemMeta,
  SettingsNotice,
  SettingsSectionHeading,
  SettingsStatusText,
  Stack,
} from "@myoxus/ui-facade";

import { formatAdminDateTime } from "../../utils/locale-format";
import {
  diagnosticTone,
  GIT_SYNC_DIAGNOSTIC_KIND_LABELS,
  GIT_SYNC_DIRECTION_LABELS,
  GIT_SYNC_RUN_SOURCE_LABELS,
} from "./git-sync-labels";

export type AdminGitSyncRun = NonNullable<
  GetGitSyncRunsQuery["workspace"]
>["gitSyncRuns"][number];

function formatLabel(value: string): string {
  return value
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/_/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase());
}

function statusTone(
  status?: string | null,
): "success" | "warning" | "error" | "neutral" {
  const normalized = status?.toLowerCase();
  if (normalized === "completed" || normalized === "success") return "success";
  if (normalized === "failed" || normalized === "error") return "error";
  if (normalized === "running" || normalized === "pending") return "warning";
  return "neutral";
}

/**
 * Displays recent Git Sync execution records with doc, file, and folder
 * counters plus expandable scrubbed per-file diagnostics.
 */
export function RunsSection({ runs }: { runs: readonly AdminGitSyncRun[] }) {
  const i18n = useI18n();

  async function copyRunValue(value: string) {
    try {
      if (!navigator.clipboard) throw new Error("Clipboard API unavailable");
      await navigator.clipboard.writeText(value);
      notify.success({
        title: i18n.t("admin.actions.copy"),
      });
    } catch {
      notify.error({
        title: i18n.t("admin.git-sync.activity.copy-failed"),
      });
    }
  }

  function runValue(label: string, value?: string | null) {
    return (
      <SettingsDefinitionItem label={label} mono={Boolean(value)}>
        {value ?? i18n.t("admin.common.none")}
        {value ? (
          <IconButton
            type="button"
            size="small"
            icon={<CopyIcon aria-hidden="true" />}
            tooltip={`${i18n.t("admin.actions.copy")}: ${label}`}
            onClick={() => void copyRunValue(value)}
          />
        ) : null}
      </SettingsDefinitionItem>
    );
  }

  return (
    <Stack>
      <SettingsSectionHeading level={2}>
        {i18n.t("admin.git-sync.activity.runs.title")}
      </SettingsSectionHeading>
      {runs.length === 0 ? (
        <SettingsEmptyState title={i18n.t("admin.git-sync.activity.no-runs")} />
      ) : (
        <Stack aria-label={i18n.t("admin.git-sync.activity.runs.aria")}>
          {runs.map((run) => {
            const diagnostics = run.fileDiagnostics ?? [];
            const hasFileCounters =
              (run.filesPulled ?? 0) > 0 ||
              (run.filesPushed ?? 0) > 0 ||
              (run.filesDeleted ?? 0) > 0 ||
              (run.foldersSynced ?? 0) > 0;
            const hasPolicyCounts =
              (run.filesDenied ?? 0) > 0 || (run.filesWarned ?? 0) > 0;

            return (
              <Stack key={run.id}>
                <Group justify="space-between">
                  <Group>
                    <Badge tone={statusTone(run.status)}>
                      {formatLabel(run.status)}
                    </Badge>
                    <SettingsStatusText>
                      {i18n.t(GIT_SYNC_DIRECTION_LABELS[run.direction])} ·{" "}
                      {i18n.t(GIT_SYNC_RUN_SOURCE_LABELS[run.triggerSource])}
                    </SettingsStatusText>
                    {hasPolicyCounts ? (
                      <Badge
                        tone={(run.filesDenied ?? 0) > 0 ? "error" : "warning"}
                      >
                        {i18n.t(
                          "com.myoxus.integration.git-sync.run.file-policy-counts",
                          {
                            denied: String(run.filesDenied ?? 0),
                            warned: String(run.filesWarned ?? 0),
                          },
                        )}
                      </Badge>
                    ) : null}
                  </Group>
                  <SettingsListItemMeta>
                    {i18n.t("admin.git-sync.activity.started")}{" "}
                    {formatAdminDateTime(i18n.language, run.startedAt)}
                  </SettingsListItemMeta>
                  {run.scheduledFor ? (
                    <SettingsListItemMeta>
                      {i18n.t("com.myoxus.integration.git-sync.scheduled-for", {
                        date: formatAdminDateTime(
                          i18n.language,
                          run.scheduledFor,
                        ),
                      })}
                    </SettingsListItemMeta>
                  ) : null}
                </Group>

                {run.reconciliationRequired ? (
                  <SettingsNotice
                    tone="warning"
                    title={i18n.t(
                      "admin.git-sync.activity.reconciliation.title",
                    )}
                  >
                    {i18n.t(
                      "admin.git-sync.activity.reconciliation.description",
                    )}{" "}
                    {run.reconciliationReason}
                  </SettingsNotice>
                ) : null}

                <Accordion keepMounted={false}>
                  <AccordionItem value={run.id}>
                    <AccordionControl>
                      {i18n.t("com.myoxus.common.technical-details")}
                    </AccordionControl>
                    <AccordionPanel>
                      <Stack>
                        <SettingsDefinitionList>
                          <SettingsDefinitionItem
                            label={i18n.t(
                              "admin.git-sync.activity.materialized-actions",
                            )}
                          >
                            {i18n.t(
                              "admin.git-sync.activity.run-docs-summary",
                              {
                                created: String(run.docsCreated),
                                updated: String(run.docsUpdated),
                                deleted: String(run.docsDeleted),
                                conflicts: String(run.conflictsFound),
                              },
                            )}
                          </SettingsDefinitionItem>
                          {hasFileCounters ? (
                            <SettingsDefinitionItem
                              label={i18n.t(
                                "com.myoxus.integration.git-sync.bindings.files",
                              )}
                            >
                              {i18n.t(
                                "com.myoxus.integration.git-sync.run.file-summary",
                                {
                                  pulled: String(run.filesPulled ?? 0),
                                  pushed: String(run.filesPushed ?? 0),
                                  deleted: String(run.filesDeleted ?? 0),
                                  folders: String(run.foldersSynced ?? 0),
                                },
                              )}
                            </SettingsDefinitionItem>
                          ) : null}
                          <SettingsDefinitionItem
                            label={i18n.t(
                              "admin.git-sync.activity.error-class",
                            )}
                          >
                            {run.errorClass
                              ? formatLabel(run.errorClass)
                              : i18n.t("admin.common.none")}
                          </SettingsDefinitionItem>
                          {runValue(
                            i18n.t("admin.git-sync.activity.job-id"),
                            run.jobId,
                          )}
                          {runValue(
                            i18n.t("admin.git-sync.activity.commit-before"),
                            run.commitBefore,
                          )}
                          {runValue(
                            i18n.t("admin.git-sync.activity.commit-after"),
                            run.commitAfter,
                          )}
                          {runValue(
                            i18n.t(
                              "admin.git-sync.activity.observed-remote-oid",
                            ),
                            run.observedRemoteOid,
                          )}
                        </SettingsDefinitionList>
                        {diagnostics.length > 0 ? (
                          <Stack
                            data-testid={`admin-run-diagnostics-${run.id}`}
                          >
                            <SettingsStatusText>
                              {i18n.t(
                                "com.myoxus.integration.git-sync.diagnostics.title",
                                { count: String(diagnostics.length) },
                              )}
                            </SettingsStatusText>
                            {diagnostics.map((diagnostic, index) => (
                              <SettingsNotice
                                key={`${diagnostic.repoPath}-${diagnostic.kind}-${index}`}
                                tone={diagnosticTone(diagnostic.kind)}
                              >
                                <Stack>
                                  <Group gap="xs" align="center" wrap="wrap">
                                    <Badge
                                      tone={diagnosticTone(diagnostic.kind)}
                                    >
                                      {i18n.t(
                                        GIT_SYNC_DIAGNOSTIC_KIND_LABELS[
                                          diagnostic.kind
                                        ],
                                      )}
                                    </Badge>
                                    <MonoText>{diagnostic.repoPath}</MonoText>
                                  </Group>
                                  {diagnostic.detectedMime ? (
                                    <SettingsListItemMeta>
                                      <MonoText>
                                        {diagnostic.detectedMime}
                                      </MonoText>
                                    </SettingsListItemMeta>
                                  ) : null}
                                  <span>{diagnostic.message}</span>
                                </Stack>
                              </SettingsNotice>
                            ))}
                          </Stack>
                        ) : null}
                      </Stack>
                    </AccordionPanel>
                  </AccordionItem>
                </Accordion>
              </Stack>
            );
          })}
        </Stack>
      )}
    </Stack>
  );
}
