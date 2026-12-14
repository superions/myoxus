// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useQuery } from "@myoxus/core/components/hooks/use-query";
import { getGitSyncRunsQuery } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { Loading } from "@myoxus/ui-facade";

import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Button,
  Group,
  MonoText,
  SettingsControlEmpty,
  SettingsListItemMeta,
  SettingsListItemTitle,
  SettingsNotice,
  Stack,
  SurfaceList,
  SurfaceListItem,
  SurfaceListItemMain,
} from "../../../primitives";
import {
  diagnosticKindLabel,
  diagnosticTone,
  formatDate,
  type GitSyncFileDiagnostic,
  type GitSyncRun,
  runStatusLabel,
  syncDirectionLabel,
} from "./types";

export function StatusBadge({ status }: { status: string }) {
  const t = useI18n();
  const tone =
    status === "Completed"
      ? "success"
      : status === "Failed"
        ? "error"
        : status === "Cancelled"
          ? "neutral"
          : "warning";
  return (
    <Badge tone={tone} data-myoxus-ui-role="git-sync-status-badge">
      {runStatusLabel(t, status)}
    </Badge>
  );
}

/**
 * Expandable list of scrubbed per-file diagnostics recorded on a sync run.
 */
export function RunFileDiagnostics({
  runId,
  diagnostics,
}: {
  runId: string;
  diagnostics: readonly GitSyncFileDiagnostic[];
}) {
  const t = useI18n();
  if (diagnostics.length === 0) return null;

  return (
    <Accordion keepMounted={false}>
      <AccordionItem value={`${runId}-diagnostics`}>
        <AccordionControl>
          {t["com.myoxus.integration.git-sync.diagnostics.title"]({
            count: String(diagnostics.length),
          })}
        </AccordionControl>
        <AccordionPanel>
          <Stack data-testid={`git-sync-run-diagnostics-${runId}`}>
            {diagnostics.map((diagnostic, index) => (
              <SettingsNotice
                key={`${diagnostic.repoPath}-${diagnostic.kind}-${index}`}
                tone={diagnosticTone(diagnostic.kind)}
              >
                <Stack>
                  <Group gap="xs" align="center" wrap="wrap">
                    <Badge tone={diagnosticTone(diagnostic.kind)}>
                      {diagnosticKindLabel(t, diagnostic.kind)}
                    </Badge>
                    <MonoText>{diagnostic.repoPath}</MonoText>
                  </Group>
                  {diagnostic.detectedMime ? (
                    <SettingsListItemMeta>
                      <MonoText>{diagnostic.detectedMime}</MonoText>
                    </SettingsListItemMeta>
                  ) : null}
                  <span>{diagnostic.message}</span>
                </Stack>
              </SettingsNotice>
            ))}
          </Stack>
        </AccordionPanel>
      </AccordionItem>
    </Accordion>
  );
}

/**
 * Shared doc/file/folder counter metadata for both the latest run overview and
 * the run history list.
 */
export function RunCountersMeta({
  run,
}: {
  run: Pick<
    GitSyncRun,
    | "docsCreated"
    | "docsUpdated"
    | "docsDeleted"
    | "conflictsFound"
    | "filesPulled"
    | "filesPushed"
    | "filesDeleted"
    | "filesDenied"
    | "filesWarned"
    | "foldersSynced"
    | "errorMessage"
  >;
}) {
  const t = useI18n();
  const hasFileOrFolderActivity =
    (run.filesPulled ?? 0) > 0 ||
    (run.filesPushed ?? 0) > 0 ||
    (run.filesDeleted ?? 0) > 0 ||
    (run.foldersSynced ?? 0) > 0;
  const hasFilePolicyIssues =
    (run.filesDenied ?? 0) > 0 || (run.filesWarned ?? 0) > 0;

  return (
    <Stack>
      <SettingsListItemMeta>
        +{run.docsCreated ?? 0} ~{run.docsUpdated ?? 0} -{run.docsDeleted ?? 0}
        {(run.conflictsFound ?? 0) > 0
          ? ` | ${run.conflictsFound} ${t["com.myoxus.integration.git-sync.conflicts-label"]()}`
          : ""}
        {run.errorMessage ? ` | ${run.errorMessage}` : ""}
      </SettingsListItemMeta>
      {hasFileOrFolderActivity ? (
        <SettingsListItemMeta>
          {t["com.myoxus.integration.git-sync.run.file-summary"]({
            pulled: String(run.filesPulled ?? 0),
            pushed: String(run.filesPushed ?? 0),
            deleted: String(run.filesDeleted ?? 0),
            folders: String(run.foldersSynced ?? 0),
          })}
        </SettingsListItemMeta>
      ) : null}
      {hasFilePolicyIssues ? (
        <Group gap="xs">
          <Badge tone={(run.filesDenied ?? 0) > 0 ? "error" : "warning"}>
            {t["com.myoxus.integration.git-sync.run.file-policy-counts"]({
              denied: String(run.filesDenied ?? 0),
              warned: String(run.filesWarned ?? 0),
            })}
          </Badge>
        </Group>
      ) : null}
    </Stack>
  );
}

/**
 * Displays the recent Git Sync runs for the active workspace, including file
 * and folder counters and expandable per-file diagnostics.
 */
export function RunHistory({ workspaceId }: { workspaceId: string }) {
  const t = useI18n();
  const { data, error, isLoading, mutate } = useQuery(
    {
      query: getGitSyncRunsQuery,
      variables: { workspaceId, take: 10 },
    },
    { suspense: false },
  );

  if (error) {
    return (
      <Stack>
        <SettingsNotice tone="error">
          {t["com.myoxus.error.unexpected-error.title"]()}
        </SettingsNotice>
        <Group justify="flex-start">
          <Button variant="secondary" onClick={() => void mutate()}>
            {t["Retry"]()}
          </Button>
        </Group>
      </Stack>
    );
  }

  if (isLoading && !data) {
    return <Loading />;
  }

  const runs: readonly GitSyncRun[] = data?.workspace?.gitSyncRuns ?? [];

  if (runs.length === 0) {
    return (
      <SettingsControlEmpty>
        {t["com.myoxus.integration.git-sync.no-runs"]()}
      </SettingsControlEmpty>
    );
  }

  return (
    <SurfaceList
      label={t["com.myoxus.integration.git-sync.section.history"]()}
      data-myoxus-ui-role="git-sync-run-list"
    >
      {runs.map((run) => (
        <SurfaceListItem
          key={run.id}
          component="div"
          data-myoxus-ui-role="git-sync-run-item"
        >
          <Stack>
            <Group justify="space-between" align="center">
              <SurfaceListItemMain compact>
                <SettingsListItemTitle>
                  {syncDirectionLabel(t, run.direction)} -{" "}
                  {formatDate(t.language, run.startedAt)}
                </SettingsListItemTitle>
                <RunCountersMeta run={run} />
              </SurfaceListItemMain>
              <StatusBadge status={run.status} />
            </Group>
            <RunFileDiagnostics
              runId={run.id}
              diagnostics={run.fileDiagnostics ?? []}
            />
          </Stack>
        </SurfaceListItem>
      ))}
    </SurfaceList>
  );
}
