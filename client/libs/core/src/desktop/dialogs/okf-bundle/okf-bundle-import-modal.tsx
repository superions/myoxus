// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard/use-guard";
import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import type {
  DialogComponentProps,
  WORKSPACE_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import * as GQL from "@myoxus/graphql";
import type { WorkspaceImportProjectionFragment } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { ArchiveIcon, FolderIcon, ImportIcon } from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useEffect, useMemo, useRef, useState } from "react";

import * as Diag from "../import-workspace/diagnostics";
import * as Imp from "../import-workspace/workspace-import";
import {
  buildFolderSelectOptions,
  OKF_BUNDLE_ROOT_VALUE,
  parseOkfImportTargetPlan,
} from "./okf-bundle-client";
import {
  OkfBundleFindingsAccordion,
  OkfBundleMetricStrip,
  OkfBundleValidationBadge,
} from "./okf-bundle-summary";

const OKF_IMPORT_ACCEPT =
  ".okf.zip,.zip,.tar.gz,.tgz,application/zip,application/gzip,application/x-gzip";

const EMPTY_FOLDERS: Array<{
  id: string;
  parentId: string | null;
  type: string;
  data: string;
}> = [];

type PlacementChoice = "new-subfolder" | "direct";
export type OkfImportUploadPhase =
  "idle" | "preparing" | "uploading" | "completing" | "error";

/**
 * Maps local upload phase and server `WorkspaceImport` state onto the 3-step
 * `UI.Stepper` index (`0 = Upload`, `1 = Preview`, `2 = Apply`, `3 = All done`).
 *
 * Keeps `preparing`, `uploading`, and pre-completion upload failures on Step 0
 * so Step 1 is never marked complete before the upload actually finishes, and
 * advances to `3` on `succeeded` so Mantine marks the Apply step completed.
 */
export function resolveOkfImportStepIndex(
  phase: OkfImportUploadPhase,
  record?: Pick<
    WorkspaceImportProjectionFragment,
    "status" | "queuedOperation" | "preview"
  >,
): number {
  if (!record) {
    return phase === "completing" ? 1 : 0;
  }
  if (record.status === "succeeded") {
    return 3;
  }
  if (
    record.status === "previewed" ||
    record.status === "staged" ||
    (record.status === "queued" && record.queuedOperation === "preview") ||
    (record.status === "failed" && !record.preview)
  ) {
    return 1;
  }
  return 2;
}

/**
 * Lazy-loaded Mode (a) OKF v0.3 bundle import modal targeting the active Cloud
 * workspace or a selected Organizer folder.
 *
 * Composes `UI.Modal`'s native `description` slot, `UI.Stepper`, a searchable
 * target folder selector, `UI.RadioCardGroup` placement cards, chunked SHA-256
 * upload through `UI.UploadTarget`, server-side OKF validation preview with
 * destination confirmation, and atomic apply progress with metadata-cache
 * invalidation on completion.
 */
export function OkfBundleImportModal({
  targetFolderId: initialTargetFolderId,
  returnFocusRef,
  close,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["okf-bundle-import"]>) {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const organizeService = useService(OrganizeService);
  const metadataCache = useServiceOptional(DocumentMetadataCacheService);
  const canOrganize = useGuard("Workspace_Properties_Update") as
    boolean | undefined;
  const folderRows =
    useLiveData(organizeService.folderTree.allFolderRows$) ?? EMPTY_FOLDERS;

  const [open, setOpen] = useState(true);
  const abortRef = useRef<AbortController | null>(null);
  const invalidatedImportIdRef = useRef<string | null>(null);
  const [targetFolderValue, setTargetFolderValue] = useState<string>(
    initialTargetFolderId || OKF_BUNDLE_ROOT_VALUE,
  );
  const [placement, setPlacement] = useState<PlacementChoice>("new-subfolder");
  const [state, setState] = useState({
    importId: null as string | null,
    phase: "idle" as OkfImportUploadPhase,
    progress: 0,
    hasError: false,
    errorDetail: null as string | null,
    busy: false,
  });

  const patch = (next: Partial<typeof state>) =>
    setState((current) => ({ ...current, ...next }));

  const reset = () =>
    patch({
      importId: null,
      phase: "idle",
      progress: 0,
      hasError: false,
      errorDetail: null,
      busy: false,
    });

  const folderOptions = useMemo(
    () =>
      buildFolderSelectOptions(
        folderRows,
        t["com.myoxus.okf-bundle.import.target-root"](),
      ),
    [folderRows, t],
  );

  const effectiveTargetFolderValue =
    canOrganize === false ? OKF_BUNDLE_ROOT_VALUE : targetFolderValue;
  const effectivePlacement: PlacementChoice =
    canOrganize === false ? "direct" : placement;
  const selectedFolderId =
    effectiveTargetFolderValue === OKF_BUNDLE_ROOT_VALUE
      ? null
      : effectiveTargetFolderValue;
  const selectedTargetLabel =
    folderOptions.find((item) => item.value === effectiveTargetFolderValue)
      ?.label ??
    (selectedFolderId || t["com.myoxus.okf-bundle.import.target-root"]());
  const selectedPlacementLabel =
    effectivePlacement === "direct"
      ? t["com.myoxus.okf-bundle.import.placement.direct"]()
      : t["com.myoxus.okf-bundle.import.placement.new-subfolder"]();

  const createUpload = useMutation({
    mutation: GQL.createWorkspaceImportUploadMutation,
  });
  const completeUpload = useMutation({
    mutation: GQL.completeWorkspaceImportUploadMutation,
  });
  const previewImport = useMutation(
    { mutation: GQL.previewWorkspaceImportMutation },
    { suppressErrorNotification: true },
  );
  const applyImport = useMutation(
    { mutation: GQL.applyWorkspaceImportMutation },
    { suppressErrorNotification: true },
  );
  const cancelImport = useMutation(
    { mutation: GQL.cancelWorkspaceImportMutation },
    { suppressErrorNotification: true },
  );

  const query = useQuery(
    state.importId
      ? {
          query: GQL.workspaceImportQuery,
          variables: { workspaceImportId: state.importId },
        }
      : undefined,
    {
      suspense: false,
      suppressErrorNotification: true,
      refreshInterval: (data) =>
        Imp.isWorkspaceImportPollingStatus(data?.workspaceImport?.status)
          ? 750
          : 0,
    },
  );

  const record = query.data?.workspaceImport;
  const preview = record?.preview;
  const okfPlan = parseOkfImportTargetPlan(preview?.targetPlan?.okf);

  useEffect(() => () => abortRef.current?.abort(), []);

  useEffect(() => {
    if (
      record?.status === "succeeded" &&
      invalidatedImportIdRef.current !== record.id
    ) {
      invalidatedImportIdRef.current = record.id;
      metadataCache?.invalidateIndex("okf-bundle-import");
    }
  }, [metadataCache, record?.id, record?.status]);

  const handleUpload = async (file: File) => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    let createdImportId: string | null = null;
    let uploadCompleted = false;
    patch({
      phase: "preparing",
      progress: 0,
      hasError: false,
      errorDetail: null,
    });
    try {
      const prepared = await Imp.prepareWorkspaceImport(file, {
        partSizeBytes: Imp.WORKSPACE_IMPORT_PART_BYTES,
        signal: ac.signal,
        onProgress: (done, total) =>
          patch({
            phase: "preparing",
            progress: total > 0 ? Math.round((done / total) * 35) : 0,
          }),
      });
      if (ac.signal.aborted) return;
      const { createWorkspaceImportUpload: upload } =
        await createUpload.trigger({
          sourceFormat: GQL.WorkspaceImportSourceFormatInput.OkfBundle,
          targetMode: GQL.WorkspaceImportTargetModeInput.ExistingWorkspace,
          targetWorkspaceId: workspace.id,
          targetFolderId: selectedFolderId ?? undefined,
          placementMode:
            effectivePlacement === "direct"
              ? GQL.WorkspaceImportPlacementModeInput.Direct
              : GQL.WorkspaceImportPlacementModeInput.NewSubfolder,
          sourceHash: prepared.sourceHash,
          sourceSizeBytes: prepared.sourceSizeBytes,
          parts: prepared.parts,
        });
      createdImportId = upload.workspaceImportId;
      if (ac.signal.aborted) {
        void cancelImport
          .trigger({ workspaceImportId: createdImportId })
          .catch(() => undefined);
        return;
      }
      if (upload.partSizeBytes !== Imp.WORKSPACE_IMPORT_PART_BYTES) {
        throw new Error("Workspace import upload contract mismatch");
      }
      patch({
        importId: createdImportId,
        phase: "uploading",
        progress: 35,
      });
      await Imp.uploadWorkspaceImportParts(file, upload.parts, {
        signal: ac.signal,
        onProgress: (done, total) =>
          patch({
            phase: "uploading",
            progress: 35 + (total > 0 ? Math.round((done / total) * 50) : 0),
          }),
      });
      if (ac.signal.aborted) return;
      patch({ phase: "completing", progress: 90 });
      const completed = await completeUpload.trigger({
        workspaceImportId: createdImportId,
        sourceHash: prepared.sourceHash,
        sourceSizeBytes: prepared.sourceSizeBytes,
      });
      uploadCompleted = true;
      if (ac.signal.aborted) return;
      await query.mutate(
        { workspaceImport: completed.completeWorkspaceImportUpload },
        { revalidate: false },
      );
      if (ac.signal.aborted) return;
      // Keep `phase: "completing"` active until preview queuing settles so the
      // intermediate `staged` status never falls through to an error screen.
      const queued = await previewImport.trigger({
        workspaceImportId: createdImportId,
      });
      if (ac.signal.aborted) return;
      await query.mutate({ workspaceImport: queued.previewWorkspaceImport });
      if (ac.signal.aborted) return;
      patch({
        importId: createdImportId,
        phase: "idle",
        progress: 100,
      });
    } catch (err) {
      if (
        ac.signal.aborted ||
        (err instanceof DOMException && err.name === "AbortError")
      ) {
        reset();
      } else if (!uploadCompleted) {
        if (createdImportId) {
          void cancelImport
            .trigger({ workspaceImportId: createdImportId })
            .catch(() => undefined);
        }
        patch({
          importId: null,
          busy: false,
          phase: "error",
          hasError: true,
          errorDetail: err instanceof Error ? err.message : null,
        });
      } else {
        patch({
          importId: createdImportId,
          busy: false,
          phase: createdImportId ? "idle" : "error",
          hasError: true,
          errorDetail: err instanceof Error ? err.message : null,
        });
      }
    }
  };

  const handleRetryPreview = async () => {
    if (!state.importId || state.busy) return;
    patch({ busy: true, hasError: false, errorDetail: null });
    try {
      const queued = await previewImport.trigger({
        workspaceImportId: state.importId,
      });
      await query.mutate({ workspaceImport: queued.previewWorkspaceImport });
    } catch (err) {
      patch({
        hasError: true,
        errorDetail: err instanceof Error ? err.message : null,
      });
    } finally {
      patch({ busy: false });
    }
  };

  const handleRetryStatus = async () => {
    if (!state.importId || state.busy) return;
    patch({ busy: true, hasError: false, errorDetail: null });
    try {
      await query.mutate();
    } catch (err) {
      patch({
        hasError: true,
        errorDetail: err instanceof Error ? err.message : null,
      });
    } finally {
      patch({ busy: false });
    }
  };

  const handleStartOver = async () => {
    if (state.busy) return;
    abortRef.current?.abort();
    const id = state.importId;
    if (
      id &&
      (!record ||
        (record.status !== "succeeded" &&
          record.status !== "failed" &&
          record.status !== "cancelled" &&
          record.status !== "expired"))
    ) {
      patch({ busy: true });
      try {
        await cancelImport.trigger({ workspaceImportId: id });
      } catch {
        // Best-effort cancellation before starting a fresh upload.
      } finally {
        reset();
      }
      return;
    }
    reset();
  };

  const handleApply = async () => {
    if (!state.importId || state.busy) return;
    patch({ busy: true, hasError: false, errorDetail: null });
    try {
      const applied = await applyImport.trigger({
        workspaceImportId: state.importId,
      });
      await query.mutate({ workspaceImport: applied.applyWorkspaceImport });
    } catch (err) {
      patch({
        hasError: true,
        errorDetail: err instanceof Error ? err.message : null,
      });
    } finally {
      patch({ busy: false });
    }
  };

  const localBusy =
    state.phase === "preparing" ||
    state.phase === "uploading" ||
    state.phase === "completing";
  const blocking =
    preview?.diagnostics.filter((diag) => diag.severity === "blocking") ?? [];
  const visibleDiagnostics = Diag.filterWorkspaceImportPreviewDiagnostics(
    preview,
    okfPlan,
  );
  const requiresConfirmation =
    Diag.workspaceImportRequiresConfirmation(preview);
  const okfFindings = okfPlan?.validation?.findings ?? [];
  const numberFormat = useMemo(
    () =>
      new Intl.NumberFormat(
        typeof t.language === "string" ? t.language : undefined,
      ),
    [t.language],
  );
  const percentFormat = useMemo(
    () =>
      new Intl.NumberFormat(
        typeof t.language === "string" ? t.language : undefined,
        { style: "percent" },
      ),
    [t.language],
  );

  const startOverButton = (
    <UI.Button
      variant="secondary"
      data-testid="okf-import-start-over"
      disabled={state.busy || cancelImport.isMutating}
      onClick={() => void handleStartOver()}
    >
      {t["com.myoxus.workspace-import.start-over"]()}
    </UI.Button>
  );

  const activeProgressValue = localBusy
    ? state.progress
    : record
      ? Imp.workspaceImportProgress(
          record.progressCurrent,
          record.progressTotal,
        )
      : state.progress;

  return (
    <UI.Modal
      open={open}
      width="lg"
      scrollable
      persistent={localBusy}
      withoutCloseButton={localBusy}
      returnFocusRef={returnFocusRef}
      title={t["com.myoxus.okf-bundle.import.title"]()}
      description={t["com.myoxus.okf-bundle.import.description"]()}
      onOpenChange={(next) => {
        if (!next && !localBusy) setOpen(false);
      }}
      onEscape={(event) => {
        event.stopPropagation();
        if (!localBusy) setOpen(false);
      }}
      onExitTransitionEnd={() =>
        close(
          record?.status === "succeeded"
            ? { imported: true, targetFolderId: selectedFolderId }
            : undefined,
        )
      }
      contentOptions={{
        "aria-label": t["com.myoxus.okf-bundle.import.title"](),
        ["data-testid" as string]: open ? "okf-bundle-import-modal" : undefined,
      }}
    >
      <UI.Stack gap="md">
        <UI.Stepper
          active={resolveOkfImportStepIndex(state.phase, record)}
          ariaLabel={t["com.myoxus.okf-bundle.import.title"]()}
        >
          <UI.StepperStep label={t["Upload"]()} />
          <UI.StepperStep
            label={t["com.myoxus.editCollection.rules.preview"]()}
          />
          <UI.StepperStep label={t["Apply"]()} />
        </UI.Stepper>

        <UI.Divider />

        {state.hasError && !query.error ? (
          <UI.SettingsNotice tone="error" data-testid="okf-import-error">
            <UI.MyoxusText typographySlot="body-small">
              {state.errorDetail ||
                t["com.myoxus.workspace-import.error.generic"]()}
            </UI.MyoxusText>
          </UI.SettingsNotice>
        ) : null}

        {!state.importId && state.phase === "idle" ? (
          <UI.Stack gap="md">
            <UI.FormSelect
              data-testid="okf-import-target-folder-select"
              label={t["com.myoxus.okf-bundle.import.target-folder"]()}
              data={folderOptions}
              value={effectiveTargetFolderValue}
              disabled={canOrganize === false}
              allowDeselect={false}
              searchable
              onChange={(next) =>
                setTargetFolderValue(next || OKF_BUNDLE_ROOT_VALUE)
              }
            />

            <UI.RadioCardGroup
              label={t["com.myoxus.okf-bundle.import.placement.label"]()}
              value={effectivePlacement}
              onChange={(val) => setPlacement(val as PlacementChoice)}
            >
              <UI.SelectionCardGrid columns={2} mt="xs">
                <UI.RadioCard
                  density="compact"
                  value="new-subfolder"
                  selected={effectivePlacement === "new-subfolder"}
                  disabled={canOrganize === false}
                  data-testid="okf-import-placement-new-subfolder"
                >
                  <UI.Group align="flex-start" gap="sm" wrap="nowrap">
                    <UI.ThemeIcon
                      aria-hidden="true"
                      color="myoxus"
                      radius="md"
                      size="md"
                      variant="light"
                    >
                      <FolderIcon aria-hidden="true" />
                    </UI.ThemeIcon>
                    <UI.Stack flex={1} gap="2xs" miw={0}>
                      <UI.Group
                        align="center"
                        gap="xs"
                        justify="space-between"
                        wrap="nowrap"
                      >
                        <UI.MyoxusText typographySlot="nav">
                          {t[
                            "com.myoxus.okf-bundle.import.placement.new-subfolder"
                          ]()}
                        </UI.MyoxusText>
                        <UI.RadioCardIndicator />
                      </UI.Group>
                      <UI.MyoxusText
                        tone="secondary"
                        typographySlot="body-small"
                      >
                        {t[
                          "com.myoxus.okf-bundle.import.placement.new-subfolder-description"
                        ]()}
                      </UI.MyoxusText>
                    </UI.Stack>
                  </UI.Group>
                </UI.RadioCard>

                <UI.RadioCard
                  density="compact"
                  value="direct"
                  selected={effectivePlacement === "direct"}
                  data-testid="okf-import-placement-direct"
                >
                  <UI.Group align="flex-start" gap="sm" wrap="nowrap">
                    <UI.ThemeIcon
                      aria-hidden="true"
                      color="myoxus"
                      radius="md"
                      size="md"
                      variant="light"
                    >
                      <ImportIcon aria-hidden="true" />
                    </UI.ThemeIcon>
                    <UI.Stack flex={1} gap="2xs" miw={0}>
                      <UI.Group
                        align="center"
                        gap="xs"
                        justify="space-between"
                        wrap="nowrap"
                      >
                        <UI.MyoxusText typographySlot="nav">
                          {t["com.myoxus.okf-bundle.import.placement.direct"]()}
                        </UI.MyoxusText>
                        <UI.RadioCardIndicator />
                      </UI.Group>
                      <UI.MyoxusText
                        tone="secondary"
                        typographySlot="body-small"
                      >
                        {t[
                          "com.myoxus.okf-bundle.import.placement.direct-description"
                        ]()}
                      </UI.MyoxusText>
                    </UI.Stack>
                  </UI.Group>
                </UI.RadioCard>
              </UI.SelectionCardGrid>
            </UI.RadioCardGroup>

            <UI.UploadTarget
              accept={OKF_IMPORT_ACCEPT}
              title={t["com.myoxus.okf-bundle.import.upload-title"]()}
              description={t[
                "com.myoxus.okf-bundle.import.upload-description"
              ]()}
              pickLabel={t["com.myoxus.workspace-import.choose-file"]()}
              data-testid="okf-import-upload"
              onFile={(file) => void handleUpload(file)}
            />

            <UI.Divider />

            <UI.DialogFooterActions>
              <UI.Button variant="secondary" onClick={() => setOpen(false)}>
                {t["Cancel"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : !state.importId && state.phase === "error" ? (
          <>
            <UI.Divider />
            <UI.DialogFooterActions>{startOverButton}</UI.DialogFooterActions>
          </>
        ) : localBusy ? (
          <UI.Card withBorder padding="md">
            <UI.Stack gap="sm">
              <UI.Group
                align="center"
                gap="sm"
                justify="space-between"
                wrap="nowrap"
              >
                <UI.MyoxusText typographySlot="nav">
                  {state.phase === "preparing"
                    ? t["com.myoxus.workspace-import.preparing"]()
                    : t["com.myoxus.workspace-import.uploading"]()}
                </UI.MyoxusText>
                <UI.MyoxusText typographySlot="caption" tone="secondary">
                  {percentFormat.format(
                    Math.max(0, Math.min(1, activeProgressValue / 100)),
                  )}
                </UI.MyoxusText>
              </UI.Group>
              <UI.Progress value={activeProgressValue} />
            </UI.Stack>
          </UI.Card>
        ) : state.importId && query.error ? (
          <UI.Stack gap="md" data-testid="okf-import-query-error">
            <UI.SettingsNotice tone="error">
              <UI.MyoxusText typographySlot="body-small">
                {state.errorDetail ||
                  (query.error instanceof Error ? query.error.message : null) ||
                  t["com.myoxus.workspace-import.error.generic"]()}
              </UI.MyoxusText>
            </UI.SettingsNotice>
            <UI.Divider />
            <UI.DialogFooterActions>
              {startOverButton}
              <UI.Button
                variant="primary"
                data-testid="okf-import-retry-status"
                disabled={state.busy}
                onClick={() => void handleRetryStatus()}
              >
                {t["Retry"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : record?.status === "staged" ? (
          <UI.Stack gap="md" data-testid="okf-import-staged-recovery">
            <UI.SettingsNotice
              title={t["com.myoxus.workspace-import.preview-retry-title"]()}
            >
              <UI.MyoxusText typographySlot="body-small">
                {t["com.myoxus.workspace-import.preview-retry-description"]()}
              </UI.MyoxusText>
            </UI.SettingsNotice>
            <UI.Divider />
            <UI.DialogFooterActions>
              {startOverButton}
              <UI.Button
                variant="primary"
                data-testid="okf-import-retry-preview"
                disabled={previewImport.isMutating || state.busy}
                onClick={() => void handleRetryPreview()}
              >
                {t["Retry"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : !record || Imp.isWorkspaceImportPollingStatus(record.status) ? (
          <UI.Stack gap="md">
            <UI.Card withBorder padding="md">
              <UI.Stack gap="sm">
                <UI.Group
                  align="center"
                  gap="sm"
                  justify="space-between"
                  wrap="nowrap"
                >
                  <UI.MyoxusText typographySlot="nav">
                    {record?.queuedOperation === "apply"
                      ? t["com.myoxus.okf-bundle.import.applying"]()
                      : t["com.myoxus.workspace-import.previewing"]()}
                  </UI.MyoxusText>
                  <UI.MyoxusText typographySlot="caption" tone="secondary">
                    {percentFormat.format(
                      Math.max(0, Math.min(1, activeProgressValue / 100)),
                    )}
                  </UI.MyoxusText>
                </UI.Group>
                <UI.Progress value={activeProgressValue} />
              </UI.Stack>
            </UI.Card>
            <UI.Divider />
            <UI.DialogFooterActions>
              <UI.Button
                variant="secondary"
                data-testid="okf-import-cancel"
                disabled={
                  state.busy ||
                  cancelImport.isMutating ||
                  Boolean(record?.cancelRequested)
                }
                onClick={() => void handleStartOver()}
              >
                {t["Cancel"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : record.status === "previewed" && preview ? (
          <UI.Stack gap="md" data-testid="okf-import-preview">
            <UI.Stack gap="sm">
              <UI.Card withBorder padding="md">
                <UI.Stack gap="sm">
                  <UI.Stack gap="xs" miw={0}>
                    <UI.Group
                      align="center"
                      gap="sm"
                      justify="space-between"
                      wrap="wrap"
                    >
                      <UI.Group
                        align="center"
                        flex={1}
                        gap="sm"
                        miw={0}
                        wrap="nowrap"
                      >
                        <UI.ThemeIcon
                          aria-hidden="true"
                          color="myoxus"
                          radius="md"
                          size="md"
                          variant="light"
                        >
                          <ArchiveIcon aria-hidden="true" />
                        </UI.ThemeIcon>
                        <UI.MyoxusTitle
                          lineClamp={1}
                          order={5}
                          typographySlot="nav"
                        >
                          {okfPlan?.bundleTitle ||
                            preview.proposedWorkspaceTitle}
                        </UI.MyoxusTitle>
                      </UI.Group>
                      <UI.Group gap="xs" wrap="wrap">
                        <UI.Badge tone="neutral">
                          {Diag.getWorkspaceImportFormatText(
                            t,
                            preview.detectedFormat,
                          )}
                        </UI.Badge>
                        {okfPlan?.validation ? (
                          <OkfBundleValidationBadge
                            errorCount={okfPlan.validation.errorCount ?? 0}
                            warningCount={okfPlan.validation.warningCount ?? 0}
                            infoCount={okfPlan.validation.infoCount ?? 0}
                            findingCount={okfFindings.length}
                            testId="okf-import-validation-badge"
                          />
                        ) : null}
                      </UI.Group>
                    </UI.Group>
                    <UI.MyoxusText
                      data-testid="okf-import-preview-destination"
                      tone="secondary"
                      typographySlot="caption"
                    >
                      {`${selectedTargetLabel} · ${selectedPlacementLabel}`}
                    </UI.MyoxusText>
                  </UI.Stack>

                  <UI.Divider />

                  <OkfBundleMetricStrip
                    items={[
                      {
                        id: "concepts",
                        label: t["com.myoxus.okf-bundle.count.concepts"](),
                        value:
                          okfPlan?.conceptCount ?? preview.counts.documents,
                      },
                      {
                        id: "overviews",
                        label: t["com.myoxus.okf-bundle.count.overviews"](),
                        value: okfPlan?.overviewCount ?? 0,
                      },
                      {
                        id: "assets",
                        label: t["com.myoxus.workspace-import.count.assets"](),
                        value: preview.counts.assets,
                      },
                      {
                        id: "skipped-logs",
                        label: t["com.myoxus.okf-bundle.count.skipped-logs"](),
                        value: okfPlan?.skippedLogCount ?? 0,
                      },
                    ]}
                  />
                </UI.Stack>
              </UI.Card>

              <OkfBundleFindingsAccordion
                findings={okfFindings}
                itemValue="okf-import-findings"
                testId="okf-import-findings-accordion"
              />

              {okfPlan?.targetOverviewPreservedExisting ? (
                <UI.SettingsNotice data-testid="okf-import-overview-preserved">
                  <UI.MyoxusText typographySlot="body-small">
                    {t["com.myoxus.okf-bundle.import.overview-preserved"]()}
                  </UI.MyoxusText>
                </UI.SettingsNotice>
              ) : null}

              {blocking.length > 0 ? (
                <UI.SettingsNotice
                  tone="error"
                  title={t["com.myoxus.workspace-import.preview-blocked"]()}
                >
                  <UI.Stack gap="2xs">
                    {blocking.map((diag, idx) => (
                      <UI.MyoxusText
                        key={`${diag.code}-${idx}`}
                        typographySlot="body-small"
                      >
                        {Diag.getWorkspaceImportDiagnosticText(t, diag.code)}
                      </UI.MyoxusText>
                    ))}
                  </UI.Stack>
                </UI.SettingsNotice>
              ) : null}

              {visibleDiagnostics.length > 0 ? (
                <UI.Accordion
                  data-testid="okf-import-diagnostics-accordion"
                  radius="md"
                  variant="contained"
                >
                  <UI.AccordionItem value="import-diagnostics">
                    <UI.AccordionControl>
                      <UI.MyoxusText typographySlot="body-small">
                        {requiresConfirmation
                          ? t[
                              "com.myoxus.workspace-import.diagnostics.changes"
                            ]()
                          : t["com.myoxus.workspace-import.diagnostics.notes"]({
                              count: numberFormat.format(
                                visibleDiagnostics.length,
                              ),
                            })}
                      </UI.MyoxusText>
                    </UI.AccordionControl>
                    <UI.AccordionPanel>
                      <UI.Stack gap="xs">
                        {visibleDiagnostics.map((diag, idx) => {
                          const detail = Diag.getWorkspaceImportDiagnosticText(
                            t,
                            diag.code,
                          );
                          const src = Imp.workspaceImportDiagnosticSourcePath(
                            diag.context,
                          );
                          return (
                            <UI.MyoxusText
                              key={`${diag.code}-${idx}`}
                              typographySlot="body-small"
                            >
                              {detail}
                              {src ? ` (${src})` : ""}
                            </UI.MyoxusText>
                          );
                        })}
                      </UI.Stack>
                    </UI.AccordionPanel>
                  </UI.AccordionItem>
                </UI.Accordion>
              ) : null}
            </UI.Stack>

            <UI.Divider />

            <UI.DialogFooterActions>
              {startOverButton}
              <UI.Button
                variant="primary"
                data-testid="okf-import-apply"
                prefix={<ImportIcon aria-hidden="true" />}
                loading={state.busy}
                disabled={state.busy || !preview.applyAllowed}
                onClick={() => void handleApply()}
              >
                {t["Import"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : record.status === "succeeded" ? (
          <UI.Stack gap="md" data-testid="okf-import-succeeded">
            <UI.SettingsNotice
              tone="success"
              title={t["com.myoxus.okf-bundle.import.succeeded-title"]()}
            >
              <UI.MyoxusText typographySlot="body-small">
                {t["com.myoxus.okf-bundle.import.succeeded-description"]()}
              </UI.MyoxusText>
            </UI.SettingsNotice>
            <UI.Divider />
            <UI.DialogFooterActions>
              <UI.Button
                variant="primary"
                data-testid="okf-import-done"
                onClick={() => setOpen(false)}
              >
                {t["com.myoxus.workspace-import.close"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : (
          <UI.Stack gap="md" data-testid="okf-import-failed">
            <UI.SettingsNotice
              tone="error"
              title={t["com.myoxus.workspace-import.error.generic"]()}
            >
              <UI.MyoxusText typographySlot="body-small">
                {record.errorMessage ||
                  t["com.myoxus.workspace-import.error.generic"]()}
              </UI.MyoxusText>
            </UI.SettingsNotice>
            <UI.Divider />
            <UI.DialogFooterActions>{startOverButton}</UI.DialogFooterActions>
          </UI.Stack>
        )}
      </UI.Stack>
    </UI.Modal>
  );
}
