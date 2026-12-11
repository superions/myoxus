/**
 * Templates -- Jobs tab.
 *
 * Displays template import and reconcile job history fetched from the
 * templateRegistryJobs GraphQL query.
 */
import { useI18n } from "@myoxus/i18n";
import { RefreshCwIcon } from "@myoxus/icons/react";
import {
  Button,
  Group,
  MonoText,
  SettingsDetailHeader,
  SettingsEmptyState,
  SettingsNotice,
  SettingsSkeleton,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
} from "@myoxus/ui-facade";
import { useCallback } from "react";

import { formatAdminDateTime } from "../../utils/locale-format";
import { useTemplateJobsQuery, useTemplateRegistryRevalidate } from "./api";
import {
  type TemplateJobKind,
  TemplateJobKindBadge,
  type TemplateJobState,
  TemplateJobStateBadge,
} from "./badges";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function formatDate(
  language: string | undefined,
  iso: string | null | undefined,
): string {
  return formatAdminDateTime(language, iso, "—");
}

// ---------------------------------------------------------------------------
// Content (Suspense boundary)
// ---------------------------------------------------------------------------

function JobsContent() {
  const i18n = useI18n();
  const { jobs, error, isLoading, mutate } = useTemplateJobsQuery({
    skip: 0,
    take: 50,
  });
  const { revalidateJobs } = useTemplateRegistryRevalidate();

  const handleRefresh = useCallback(() => {
    void revalidateJobs();
  }, [revalidateJobs]);

  return (
    <Stack>
      <Group justify="flex-end">
        <Button
          type="button"
          variant="plain"
          prefix={<RefreshCwIcon />}
          onClick={handleRefresh}
        >
          {i18n.t("admin.templates.jobs.refresh")}
        </Button>
      </Group>
      {error ? (
        <SettingsNotice
          tone="error"
          title={i18n.t("com.myoxus.settings.common.load-error")}
        >
          {error.message}
          <Group>
            <Button
              type="button"
              variant="secondary"
              onClick={() => void mutate?.(undefined, { throwOnError: false })}
            >
              {i18n.t("admin.error.retry")}
            </Button>
          </Group>
        </SettingsNotice>
      ) : isLoading && jobs.length === 0 ? (
        <SettingsSkeleton />
      ) : jobs.length === 0 ? (
        <SettingsEmptyState
          title={i18n.t("admin.templates.jobs.empty")}
          description={i18n.t("admin.templates.jobs.empty-hint")}
        />
      ) : (
        <TableScrollContainer>
          <Table
            aria-label={i18n.t("admin.templates.jobs.title")}
            data-testid="templates-jobs-table"
          >
            <TableHeader>
              <TableRow>
                <TableHead>{i18n.t("admin.templates.jobs.col.type")}</TableHead>
                <TableHead>
                  {i18n.t("admin.templates.jobs.col.state")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.templates.jobs.col.template")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.templates.jobs.col.workspace")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.templates.jobs.col.started")}
                </TableHead>
                <TableHead>
                  {i18n.t("admin.templates.jobs.col.finished")}
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {jobs.map((job: any) => (
                <TableRow key={job.id}>
                  <TableCell>
                    <TemplateJobKindBadge
                      kind={job.jobType as TemplateJobKind}
                    />
                  </TableCell>
                  <TableCell>
                    <TemplateJobStateBadge
                      state={job.state as TemplateJobState}
                    />
                  </TableCell>
                  <TableCell>
                    {job.templateId ? (
                      <MonoText>{job.templateId}</MonoText>
                    ) : (
                      "—"
                    )}
                  </TableCell>
                  <TableCell>
                    {job.workspaceId ? (
                      <MonoText>{job.workspaceId}</MonoText>
                    ) : (
                      "—"
                    )}
                  </TableCell>
                  <TableCell>
                    {formatDate(i18n.language, job.startedAt)}
                  </TableCell>
                  <TableCell>
                    {formatDate(i18n.language, job.finishedAt)}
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

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export function JobsTab() {
  const i18n = useI18n();
  return (
    <Stack component="section">
      <SettingsDetailHeader
        title={i18n.t("admin.templates.jobs.title")}
        description={i18n.t("admin.templates.jobs.description")}
        headingLevel={2}
      />
      <JobsContent />
    </Stack>
  );
}
