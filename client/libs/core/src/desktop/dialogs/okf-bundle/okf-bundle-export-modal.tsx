// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  DialogComponentProps,
  WORKSPACE_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ExportIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { formatByteSize } from "@virgultum/core/primitives/utils";
import { useEffect, useMemo, useState } from "react";

import {
  buildFolderSelectOptions,
  downloadOkfBundleExport,
  fetchOkfBundleExportPreview,
  OKF_BUNDLE_ROOT_VALUE,
  type OkfBundleExportPreview,
} from "./okf-bundle-client";

const EMPTY_FOLDERS: Array<{
  id: string;
  parentId: string | null;
  type: string;
  data: string;
}> = [];

/**
 * Lazy-loaded OKF v0.3 bundle export modal backed by
 * `POST /api/workspaces/{id}/export/okf-bundle/preview` and `/export/okf-bundle`.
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
  const [previewError, setPreviewError] = useState<string | null>(null);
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
    t["com.myoxus.okf-bundle.export.scope-workspace"]();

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
      setPreviewError(t["com.myoxus.okf-bundle.export.preview-error"]());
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
        setPreviewError(
          error instanceof Error
            ? error.message
            : t["com.myoxus.okf-bundle.export.preview-error"](),
        );
      });
    return () => controller.abort();
  }, [
    debouncedLicense,
    includeLifecycleFallback,
    includeLog,
    reloadToken,
    selectedFolderId,
    server,
    t,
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
      UI.notify.error({
        title: t["Export failed"](),
        message:
          error instanceof Error
            ? error.message
            : t["com.myoxus.export.error.message"](),
      });
    } finally {
      setExporting(false);
    }
  };

  const hasValidationErrors = (preview?.validation.errorCount ?? 0) > 0;
  const findingCount = preview?.validation.findings.length ?? 0;

  return (
    <UI.Modal
      open={open}
      width="lg"
      scrollable
      persistent={exporting}
      withoutCloseButton={exporting}
      returnFocusRef={returnFocusRef}
      title={t["com.myoxus.okf-bundle.export.title"]()}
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
        <UI.MyoxusText typographySlot="body-small" tone="secondary">
          {t["com.myoxus.okf-bundle.export.description"]()}
        </UI.MyoxusText>

        {allowScopeSelection ? (
          <UI.FormSelect
            data-testid="okf-export-scope-select"
            label={t["com.myoxus.okf-bundle.export.scope-label"]()}
            data={folderOptions}
            value={scopeValue}
            allowDeselect={false}
            disabled={exporting}
            onChange={(next) => setScopeValue(next || OKF_BUNDLE_ROOT_VALUE)}
          />
        ) : (
          <UI.Group justify="space-between" align="center">
            <UI.MyoxusText typographySlot="body-small" tone="secondary">
              {t["com.myoxus.okf-bundle.export.scope-label"]()}
            </UI.MyoxusText>
            <UI.Badge data-testid="okf-export-scope-badge">
              {selectedScopeLabel}
            </UI.Badge>
          </UI.Group>
        )}

        <UI.Stack gap="xs">
          <UI.SettingsSwitchRow
            testId="okf-export-include-log"
            label={t["com.myoxus.okf-bundle.export.include-log"]()}
            checked={includeLog}
            disabled={exporting}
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
        </UI.Stack>

        <UI.MyoxusTextInput
          data-testid="okf-export-license-input"
          label={t["com.myoxus.okf-bundle.export.license-label"]()}
          placeholder={t["com.myoxus.okf-bundle.export.license-placeholder"]()}
          value={license}
          disabled={exporting}
          onChange={setLicense}
        />

        {previewLoading ? (
          <UI.Group gap="sm" align="center" data-testid="okf-export-loading">
            <UI.Loading />
            <UI.MyoxusText typographySlot="body-small" tone="secondary">
              {t["Loading"]()}
            </UI.MyoxusText>
          </UI.Group>
        ) : previewError ? (
          <UI.SettingsNotice
            tone="error"
            title={t["com.myoxus.okf-bundle.export.preview-error"]()}
            data-testid="okf-export-preview-error"
          >
            <UI.Stack gap="xs">
              <UI.MyoxusText typographySlot="body-small">
                {previewError}
              </UI.MyoxusText>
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
            <UI.Group justify="space-between" align="center">
              <UI.MyoxusText typographySlot="body-small" tone="secondary">
                {t["com.myoxus.okf-bundle.export.estimated-size"]({
                  size:
                    formatByteSize(preview.estimatedUncompressedBytes) ?? "0 B",
                })}
              </UI.MyoxusText>
              <UI.Badge
                data-testid="okf-export-validation-badge"
                tone={
                  hasValidationErrors
                    ? "error"
                    : preview.validation.warningCount > 0
                      ? "warning"
                      : "success"
                }
              >
                {findingCount === 0
                  ? t["com.myoxus.okf-bundle.validation.clean"]()
                  : t["com.myoxus.okf-bundle.validation.findings"]({
                      count: new Intl.NumberFormat(t.language).format(
                        findingCount,
                      ),
                    })}
              </UI.Badge>
            </UI.Group>

            <UI.StatGrid>
              <UI.SimpleGrid cols={4}>
                <UI.StatCell
                  label={t["com.myoxus.okf-bundle.count.concepts"]()}
                  value={preview.documentCount}
                />
                <UI.StatCell
                  label={t["com.myoxus.okf-bundle.count.overviews"]()}
                  value={preview.overviewCount}
                />
                <UI.StatCell
                  label={t["com.myoxus.workspace-import.count.assets"]()}
                  value={preview.assetCount}
                />
                <UI.StatCell
                  label={t["com.myoxus.okf-bundle.count.external-links"]()}
                  value={preview.externalLinkCount}
                />
              </UI.SimpleGrid>
            </UI.StatGrid>

            {findingCount > 0 ? (
              <UI.Accordion>
                <UI.AccordionItem value="okf-findings">
                  <UI.AccordionControl>
                    {t["com.myoxus.okf-bundle.validation.findings"]({
                      count: new Intl.NumberFormat(t.language).format(
                        findingCount,
                      ),
                    })}
                  </UI.AccordionControl>
                  <UI.AccordionPanel>
                    <UI.Stack gap="xs">
                      {preview.validation.findings.map((finding, idx) => (
                        <UI.Group
                          key={`${finding.code}-${finding.path}-${idx}`}
                          gap="xs"
                          align="flex-start"
                          wrap="nowrap"
                        >
                          <UI.Badge
                            tone={
                              finding.severity === "error"
                                ? "error"
                                : finding.severity === "warning"
                                  ? "warning"
                                  : "neutral"
                            }
                          >
                            {finding.code}
                          </UI.Badge>
                          <UI.Stack gap="2xs">
                            <UI.MyoxusText typographySlot="body-small">
                              {finding.message}
                            </UI.MyoxusText>
                            <UI.MyoxusText
                              typographySlot="caption"
                              tone="secondary"
                            >
                              {finding.path}
                              {finding.line ? `:${finding.line}` : ""}
                            </UI.MyoxusText>
                          </UI.Stack>
                        </UI.Group>
                      ))}
                    </UI.Stack>
                  </UI.AccordionPanel>
                </UI.AccordionItem>
              </UI.Accordion>
            ) : null}
          </UI.Stack>
        ) : null}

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
