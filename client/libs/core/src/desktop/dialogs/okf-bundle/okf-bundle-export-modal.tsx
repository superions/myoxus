// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  DialogComponentProps,
  WORKSPACE_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs";
import { ExportDownloadError } from "@myoxus/core/modules/file-export/deliver-file";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ExportIcon, FolderIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useEffect, useMemo, useState } from "react";

import {
  buildFolderSelectOptions,
  downloadOkfBundleExport,
  fetchOkfBundleExportPreview,
  OKF_BUNDLE_ROOT_VALUE,
  OkfBundleExportPreviewError,
  type OkfBundleExportPreview,
} from "./okf-bundle-client";
import {
  formatReadableByteSize,
  OkfBundleFindingsAccordion,
  OkfBundleMetricStrip,
  OkfBundleValidationBadge,
} from "./okf-bundle-summary";

const EMPTY_FOLDERS: Array<{
  id: string;
  parentId: string | null;
  type: string;
  data: string;
}> = [];

type ExportPreviewErrorState = {
  status?: number;
  detail?: string;
};

function resolveLocalizedExportStatusMessage(
  t: ReturnType<typeof useI18n>,
  status: number | undefined,
): string | null {
  switch (status) {
    case 401:
    case 403:
      return t["com.myoxus.okf-bundle.export.error.forbidden"]();
    case 404:
      return t["com.myoxus.okf-bundle.export.error.not-found"]();
    case 409:
      return t["com.myoxus.okf-bundle.export.error.missing-content"]();
    case 413:
      return t["com.myoxus.okf-bundle.export.error.too-large"]();
    case 429:
      return t["com.myoxus.okf-bundle.export.error.busy"]();
    default:
      return null;
  }
}

/**
 * Lazy-loaded OKF v0.3 bundle export modal backed by
 * `POST /api/workspaces/{id}/export/okf-bundle/preview` and `/export/okf-bundle`.
 *
 * Uses `UI.Modal`'s native `description` slot, aborts superseded preview reads
 * on option/scope changes (with a 250ms debounce for the optional SPDX license),
 * translates bare server status codes into localized error notices, and gates
 * archive download on a settled, validation-error-free preview.
 */
export function OkfBundleExportModal({
  folderId: initialFolderId,
  allowScopeSelection = false,
  returnFocusRef,
  close,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["okf-bundle-export"]>) {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const organizeService = useService(OrganizeService);
  const folderRows =
    useLiveData(organizeService.folderTree.allFolderRows$) ?? EMPTY_FOLDERS;

  const [open, setOpen] = useState(true);
  const [scopeValue, setScopeValue] = useState<string>(
    initialFolderId || OKF_BUNDLE_ROOT_VALUE,
  );
  const [includeLog, setIncludeLog] = useState(true);
  const [includeLifecycleFallback, setIncludeLifecycleFallback] =
    useState(true);
  const [license, setLicense] = useState("");
  const [debouncedLicense, setDebouncedLicense] = useState("");
  const [preview, setPreview] = useState<OkfBundleExportPreview | null>(null);
  const [previewLoading, setPreviewLoading] = useState(true);
  const [previewError, setPreviewError] =
    useState<ExportPreviewErrorState | null>(null);
  const [reloadToken, setReloadToken] = useState(0);
  const [exporting, setExporting] = useState(false);

  const folderOptions = useMemo(
    () =>
      buildFolderSelectOptions(
        folderRows,
        t["com.myoxus.okf-bundle.export.scope-workspace"](),
      ),
    [folderRows, t],
  );

  const selectedFolderId =
    scopeValue === OKF_BUNDLE_ROOT_VALUE ? null : scopeValue;
  const selectedScopeLabel =
    folderOptions.find((item) => item.value === scopeValue)?.label ??
    preview?.scopeTitle ??
    (selectedFolderId || t["com.myoxus.okf-bundle.export.scope-workspace"]());
  const isLicensePending = license.trim() !== debouncedLicense;

  useEffect(() => {
    const timer = window.setTimeout(() => {
      setDebouncedLicense(license.trim());
    }, 250);
    return () => window.clearTimeout(timer);
  }, [license]);

  useEffect(() => {
    if (!server) {
      setPreview(null);
      setPreviewLoading(false);
      setPreviewError({});
      return;
    }
    const controller = new AbortController();
    setPreviewLoading(true);
    setPreviewError(null);
    void fetchOkfBundleExportPreview(
      { fetch: server.fetch },
      workspace.id,
      {
        folderId: selectedFolderId,
        includeLog,
        includeLifecycleFallback,
        license: debouncedLicense || null,
      },
      controller.signal,
    )
      .then((result) => {
        if (controller.signal.aborted) return;
        setPreview(result);
        setPreviewLoading(false);
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return;
        setPreview(null);
        setPreviewLoading(false);
        if (error instanceof OkfBundleExportPreviewError) {
          setPreviewError({ status: error.status, detail: error.detail });
          return;
        }
        const detail = error instanceof Error ? error.message.trim() : "";
        setPreviewError({ detail: detail || undefined });
      });
    return () => controller.abort();
  }, [
    debouncedLicense,
    includeLifecycleFallback,
    includeLog,
    reloadToken,
    selectedFolderId,
    server,
    workspace.id,
  ]);

  const handleExport = async () => {
    if (!server || exporting) return;
    setExporting(true);
    try {
      const outcome = await downloadOkfBundleExport(
        { fetch: server.fetch },
        workspace.id,
        {
          folderId: selectedFolderId,
          includeLog,
          includeLifecycleFallback,
          license: license.trim() || null,
        },
        preview?.filename || `${workspace.name$.value || workspace.id}.okf.zip`,
      );
      if (outcome !== "cancelled") {
        UI.notify.success({ title: t["Export success"]() });
        setOpen(false);
      }
    } catch (error) {
      const statusMessage =
        error instanceof ExportDownloadError
          ? resolveLocalizedExportStatusMessage(t, error.status)
          : null;
      const rawMessage =
        error instanceof Error && !(error instanceof ExportDownloadError)
          ? error.message.trim()
          : "";
      UI.notify.error({
        title: t["Export failed"](),
        message:
          statusMessage || rawMessage || t["com.myoxus.export.error.message"](),
      });
    } finally {
      setExporting(false);
    }
  };

  const hasValidationErrors = (preview?.validation.errorCount ?? 0) > 0;
  const findingCount = preview?.validation.findings.length ?? 0;
  const previewErrorDescription = previewError
    ? previewError.detail ||
      resolveLocalizedExportStatusMessage(t, previewError.status) ||
      t["com.myoxus.export.error.message"]()
    : null;

  return (
    <UI.Modal
      open={open}
      width="lg"
      scrollable
      persistent={exporting}
      withoutCloseButton={exporting}
      returnFocusRef={returnFocusRef}
      title={t["com.myoxus.okf-bundle.export.title"]()}
      description={t["com.myoxus.okf-bundle.export.description"]()}
      onOpenChange={(next) => {
        if (!next && !exporting) setOpen(false);
      }}
      onEscape={(event) => {
        event.stopPropagation();
        if (!exporting) setOpen(false);
      }}
      onExitTransitionEnd={() => close()}
      contentOptions={{
        "aria-label": t["com.myoxus.okf-bundle.export.title"](),
        ["data-testid" as string]: open ? "okf-bundle-export-modal" : undefined,
      }}
    >
      <UI.Stack gap="md">
        {allowScopeSelection ? (
          <UI.FormSelect
            data-testid="okf-export-scope-select"
            label={t["com.myoxus.okf-bundle.export.scope-label"]()}
            data={folderOptions}
            value={scopeValue}
            allowDeselect={false}
            searchable
            disabled={exporting}
            onChange={(next) => setScopeValue(next || OKF_BUNDLE_ROOT_VALUE)}
          />
        ) : (
          <UI.Card withBorder padding="sm">
            <UI.Group
              align="center"
              gap="sm"
              justify="space-between"
              wrap="nowrap"
            >
              <UI.Group align="center" gap="sm" miw={0} wrap="nowrap">
                <UI.ThemeIcon
                  aria-hidden="true"
                  color="myoxus"
                  radius="md"
                  size="md"
                  variant="light"
                >
                  <FolderIcon aria-hidden="true" />
                </UI.ThemeIcon>
                <UI.Stack gap="2xs" miw={0}>
                  <UI.MyoxusText typographySlot="caption" tone="secondary">
                    {t["com.myoxus.okf-bundle.export.scope-label"]()}
                  </UI.MyoxusText>
                  <UI.MyoxusText
                    data-testid="okf-export-scope-badge"
                    truncate
                    typographySlot="nav"
                  >
                    {selectedScopeLabel}
                  </UI.MyoxusText>
                </UI.Stack>
              </UI.Group>
              <UI.Badge tone="neutral">
                {t["com.myoxus.workspace-import.format.okf-bundle"]()}
              </UI.Badge>
            </UI.Group>
          </UI.Card>
        )}

        <UI.Card withBorder padding="none">
          <UI.SettingsSwitchRow
            testId="okf-export-include-log"
            label={t["com.myoxus.okf-bundle.export.include-log"]()}
            checked={includeLog}
            disabled={exporting}
            separated={includeLog}
            onChange={setIncludeLog}
          />
          {includeLog ? (
            <UI.SettingsSwitchRow
              testId="okf-export-include-lifecycle-fallback"
              label={t[
                "com.myoxus.okf-bundle.export.include-lifecycle-fallback"
              ]()}
              checked={includeLifecycleFallback}
              disabled={exporting}
              onChange={setIncludeLifecycleFallback}
            />
          ) : null}
        </UI.Card>

        <UI.MyoxusTextInput
          data-testid="okf-export-license-input"
          label={t["com.myoxus.okf-bundle.export.license-label"]()}
          placeholder={t["com.myoxus.okf-bundle.export.license-placeholder"]()}
          value={license}
          disabled={exporting}
          onChange={setLicense}
        />

        {previewLoading ? (
          <UI.Card withBorder padding="md" data-testid="okf-export-loading">
            <UI.Stack gap="sm">
              <UI.Group
                align="center"
                gap="sm"
                justify="space-between"
                wrap="nowrap"
              >
                <UI.MyoxusTitle order={5} typographySlot="nav">
                  {t["com.myoxus.editCollection.rules.preview"]()}
                </UI.MyoxusTitle>
                <UI.Group align="center" gap="xs" wrap="nowrap">
                  <UI.Loading />
                  <UI.MyoxusText typographySlot="caption" tone="secondary">
                    {t["Loading"]()}
                  </UI.MyoxusText>
                </UI.Group>
              </UI.Group>
              <UI.Divider />
              <UI.SimpleGrid cols={{ base: 2, sm: 4 }} spacing="md">
                <UI.Skeleton height="2.5rem" variant="rectangular" />
                <UI.Skeleton height="2.5rem" variant="rectangular" />
                <UI.Skeleton height="2.5rem" variant="rectangular" />
                <UI.Skeleton height="2.5rem" variant="rectangular" />
              </UI.SimpleGrid>
            </UI.Stack>
          </UI.Card>
        ) : previewError ? (
          <UI.SettingsNotice
            tone="error"
            title={t["com.myoxus.okf-bundle.export.preview-error"]()}
            data-testid="okf-export-preview-error"
          >
            <UI.Stack gap="sm">
              {previewErrorDescription ? (
                <UI.MyoxusText typographySlot="body-small">
                  {previewErrorDescription}
                </UI.MyoxusText>
              ) : null}
              <UI.Group>
                <UI.Button
                  variant="secondary"
                  onClick={() => setReloadToken((n) => n + 1)}
                >
                  {t["Retry"]()}
                </UI.Button>
              </UI.Group>
            </UI.Stack>
          </UI.SettingsNotice>
        ) : preview ? (
          <UI.Stack gap="sm" data-testid="okf-export-preview-summary">
            <UI.Card withBorder padding="md">
              <UI.Stack gap="sm">
                <UI.Group
                  align="flex-start"
                  gap="sm"
                  justify="space-between"
                  wrap="wrap"
                >
                  <UI.Stack gap="2xs" miw={0}>
                    <UI.MyoxusTitle order={5} typographySlot="nav">
                      {t["com.myoxus.editCollection.rules.preview"]()}
                    </UI.MyoxusTitle>
                    <UI.MyoxusText typographySlot="caption" tone="secondary">
                      {t["com.myoxus.okf-bundle.export.estimated-size"]({
                        size: formatReadableByteSize(
                          preview.estimatedUncompressedBytes,
                        ),
                      })}
                    </UI.MyoxusText>
                  </UI.Stack>
                  <OkfBundleValidationBadge
                    errorCount={preview.validation.errorCount}
                    warningCount={preview.validation.warningCount}
                    infoCount={preview.validation.infoCount}
                    findingCount={findingCount}
                    testId="okf-export-validation-badge"
                  />
                </UI.Group>

                <UI.Divider />

                <OkfBundleMetricStrip
                  items={[
                    {
                      id: "concepts",
                      label: t["com.myoxus.okf-bundle.count.concepts"](),
                      value: preview.documentCount,
                    },
                    {
                      id: "overviews",
                      label: t["com.myoxus.okf-bundle.count.overviews"](),
                      value: preview.overviewCount,
                    },
                    {
                      id: "assets",
                      label: t["com.myoxus.workspace-import.count.assets"](),
                      value: preview.assetCount,
                    },
                    {
                      id: "external-links",
                      label: t["com.myoxus.okf-bundle.count.external-links"](),
                      value: preview.externalLinkCount,
                    },
                  ]}
                />
              </UI.Stack>
            </UI.Card>

            <OkfBundleFindingsAccordion
              findings={preview.validation.findings}
              itemValue="okf-findings"
              testId="okf-export-findings-accordion"
            />
          </UI.Stack>
        ) : null}

        <UI.Divider />

        <UI.DialogFooterActions>
          <UI.Button
            variant="secondary"
            disabled={exporting}
            onClick={() => setOpen(false)}
          >
            {t["Cancel"]()}
          </UI.Button>
          <UI.Button
            variant="primary"
            data-testid="okf-export-submit"
            prefix={<ExportIcon aria-hidden="true" />}
            loading={exporting}
            disabled={
              exporting ||
              previewLoading ||
              isLicensePending ||
              !preview ||
              Boolean(previewError) ||
              hasValidationErrors
            }
            onClick={() => void handleExport()}
          >
            {t["Export"]()}
          </UI.Button>
        </UI.DialogFooterActions>
      </UI.Stack>
    </UI.Modal>
  );
}
