/**
 * Templates — Import tab.
 *
 * Provides a file upload area for ZIP template bundles with drag & drop
 * support, file input fallback, and a validation result display area.
 * Wired to the importTemplate GraphQL mutation.
 */
import { useI18n } from "@myoxus/i18n";
import { AlertTriangleIcon } from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Card,
  Group,
  MediaPreviewFrame,
  MediaPreviewImage,
  MonoText,
  notify,
  SettingsDefinitionItem,
  SettingsDefinitionList,
  SettingsDetailHeader,
  SettingsEmptyState,
  SettingsListItemMeta,
  SettingsListItemTitle,
  SettingsNotice,
  SettingsStatusText,
  SimpleGrid,
  Stack,
  Table,
  TableScrollContainer,
  TableHeader,
  TableBody,
  TableRow,
  TableHead,
  TableCell,
  Title,
  UploadTarget,
} from "@myoxus/ui-facade";
import { type ReactNode, useCallback, useMemo, useRef, useState } from "react";

import { formatAdminBytes } from "../../utils/locale-format";
import { importTemplateBundle, useTemplateRegistryRevalidate } from "./api";
import {
  diagramCategoryLabel,
  DiagramComplexityBadge,
  diagramFormatLabel,
  diagramTypeLabel,
  presentationLayoutRoleLabel,
  TemplateRevisionStateBadge,
} from "./badges";
import {
  cssAspectRatioForPresentation,
  extractDiagramRevisionInfo,
  extractPresentationRevisionInfo,
  isSupportedTemplateUploadFilename,
  resolveDiagramTemplateEntryCopy,
} from "./format-adapters";
import {
  templateDisplayLabel,
  templateDisplayTitle,
} from "./localized-builtins";
import {
  buildTemplateImportStatusModel,
  parseTemplateImportError,
  type TemplateImportErrorState,
  type TemplateImportResult,
  type TemplateImportStatusModel,
} from "./status-models";

function ImportResultSection({
  title,
  children,
}: {
  title: ReactNode;
  children: ReactNode;
}) {
  return (
    <Stack>
      <Title order={3}>{title}</Title>
      {children}
    </Stack>
  );
}

function visibleImportFormat(i18n: ReturnType<typeof useI18n>, value: string) {
  if (value === "upstream_snapshot_zip") {
    return i18n.t("admin.templates.import.bundle.upstream-label");
  }
  if (value === "myoxus_bundle") {
    return i18n.t("admin.templates.import.bundle.preferred-label");
  }
  if (value === "legacy_myoxus_bundle") {
    return i18n.t("admin.templates.import.bundle.legacy-label");
  }
  if (value === "presentation_template_bundle") {
    return i18n.t("admin.templates.import.bundle.presentation-label");
  }
  if (value === "potx_presentation_template") {
    return i18n.t("admin.templates.import.bundle.potx-label");
  }
  if (value === "diagram_template_bundle") {
    return i18n.t("admin.templates.import.bundle.diagram-label");
  }
  return value;
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

export function ImportTab() {
  const i18n = useI18n();
  const [selectedFile, setSelectedFile] = useState<File | null>(null);
  const uploadingRef = useRef(false);
  const [isUploading, setIsUploading] = useState(false);
  const [importResult, setImportResult] = useState<TemplateImportResult | null>(
    null,
  );
  const [importStatus, setImportStatus] =
    useState<TemplateImportStatusModel | null>(null);
  const [importError, setImportError] =
    useState<TemplateImportErrorState | null>(null);
  const [failedPreviewUrls, setFailedPreviewUrls] = useState<Set<string>>(
    () => new Set(),
  );

  const { revalidateCatalog, revalidateRevisions, revalidateJobs } =
    useTemplateRegistryRevalidate();

  const markPreviewFailed = useCallback((url: string) => {
    setFailedPreviewUrls((prev) => {
      if (prev.has(url)) return prev;
      const next = new Set(prev);
      next.add(url);
      return next;
    });
  }, []);

  const handleFileSelect = useCallback(
    (file: File) => {
      if (uploadingRef.current || isUploading) return;
      setSelectedFile(null);
      setImportResult(null);
      setImportStatus(null);
      setImportError(null);
      if (!isSupportedTemplateUploadFilename(file.name)) {
        setImportError({
          message: i18n.t("admin.templates.import.error.supported-only"),
          details: [],
        });
        return;
      }
      setSelectedFile(file);
    },
    [i18n, isUploading],
  );

  const handleUploadClick = useCallback(async () => {
    if (!selectedFile || uploadingRef.current || isUploading) return;

    uploadingRef.current = true;
    setIsUploading(true);
    setImportResult(null);
    setImportStatus(null);
    setImportError(null);
    setFailedPreviewUrls(new Set());

    try {
      const result = await importTemplateBundle(selectedFile);

      const importData = result?.admin?.importTemplate as
        TemplateImportResult | undefined;
      if (importData) {
        setImportResult(importData);
        setImportStatus(buildTemplateImportStatusModel(importData));
        if (importData.error) {
          setImportError({ message: importData.error, details: [] });
          notify.error({
            title: i18n.t("admin.templates.import.package.partial"),
          });
        } else {
          notify.success({
            title: importData.package
              ? i18n.t("admin.templates.import.package.success", {
                  count: importData.documents?.length ?? 0,
                })
              : i18n.t("admin.templates.import.toast.success", {
                  title: templateDisplayTitle(i18n, importData.entry!),
                  version: importData.revision!.version,
                }),
          });
        }
        // Revalidate catalog, revisions, and jobs caches so all admin tabs stay in sync.
        void Promise.allSettled([
          revalidateCatalog(),
          revalidateRevisions(),
          revalidateJobs(),
        ]);
      } else {
        setImportError({
          message: i18n.t("admin.templates.import.unexpected-response"),
          details: [],
        });
      }
    } catch (err: any) {
      const parsedError = parseTemplateImportError(err);
      setImportError(parsedError);
      const lowerMsg = String(err?.message ?? "").toLowerCase();
      // S-06: built-in slug collision rejects bundle overwrite
      const isBuiltinConflict =
        err?.extensions?.code === "CONFLICT" ||
        lowerMsg.includes("builtin template");
      if (isBuiltinConflict) {
        notify.error({
          title: i18n.t("admin.templates.import.toast.builtin-slug-conflict"),
        });
      } else {
        notify.error({
          title: i18n.t("admin.templates.import.toast.failed", {
            message: parsedError.message,
          }),
        });
      }
      // Refresh import jobs even on failure so server-recorded failed jobs appear immediately.
      void revalidateJobs().catch(() => {});
    } finally {
      uploadingRef.current = false;
      setIsUploading(false);
    }
  }, [
    selectedFile,
    isUploading,
    revalidateCatalog,
    revalidateRevisions,
    revalidateJobs,
    i18n,
  ]);

  const presentationPreview = useMemo(
    () => extractPresentationRevisionInfo(importResult?.revision),
    [importResult],
  );
  const diagramPreview = useMemo(
    () => extractDiagramRevisionInfo(importResult?.revision),
    [importResult],
  );

  return (
    <Stack component="section">
      <SettingsDetailHeader
        title={i18n.t("admin.templates.import.title")}
        description={i18n.t("admin.templates.import.description")}
        headingLevel={2}
      />
      <Stack>
        <UploadTarget
          title={i18n.t("admin.templates.import.dropzone.hint")}
          description={i18n.t("admin.templates.import.dropzone.browse")}
          pickLabel={i18n.t("admin.templates.import.dropzone.choose-file")}
          accept=".zip,.potx,.pptx,application/zip,application/vnd.openxmlformats-officedocument.presentationml.template,application/vnd.openxmlformats-officedocument.presentationml.presentation"
          disabled={isUploading}
          data-testid="templates-import-dropzone"
          onFile={handleFileSelect}
        />

        {/* Selected file info */}
        {selectedFile && (
          <SettingsDefinitionList>
            <SettingsDefinitionItem
              label={i18n.t("admin.templates.import.file-label")}
              mono
            >
              {selectedFile.name}
            </SettingsDefinitionItem>
            <SettingsDefinitionItem
              label={i18n.t("admin.templates.import.size-label")}
              mono
            >
              {formatAdminBytes(i18n.language, selectedFile.size, {
                minimumFractionDigits: 1,
                maximumFractionDigits: 1,
              })}
            </SettingsDefinitionItem>
          </SettingsDefinitionList>
        )}

        <SimpleGrid cols={2}>
          <Stack>
            <Group>
              <Badge tone="info">myoxus_bundle</Badge>
              {i18n.t("admin.templates.import.bundle.preferred-label")}
            </Group>
            <SettingsStatusText>
              {i18n.t("admin.templates.import.bundle.preferred-hint")}
            </SettingsStatusText>
          </Stack>
          <Stack>
            <Group>
              <Badge tone="info">.potx / .pptx</Badge>
              {i18n.t("admin.templates.import.bundle.presentation-label")}
            </Group>
            <SettingsStatusText>
              {i18n.t("admin.templates.import.bundle.presentation-hint")}
            </SettingsStatusText>
          </Stack>
          <Stack>
            <Group>
              <Badge tagColorRole="tag.teal">diagram_template_bundle</Badge>
              {i18n.t("admin.templates.import.bundle.diagram-label")}
            </Group>
            <SettingsStatusText>
              {i18n.t("admin.templates.import.bundle.diagram-hint")}
            </SettingsStatusText>
          </Stack>
          <Stack>
            <Group>
              <Badge tone="neutral">
                {i18n.t("admin.templates.import.bundle.snapshot-code")}
              </Badge>
              {i18n.t("admin.templates.import.bundle.upstream-label")}
            </Group>
            <SettingsStatusText>
              {i18n.t("admin.templates.import.bundle.upstream-hint")}
            </SettingsStatusText>
          </Stack>
        </SimpleGrid>

        <SettingsStatusText>
          {i18n.t("admin.templates.import.bundle.compatibility-note")}
        </SettingsStatusText>

        {/* Upload button */}
        <Group justify="flex-start">
          <Button
            type="button"
            disabled={!selectedFile || isUploading}
            onClick={handleUploadClick}
          >
            {isUploading
              ? i18n.t("admin.templates.import.uploading")
              : i18n.t("admin.templates.import.upload")}
          </Button>
        </Group>

        {/* Error display */}
        {importError && (
          <SettingsNotice
            tone="error"
            title={i18n.t("admin.templates.import.error-title")}
          >
            <Stack>
              <SettingsStatusText>{importError.message}</SettingsStatusText>
              {importError.details.length > 0 ? (
                <TableScrollContainer>
                  <Table>
                    <TableHeader>
                      <TableRow>
                        <TableHead>
                          {i18n.t("admin.templates.detail.field.description")}
                        </TableHead>
                        <TableHead>
                          {i18n.t("admin.templates.import.field.code")}
                        </TableHead>
                        <TableHead>
                          {i18n.t("admin.templates.import.field.path")}
                        </TableHead>
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      {importError.details.map((detail, index) => (
                        <TableRow
                          key={`${detail.errorCode ?? "detail"}-${detail.path ?? "root"}-${index}`}
                        >
                          <TableCell>{detail.message}</TableCell>
                          <TableCell>
                            <MonoText>{detail.errorCode ?? "—"}</MonoText>
                          </TableCell>
                          <TableCell>
                            <MonoText>{detail.path ?? "—"}</MonoText>
                          </TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                </TableScrollContainer>
              ) : null}
            </Stack>
          </SettingsNotice>
        )}

        {/* Success / validation result area */}
        {importResult && (
          <SettingsNotice
            tone={importResult.error ? "warning" : "success"}
            title={
              importResult.error
                ? i18n.t("admin.templates.import.package.partial")
                : i18n.t("admin.templates.import.success-title")
            }
          >
            <Stack>
              <SettingsDefinitionList>
                <SettingsDefinitionItem
                  label={
                    importResult.package
                      ? i18n.t("admin.templates.import.package.label")
                      : i18n.t("admin.templates.import.field.template")
                  }
                >
                  {importResult.package
                    ? importResult.package.package_id
                    : templateDisplayLabel(i18n, importResult.entry!)}
                </SettingsDefinitionItem>
                <SettingsDefinitionItem
                  label={i18n.t("admin.templates.import.field.version")}
                >
                  {importResult.package?.version ??
                    importResult.revision!.version}
                </SettingsDefinitionItem>
                <SettingsDefinitionItem
                  label={i18n.t("admin.templates.import.field.state")}
                >
                  {importResult.package ? (
                    <Badge tone={importResult.error ? "warning" : "info"}>
                      {importResult.error
                        ? i18n.t("admin.templates.import.package.partial")
                        : i18n.t("admin.templates.import.package.success", {
                            count: importResult.documents?.length ?? 0,
                          })}
                    </Badge>
                  ) : (
                    <TemplateRevisionStateBadge
                      state={importResult.revision!.state}
                    />
                  )}
                </SettingsDefinitionItem>
                {importStatus?.detectedFormat ? (
                  <SettingsDefinitionItem
                    label={i18n.t(
                      "admin.templates.import.field.detected-format",
                    )}
                  >
                    {visibleImportFormat(i18n, importStatus.detectedFormat)}
                  </SettingsDefinitionItem>
                ) : null}
                {importStatus?.normalized !== null ? (
                  <SettingsDefinitionItem
                    label={i18n.t("admin.templates.import.field.normalized")}
                  >
                    {importStatus?.normalized
                      ? i18n.t("admin.templates.import.field.normalized-yes")
                      : i18n.t("admin.templates.import.field.normalized-no")}
                  </SettingsDefinitionItem>
                ) : null}
                {importStatus?.ignoredEntriesCount != null ? (
                  <SettingsDefinitionItem
                    label={i18n.t(
                      "admin.templates.import.field.ignored-entries",
                    )}
                  >
                    {importStatus.ignoredEntriesCount}
                  </SettingsDefinitionItem>
                ) : null}
                {importStatus?.errorCatalogVersion ? (
                  <SettingsDefinitionItem
                    label={i18n.t("admin.templates.import.field.error-catalog")}
                    mono
                  >
                    <MonoText>{importStatus.errorCatalogVersion}</MonoText>
                  </SettingsDefinitionItem>
                ) : null}
              </SettingsDefinitionList>
              {importResult.package && (
                <TableScrollContainer>
                  <Table>
                    <TableHeader>
                      <TableRow>
                        <TableHead>
                          {i18n.t("admin.templates.import.field.template")}
                        </TableHead>
                        <TableHead>
                          {i18n.t("admin.templates.import.field.version")}
                        </TableHead>
                        <TableHead>
                          {i18n.t("admin.templates.import.field.state")}
                        </TableHead>
                      </TableRow>
                    </TableHeader>
                    <TableBody>
                      {importResult.documents?.map((child) => (
                        <TableRow key={child.revision.id}>
                          <TableCell>
                            {templateDisplayTitle(i18n, child.entry)}
                          </TableCell>
                          <TableCell>{child.revision.version}</TableCell>
                          <TableCell>
                            <TemplateRevisionStateBadge
                              state={child.revision.state}
                            />
                          </TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                </TableScrollContainer>
              )}

              {presentationPreview && (
                <ImportResultSection
                  title={i18n.t("admin.templates.presentation.layouts-title", {
                    count: presentationPreview.layouts.length,
                  })}
                >
                  <Stack data-testid="templates-import-presentation-preview">
                    <MediaPreviewFrame
                      aspectRatio={cssAspectRatioForPresentation(
                        presentationPreview.aspectRatio,
                        presentationPreview.slideSize,
                      )}
                      fit="contain"
                    >
                      {failedPreviewUrls.has(presentationPreview.coverUrl) ? (
                        <SettingsStatusText>
                          {importResult.entry?.title ??
                            i18n.t(
                              "admin.templates.presentation.preview-cover",
                            )}
                        </SettingsStatusText>
                      ) : (
                        <MediaPreviewImage
                          src={presentationPreview.coverUrl}
                          alt={
                            importResult.entry?.title ??
                            i18n.t("admin.templates.presentation.preview-cover")
                          }
                          fit="contain"
                          onError={() =>
                            markPreviewFailed(presentationPreview.coverUrl)
                          }
                        />
                      )}
                    </MediaPreviewFrame>
                    {presentationPreview.layouts.length > 0 && (
                      <SimpleGrid cols={3}>
                        {presentationPreview.layouts.map((layout) => (
                          <Card
                            key={layout.id}
                            withBorder
                            padding="sm"
                            data-testid={`templates-import-layout-${layout.id}`}
                          >
                            <Stack gap="xs">
                              <MediaPreviewFrame
                                aspectRatio={cssAspectRatioForPresentation(
                                  presentationPreview.aspectRatio,
                                  presentationPreview.slideSize,
                                )}
                                fit="contain"
                              >
                                {failedPreviewUrls.has(layout.previewUrl) ? (
                                  <SettingsStatusText>
                                    {layout.title}
                                  </SettingsStatusText>
                                ) : (
                                  <MediaPreviewImage
                                    src={layout.previewUrl}
                                    alt={layout.title}
                                    fit="contain"
                                    onError={() =>
                                      markPreviewFailed(layout.previewUrl)
                                    }
                                  />
                                )}
                              </MediaPreviewFrame>
                              <Group justify="space-between" wrap="nowrap">
                                <SettingsStatusText>
                                  {layout.title}
                                </SettingsStatusText>
                                <SettingsListItemMeta>
                                  {presentationLayoutRoleLabel(
                                    i18n,
                                    layout.role,
                                  )}
                                </SettingsListItemMeta>
                              </Group>
                            </Stack>
                          </Card>
                        ))}
                      </SimpleGrid>
                    )}
                  </Stack>
                </ImportResultSection>
              )}

              {diagramPreview && (
                <ImportResultSection
                  title={i18n.t("admin.templates.diagram.templates-title", {
                    count: diagramPreview.templates.length,
                  })}
                >
                  <Stack data-testid="templates-import-diagram-preview">
                    <SettingsDefinitionList>
                      <SettingsDefinitionItem
                        label={i18n.t("admin.templates.diagram.format")}
                      >
                        {diagramFormatLabel(diagramPreview.format)}
                      </SettingsDefinitionItem>
                    </SettingsDefinitionList>
                    {diagramPreview.coverUrl &&
                      !failedPreviewUrls.has(diagramPreview.coverUrl) && (
                        <MediaPreviewFrame aspectRatio="16 / 9" fit="contain">
                          <MediaPreviewImage
                            src={diagramPreview.coverUrl}
                            alt={
                              importResult.entry?.title ??
                              i18n.t("admin.templates.diagram.preview-cover")
                            }
                            fit="contain"
                            onError={() =>
                              markPreviewFailed(diagramPreview.coverUrl!)
                            }
                          />
                        </MediaPreviewFrame>
                      )}
                    {diagramPreview.templates.length > 0 && (
                      <SimpleGrid cols={2}>
                        {diagramPreview.templates.map((tpl) => {
                          const copy = resolveDiagramTemplateEntryCopy(
                            tpl,
                            i18n.language,
                          );
                          return (
                            <Card
                              key={tpl.id}
                              withBorder
                              padding="sm"
                              data-testid={`templates-import-diagram-${tpl.id}`}
                            >
                              <Stack gap="xs">
                                {tpl.previewUrl &&
                                  !failedPreviewUrls.has(tpl.previewUrl) && (
                                    <MediaPreviewFrame
                                      aspectRatio="16 / 9"
                                      fit="contain"
                                    >
                                      <MediaPreviewImage
                                        src={tpl.previewUrl}
                                        alt={copy.title}
                                        fit="contain"
                                        onError={() =>
                                          markPreviewFailed(tpl.previewUrl!)
                                        }
                                      />
                                    </MediaPreviewFrame>
                                  )}
                                <Group
                                  justify="space-between"
                                  align="flex-start"
                                  wrap="nowrap"
                                >
                                  <SettingsListItemTitle>
                                    {copy.title}
                                  </SettingsListItemTitle>
                                  <DiagramComplexityBadge
                                    complexity={tpl.complexity}
                                  />
                                </Group>
                                {copy.description ? (
                                  <SettingsListItemMeta lineClamp={2}>
                                    {copy.description}
                                  </SettingsListItemMeta>
                                ) : null}
                                <Group gap="xs" align="center" wrap="wrap">
                                  <SettingsListItemMeta>
                                    {diagramTypeLabel(i18n, tpl.diagramType)}
                                  </SettingsListItemMeta>
                                  <SettingsListItemMeta>
                                    <MonoText>{tpl.diagramType}</MonoText>
                                  </SettingsListItemMeta>
                                  <SettingsListItemMeta>
                                    {diagramCategoryLabel(i18n, tpl.category)}
                                  </SettingsListItemMeta>
                                </Group>
                              </Stack>
                            </Card>
                          );
                        })}
                      </SimpleGrid>
                    )}
                  </Stack>
                </ImportResultSection>
              )}

              {importStatus?.normalizationWarnings.length ? (
                <ImportResultSection
                  title={i18n.t("admin.templates.import.section.norm-warnings")}
                >
                  <Stack component="ul">
                    {importStatus.normalizationWarnings.map((warning) => (
                      <li key={warning}>{warning}</li>
                    ))}
                  </Stack>
                </ImportResultSection>
              ) : null}

              {importStatus?.compatibilityNotes.length ? (
                <ImportResultSection
                  title={i18n.t("admin.templates.import.section.compat-notes")}
                >
                  <Stack component="ul">
                    {importStatus.compatibilityNotes.map((note) => (
                      <li key={note}>{note}</li>
                    ))}
                  </Stack>
                </ImportResultSection>
              ) : null}

              {importResult.warnings.length > 0 && (
                <ImportResultSection
                  title={
                    <Group align="center" wrap="wrap">
                      <AlertTriangleIcon aria-hidden="true" />
                      {i18n.t(
                        importResult.warnings.length === 1
                          ? "admin.templates.import.warnings_one"
                          : "admin.templates.import.warnings_other",
                        {
                          count: importResult.warnings.length,
                        },
                      )}
                    </Group>
                  }
                >
                  <Stack component="ul">
                    {importResult.warnings.map((w, i) => (
                      <li key={i}>
                        <MonoText>{w.code}</MonoText>: {w.message}
                        {w.field
                          ? ` (${i18n.t("admin.templates.import.field.field")} ${w.field})`
                          : ""}
                      </li>
                    ))}
                  </Stack>
                </ImportResultSection>
              )}
            </Stack>
          </SettingsNotice>
        )}

        {/* Empty placeholder when no result */}
        {!importResult && !importError && (
          <SettingsEmptyState
            title={i18n.t("admin.templates.import.placeholder")}
            description={i18n.t("admin.state.empty")}
          />
        )}
      </Stack>
    </Stack>
  );
}
