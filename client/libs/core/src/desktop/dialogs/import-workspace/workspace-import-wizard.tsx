// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useMutation } from "@myoxus/core/components/hooks/use-mutation";
import { useQuery } from "@myoxus/core/components/hooks/use-query";
import type {
  DialogComponentProps,
  GLOBAL_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs";
import {
  type WorkspaceMetadata,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import * as GQL from "@myoxus/graphql";
import type { WorkspaceImportProjectionFragment } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  ArchiveIcon,
  BookPanelIcon,
  FolderIcon,
  LayersIcon,
  NotionIcon,
} from "@myoxus/icons";
import { useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";

import * as Diag from "./diagnostics";
import { parseOkfImportTargetPlan } from "../okf-bundle/okf-bundle-client";
import {
  OkfBundleFindingsAccordion,
  OkfBundleMetricStrip,
  OkfBundleValidationBadge,
} from "../okf-bundle/okf-bundle-summary";
import {
  workspaceImportSessionStore,
  type WorkspaceImportUploadRecovery,
} from "./session-store";
import * as Imp from "./workspace-import";

// Keep historical archive extensions here so active-path contracts and user
// archive pickers accept existing backup formats.
const WORKSPACE_IMPORT_ACCEPT =
  ".affine,.affine.zip,.bs.zip,.zip,.db,.myoxus,application/zip,application/x-sqlite3";
const OKF_BUNDLE_ACCEPT =
  ".okf.zip,.zip,.tar.gz,.tgz,application/zip,application/gzip,application/x-gzip";
const ZIP_ARCHIVE_ACCEPT = ".zip,application/zip";
const TERMINAL = new Set([
  "succeeded",
  "failed",
  "cancelled",
  "expired",
  "cleanup_required",
]);

type SourceKind =
  | "workspace-backup"
  | "obsidian-vault"
  | "okf-bundle"
  | "notion-workspace"
  | "confluence-space";
type UploadPhase = "idle" | "preparing" | "uploading" | "completing" | "error";

const SOURCE_FORMAT_BY_KIND: Record<
  SourceKind,
  GQL.WorkspaceImportSourceFormatInput | undefined
> = {
  "workspace-backup": undefined,
  "obsidian-vault": GQL.WorkspaceImportSourceFormatInput.ObsidianZip,
  "okf-bundle": GQL.WorkspaceImportSourceFormatInput.OkfBundle,
  "notion-workspace": GQL.WorkspaceImportSourceFormatInput.NotionZip,
  "confluence-space": GQL.WorkspaceImportSourceFormatInput.ConfluenceZip,
};

/**
 * Maps local upload phase and server `WorkspaceImport` status onto the 3-step
 * `UI.Stepper` index (`0 = Upload`, `1 = Preview`, `2 = Apply`, `3 = All done`).
 */
const stepIndex = (
  phase: UploadPhase,
  r?: WorkspaceImportProjectionFragment,
): number => {
  if (!r) {
    return phase === "completing" ? 1 : 0;
  }
  if (r.status === "succeeded") {
    return 3;
  }
  if (
    r.status === "previewed" ||
    r.status === "staged" ||
    (r.status === "queued" && r.queuedOperation === "preview") ||
    (r.status === "failed" && !r.preview)
  ) {
    return 1;
  }
  return 2;
};

function previewIconForFormat(format: string): ReactNode {
  switch (format) {
    case "okf_bundle":
      return <LayersIcon aria-hidden="true" />;
    case "obsidian_zip":
      return <FolderIcon aria-hidden="true" />;
    case "notion_zip":
      return <NotionIcon aria-hidden="true" />;
    case "confluence_zip":
      return <BookPanelIcon aria-hidden="true" />;
    default:
      return <ArchiveIcon aria-hidden="true" />;
  }
}

/**
 * Server-backed workspace import wizard built on Mantine `UI.Stepper` and
 * `UI.UploadTarget` over AGPL `workspace-import.ts`, `diagnostics.ts`, and `session-store.ts`.
 */
export function ImportWorkspaceDialog({
  close,
  returnFocusRef,
}: DialogComponentProps<GLOBAL_DIALOG_SCHEMA["import-workspace"]>) {
  const t = useI18n();
  const workspacesService = useService(WorkspacesService);
  const [open, setOpen] = useState(true);
  const abortRef = useRef<AbortController | null>(null);
  const uploadAttemptRef = useRef(0);
  const revalidatedTargetRef = useRef<string | null>(null);

  const [state, setState] = useState(() => ({
    importId: workspaceImportSessionStore.get()?.importId ?? null,
    source: "workspace-backup" as SourceKind,
    phase: "idle" as UploadPhase,
    progress: 0,
    accepted: false,
    hasError: false,
    busy: false,
  }));
  const patch = (next: Partial<typeof state>) =>
    setState((s) => ({ ...s, ...next }));
  const reset = () =>
    patch({
      importId: null,
      phase: "idle",
      progress: 0,
      accepted: false,
      hasError: false,
      busy: false,
    });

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
      refreshInterval: (d) =>
        Imp.isWorkspaceImportPollingStatus(d?.workspaceImport?.status)
          ? 750
          : 0,
    },
  );
  const record = query.data?.workspaceImport;
  const preview = record?.preview;
  const planFingerprint = preview?.planFingerprint;

  useEffect(
    () => () => {
      uploadAttemptRef.current += 1;
      abortRef.current?.abort();
    },
    [],
  );

  useEffect(() => {
    patch({ accepted: false });
  }, [planFingerprint]);

  useEffect(() => {
    if (
      record?.status === "succeeded" &&
      record.targetWorkspaceId &&
      revalidatedTargetRef.current !== record.targetWorkspaceId
    ) {
      revalidatedTargetRef.current = record.targetWorkspaceId;
      void workspacesService.list.waitForRevalidation().catch(() => {});
    }
  }, [record?.status, record?.targetWorkspaceId, workspacesService.list]);

  const queuePreview = async (workspaceImportId: string, attempt: number) => {
    const queued = await previewImport.trigger({ workspaceImportId });
    if (uploadAttemptRef.current !== attempt) return;
    await query.mutate({ workspaceImport: queued.previewWorkspaceImport });
  };

  const uploadPrepared = async (
    recovery: WorkspaceImportUploadRecovery,
    attempt: number,
  ) => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    patch({ phase: "uploading", progress: 35, hasError: false });
    await Imp.uploadWorkspaceImportParts(recovery.file, recovery.signedParts, {
      signal: ac.signal,
      onProgress: (done, total) => {
        if (uploadAttemptRef.current !== attempt) return;
        patch({
          phase: "uploading",
          progress: 35 + (total > 0 ? Math.round((done / total) * 50) : 0),
        });
      },
    });
    if (uploadAttemptRef.current !== attempt) return;
    patch({ phase: "completing", progress: 90 });
    const completed = await completeUpload.trigger({
      workspaceImportId: recovery.importId,
      sourceHash: recovery.prepared.sourceHash,
      sourceSizeBytes: recovery.prepared.sourceSizeBytes,
    });
    if (uploadAttemptRef.current !== attempt) return;
    await query.mutate(
      { workspaceImport: completed.completeWorkspaceImportUpload },
      { revalidate: false },
    );
    if (uploadAttemptRef.current !== attempt) return;
    workspaceImportSessionStore.clearUpload(recovery.importId);
    // Keep `phase: "completing"` while queueing preview so the retry UI never
    // flashes during normal progression and a superseded attempt cannot revive
    // a cancelled import.
    await queuePreview(recovery.importId, attempt);
    if (uploadAttemptRef.current !== attempt) return;
    patch({
      importId: recovery.importId,
      phase: "idle",
      progress: 100,
      hasError: false,
    });
  };

  const handleUpload = async (file: File) => {
    const attempt = ++uploadAttemptRef.current;
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    // Invalidate any prior session/preview/apply confirmation immediately when
    // replacing the candidate file so a failed replacement can never leave an
    // earlier validated archive actionable.
    workspaceImportSessionStore.clear();
    void query.mutate(undefined, { revalidate: false });
    patch({
      importId: null,
      phase: "preparing",
      progress: 0,
      accepted: false,
      hasError: false,
      busy: false,
    });
    try {
      const prepared = await Imp.prepareWorkspaceImport(file, {
        partSizeBytes: Imp.WORKSPACE_IMPORT_PART_BYTES,
        signal: ac.signal,
        onProgress: (done, total) => {
          if (uploadAttemptRef.current !== attempt) return;
          patch({
            phase: "preparing",
            progress: total > 0 ? Math.round((done / total) * 35) : 0,
          });
        },
      });
      if (uploadAttemptRef.current !== attempt) return;
      const { createWorkspaceImportUpload: upload } =
        await createUpload.trigger({
          sourceFormat: SOURCE_FORMAT_BY_KIND[state.source],
          sourceHash: prepared.sourceHash,
          sourceSizeBytes: prepared.sourceSizeBytes,
          parts: prepared.parts,
        });
      if (uploadAttemptRef.current !== attempt) return;
      if (upload.partSizeBytes !== Imp.WORKSPACE_IMPORT_PART_BYTES) {
        throw new Error("Workspace import upload contract mismatch");
      }
      const recovery: WorkspaceImportUploadRecovery = {
        file,
        importId: upload.workspaceImportId,
        prepared,
        signedParts: upload.parts,
      };
      workspaceImportSessionStore.set({
        importId: upload.workspaceImportId,
        upload: recovery,
      });
      patch({ importId: upload.workspaceImportId });
      await uploadPrepared(recovery, attempt);
    } catch (err) {
      if (uploadAttemptRef.current !== attempt) return;
      if (err instanceof DOMException && err.name === "AbortError") {
        reset();
      } else {
        const hasPersistedImport = Boolean(
          workspaceImportSessionStore.get()?.importId,
        );
        patch({
          busy: false,
          accepted: false,
          phase: hasPersistedImport ? "idle" : "error",
          hasError: true,
        });
      }
    }
  };

  const resumeUpload = async () => {
    const recovery = workspaceImportSessionStore.get()?.upload;
    if (!recovery) return;
    const attempt = ++uploadAttemptRef.current;
    try {
      await uploadPrepared(recovery, attempt);
    } catch (err) {
      if (uploadAttemptRef.current !== attempt) return;
      if (err instanceof DOMException && err.name === "AbortError") {
        patch({ phase: "idle" });
      } else {
        patch({ busy: false, phase: "idle", hasError: true });
      }
    }
  };

  const handleOperation = async (fn: () => Promise<unknown>) => {
    if (state.busy) return;
    patch({ busy: true, hasError: false });
    try {
      await fn();
      patch({ busy: false });
    } catch {
      patch({ busy: false, hasError: true });
    }
  };

  const runJob = async (
    fn: () => Promise<WorkspaceImportProjectionFragment>,
    clearAccepted = false,
  ) => {
    if (!state.importId || state.busy) return;
    patch({ busy: true, hasError: false });
    try {
      await query.mutate({ workspaceImport: await fn() });
      patch({ busy: false });
    } catch {
      patch({
        busy: false,
        hasError: true,
        ...(clearAccepted ? { accepted: false } : {}),
      });
    }
  };

  const handleStartOver = async () => {
    uploadAttemptRef.current += 1;
    abortRef.current?.abort();
    if (state.importId && record && !TERMINAL.has(record.status)) {
      patch({ busy: true, hasError: false });
      try {
        await cancelImport.trigger({ workspaceImportId: state.importId });
      } catch {
        patch({ busy: false, hasError: true });
        return;
      }
    }
    workspaceImportSessionStore.clear();
    void query.mutate(undefined, { revalidate: false });
    reset();
  };

  const handleOpen = async () => {
    const targetId = record?.targetWorkspaceId;
    if (!targetId) return;
    patch({ busy: true, hasError: false });
    try {
      await workspacesService.list.waitForRevalidation();
      const found = workspacesService.list.workspaces$.value.find(
        (w) => w.id === targetId,
      );
      const workspace: WorkspaceMetadata = found ?? {
        id: targetId,
        flavour: "myoxus-cloud",
      };
      workspaceImportSessionStore.clear();
      setOpen(false);
      close({ workspace });
    } finally {
      patch({ busy: false });
    }
  };

  const localBusy =
    state.phase === "preparing" ||
    state.phase === "uploading" ||
    state.phase === "completing";
  const uploadRecovery = workspaceImportSessionStore.get()?.upload;
  const needsConfirm = Diag.workspaceImportRequiresConfirmation(preview);
  const blocking =
    preview?.diagnostics.filter((d) => d.severity === "blocking") ?? [];
  const locale =
    typeof t.language === "string" && t.language.trim()
      ? t.language
      : undefined;
  const numberFormat = useMemo(() => new Intl.NumberFormat(locale), [locale]);
  const percentFormat = useMemo(
    () => new Intl.NumberFormat(locale, { style: "percent" }),
    [locale],
  );
  const activeProgressValue = localBusy
    ? state.progress
    : record
      ? Imp.workspaceImportProgress(
          record.progressCurrent,
          record.progressTotal,
        )
      : state.progress;
  const errorText = record?.errorCode
    ? Diag.getWorkspaceImportDiagnosticText(t, record.errorCode)
    : t["com.myoxus.workspace-import.error.generic"]();

  const startOver = (
    <UI.Button
      variant="secondary"
      data-testid="workspace-import-start-over"
      disabled={state.busy}
      onClick={() => void handleStartOver()}
    >
      {t["com.myoxus.workspace-import.start-over"]()}
    </UI.Button>
  );

  const status = record?.status;
  const terminalMeta =
    status === "succeeded"
      ? {
          tone: "success" as const,
          title: t["com.myoxus.workspace-import.success-title"](),
          body: t["com.myoxus.workspace-import.success-description"](),
        }
      : status === "cleanup_required"
        ? {
            tone: "warning" as const,
            title: t["com.myoxus.workspace-import.cleanup-title"](),
            body: t["com.myoxus.workspace-import.cleanup-description"](),
          }
        : {
            tone: "warning" as const,
            title:
              t[
                status === "cancelled"
                  ? "com.myoxus.workspace-import.cancelled"
                  : "com.myoxus.import.status.failed.title"
              ](),
            body:
              record?.errorMessage ||
              t["com.myoxus.workspace-import.error.generic"](),
          };

  const sourceCards: Array<{
    value: SourceKind;
    label: string;
    testId: string;
    icon: ReactNode;
    accept: string;
    uploadTitle: string;
    uploadDescription: string;
  }> = [
    {
      value: "workspace-backup",
      label: t["com.myoxus.workspace-import.source.workspace-backup"](),
      testId: "workspace-import-source-workspace-backup",
      icon: <ArchiveIcon aria-hidden="true" />,
      accept: WORKSPACE_IMPORT_ACCEPT,
      uploadTitle: t["com.myoxus.workspace-import.upload-title"](),
      uploadDescription: t["com.myoxus.workspace-import.upload-description"](),
    },
    {
      value: "obsidian-vault",
      label: t["com.myoxus.workspace-import.source.obsidian-vault"](),
      testId: "workspace-import-source-obsidian-vault",
      icon: <FolderIcon aria-hidden="true" />,
      accept: ZIP_ARCHIVE_ACCEPT,
      uploadTitle: t["com.myoxus.workspace-import.upload-vault-title"](),
      uploadDescription:
        t["com.myoxus.workspace-import.upload-vault-description"](),
    },
    {
      value: "okf-bundle",
      label: t["com.myoxus.workspace-import.source.okf-bundle"](),
      testId: "workspace-import-source-okf-bundle",
      icon: <LayersIcon aria-hidden="true" />,
      accept: OKF_BUNDLE_ACCEPT,
      uploadTitle: t["com.myoxus.okf-bundle.import.upload-title"](),
      uploadDescription: t["com.myoxus.okf-bundle.import.upload-description"](),
    },
    {
      value: "notion-workspace",
      label: t["com.myoxus.workspace-import.source.notion-workspace"](),
      testId: "workspace-import-source-notion-workspace",
      icon: <NotionIcon aria-hidden="true" />,
      accept: ZIP_ARCHIVE_ACCEPT,
      uploadTitle: t["com.myoxus.workspace-import.upload-notion-title"](),
      uploadDescription:
        t["com.myoxus.workspace-import.upload-notion-description"](),
    },
    {
      value: "confluence-space",
      label: t["com.myoxus.workspace-import.source.confluence-space"](),
      testId: "workspace-import-source-confluence-space",
      icon: <BookPanelIcon aria-hidden="true" />,
      accept: ZIP_ARCHIVE_ACCEPT,
      uploadTitle: t["com.myoxus.workspace-import.upload-confluence-title"](),
      uploadDescription:
        t["com.myoxus.workspace-import.upload-confluence-description"](),
    },
  ];
  const selectedSourceCard =
    sourceCards.find((card) => card.value === state.source) ?? sourceCards[0];

  return (
    <UI.Modal
      open={open}
      width="lg"
      scrollable
      persistent={localBusy}
      withoutCloseButton={localBusy}
      returnFocusRef={returnFocusRef}
      title={t["com.myoxus.cmdk.import-workspace"]()}
      description={t["com.myoxus.workspace-import.description"]()}
      onOpenChange={(next) => {
        if (!next && !localBusy) setOpen(false);
      }}
      onEscape={(event) => {
        event.stopPropagation();
        if (!localBusy) setOpen(false);
      }}
      onExitTransitionEnd={() => close()}
      contentOptions={{
        "aria-label": t["com.myoxus.cmdk.import-workspace"](),
        ["data-testid" as string]: open ? "workspace-import-dialog" : undefined,
      }}
    >
      <UI.Stack gap="md">
        <UI.Stepper
          active={stepIndex(state.phase, record)}
          ariaLabel={t["com.myoxus.cmdk.import-workspace"]()}
        >
          <UI.StepperStep label={t["Upload"]()} />
          <UI.StepperStep
            label={t["com.myoxus.editCollection.rules.preview"]()}
          />
          <UI.StepperStep label={t["Apply"]()} />
        </UI.Stepper>

        <UI.Divider />

        {state.hasError && !query.error ? (
          <UI.SettingsNotice tone="error">
            <UI.MyoxusText typographySlot="body-small">
              {t["com.myoxus.workspace-import.error.generic"]()}
            </UI.MyoxusText>
          </UI.SettingsNotice>
        ) : null}

        {!state.importId &&
        (state.phase === "idle" || state.phase === "error") ? (
          <UI.Stack gap="md">
            <UI.RadioCardGroup
              label={t["com.myoxus.workspace-import.source.label"]()}
              value={state.source}
              onChange={(val) =>
                patch({
                  source: val as SourceKind,
                  phase: "idle",
                  accepted: false,
                  hasError: false,
                })
              }
            >
              <UI.SelectionCardGrid columns={2} mt="xs">
                {sourceCards.map((card) => (
                  <UI.RadioCard
                    key={card.value}
                    density="compact"
                    value={card.value}
                    selected={state.source === card.value}
                    data-testid={card.testId}
                  >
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
                          {card.icon}
                        </UI.ThemeIcon>
                        <UI.MyoxusText lineClamp={2} typographySlot="nav">
                          {card.label}
                        </UI.MyoxusText>
                      </UI.Group>
                      <UI.RadioCardIndicator />
                    </UI.Group>
                  </UI.RadioCard>
                ))}
              </UI.SelectionCardGrid>
            </UI.RadioCardGroup>
            <UI.UploadTarget
              accept={selectedSourceCard.accept}
              title={selectedSourceCard.uploadTitle}
              description={selectedSourceCard.uploadDescription}
              pickLabel={t["com.myoxus.workspace-import.choose-file"]()}
              data-testid="workspace-import-upload"
              onFile={(file) => void handleUpload(file)}
            />
            <UI.Divider />
            <UI.DialogFooterActions>
              <UI.Button variant="secondary" onClick={() => setOpen(false)}>
                {t["Cancel"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : state.importId && query.error ? (
          <UI.Stack gap="md">
            <UI.SettingsNotice tone="error">
              <UI.MyoxusText typographySlot="body-small">
                {errorText}
              </UI.MyoxusText>
            </UI.SettingsNotice>
            <UI.Divider />
            <UI.DialogFooterActions>
              {startOver}
              <UI.Button
                variant="primary"
                disabled={state.busy}
                onClick={() => void handleOperation(() => query.mutate())}
              >
                {t["Retry"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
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
        ) : record?.status === "staged" ? (
          uploadRecovery ? (
            <UI.Stack gap="md">
              <UI.SettingsNotice
                title={t["com.myoxus.workspace-import.resume-title"]()}
              >
                <UI.MyoxusText typographySlot="body-small">
                  {t["com.myoxus.workspace-import.resume-description"]()}
                </UI.MyoxusText>
              </UI.SettingsNotice>
              <UI.Divider />
              <UI.DialogFooterActions>
                {startOver}
                <UI.Button
                  variant="primary"
                  disabled={state.busy}
                  onClick={() => void resumeUpload()}
                >
                  {t["com.myoxus.workspace-import.resume"]()}
                </UI.Button>
              </UI.DialogFooterActions>
            </UI.Stack>
          ) : (
            <UI.Stack gap="md">
              <UI.SettingsNotice
                title={t["com.myoxus.workspace-import.preview-retry-title"]()}
              >
                <UI.MyoxusText typographySlot="body-small">
                  {t["com.myoxus.workspace-import.preview-retry-description"]()}
                </UI.MyoxusText>
              </UI.SettingsNotice>
              <UI.Divider />
              <UI.DialogFooterActions>
                {startOver}
                <UI.Button
                  variant="primary"
                  disabled={previewImport.isMutating || state.busy}
                  onClick={() =>
                    void runJob(
                      async () =>
                        (
                          await previewImport.trigger({
                            workspaceImportId: state.importId!,
                          })
                        ).previewWorkspaceImport,
                    )
                  }
                >
                  {t["Retry"]()}
                </UI.Button>
              </UI.DialogFooterActions>
            </UI.Stack>
          )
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
                      ? t["com.myoxus.workspace-import.applying"]()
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
                data-testid="workspace-import-cancel"
                disabled={
                  state.busy ||
                  cancelImport.isMutating ||
                  Boolean(record?.cancelRequested)
                }
                onClick={() =>
                  void runJob(
                    async () =>
                      (
                        await cancelImport.trigger({
                          workspaceImportId: state.importId!,
                        })
                      ).cancelWorkspaceImport,
                  )
                }
              >
                {t["Cancel"]()}
              </UI.Button>
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : record.status === "previewed" && preview ? (
          (() => {
            const okfPlan = parseOkfImportTargetPlan(preview.targetPlan.okf);
            const okfFindings = okfPlan?.validation?.findings ?? [];
            const visibleDiagnostics =
              Diag.filterWorkspaceImportPreviewDiagnostics(preview, okfPlan);
            const metricItems = okfPlan
              ? [
                  {
                    id: "concepts",
                    label: t["com.myoxus.okf-bundle.count.concepts"](),
                    value: okfPlan.conceptCount ?? preview.counts.documents,
                  },
                  {
                    id: "overviews",
                    label: t["com.myoxus.okf-bundle.count.overviews"](),
                    value: okfPlan.overviewCount ?? 0,
                  },
                  {
                    id: "assets",
                    label: t["com.myoxus.workspace-import.count.assets"](),
                    value: preview.counts.assets,
                  },
                  {
                    id: "skipped-logs",
                    label: t["com.myoxus.okf-bundle.count.skipped-logs"](),
                    value: okfPlan.skippedLogCount ?? 0,
                  },
                ]
              : preview.detectedFormat === "notion_zip"
                ? [
                    {
                      id: "documents",
                      label: t["Documents"](),
                      value: preview.counts.documents,
                    },
                    {
                      id: "databases",
                      label: t["com.myoxus.database.index.title"](),
                      value: preview.counts.databases,
                    },
                    {
                      id: "rows",
                      label: t["com.myoxus.workspace-import.count.rows"](),
                      value: preview.counts.rows,
                    },
                    {
                      id: "assets",
                      label: t["com.myoxus.workspace-import.count.assets"](),
                      value: preview.counts.assets,
                    },
                  ]
                : preview.detectedFormat === "confluence_zip"
                  ? [
                      {
                        id: "documents",
                        label: t["Documents"](),
                        value: preview.counts.documents,
                      },
                      {
                        id: "assets",
                        label: t["com.myoxus.workspace-import.count.assets"](),
                        value: preview.counts.assets,
                      },
                    ]
                  : [
                      {
                        id: "documents",
                        label: t["Documents"](),
                        value: preview.counts.documents,
                      },
                      {
                        id: "assets",
                        label: t["com.myoxus.workspace-import.count.assets"](),
                        value: preview.counts.assets,
                      },
                      {
                        id: "fields",
                        label: t["com.myoxus.workspace-import.count.fields"](),
                        value: preview.counts.fields,
                      },
                      {
                        id: "views",
                        label: t["com.myoxus.workspace-import.count.views"](),
                        value: preview.counts.views,
                      },
                    ];

            return (
              <UI.Stack gap="md" data-testid="workspace-import-preview">
                <UI.Stack gap="sm">
                  <UI.Card withBorder padding="md">
                    <UI.Stack gap="sm">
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
                            {previewIconForFormat(preview.detectedFormat)}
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
                              warningCount={
                                okfPlan.validation.warningCount ?? 0
                              }
                              infoCount={okfPlan.validation.infoCount ?? 0}
                              findingCount={okfFindings.length}
                              testId="workspace-import-okf-validation-badge"
                            />
                          ) : null}
                        </UI.Group>
                      </UI.Group>

                      <UI.Divider />

                      <OkfBundleMetricStrip
                        columns={
                          preview.detectedFormat === "confluence_zip" ? 2 : 4
                        }
                        items={metricItems}
                      />
                    </UI.Stack>
                  </UI.Card>

                  <OkfBundleFindingsAccordion
                    findings={okfFindings}
                    itemValue="okf-findings"
                    testId="workspace-import-okf-findings-accordion"
                  />

                  {blocking.length > 0 && (
                    <UI.SettingsNotice
                      tone="error"
                      title={t["com.myoxus.workspace-import.preview-blocked"]()}
                    >
                      <UI.Stack gap="2xs">
                        {blocking.map((d, i) => (
                          <UI.MyoxusText
                            key={`${d.code}-${i}`}
                            typographySlot="body-small"
                          >
                            {Diag.getWorkspaceImportDiagnosticText(t, d.code)}
                          </UI.MyoxusText>
                        ))}
                      </UI.Stack>
                    </UI.SettingsNotice>
                  )}

                  {visibleDiagnostics.length > 0 && (
                    <UI.Accordion
                      data-testid="workspace-import-diagnostics-accordion"
                      radius="md"
                      variant="contained"
                    >
                      <UI.AccordionItem value="diagnostics">
                        <UI.AccordionControl>
                          <UI.MyoxusText typographySlot="body-small">
                            {needsConfirm
                              ? t[
                                  "com.myoxus.workspace-import.diagnostics.changes"
                                ]()
                              : t[
                                  "com.myoxus.workspace-import.diagnostics.notes"
                                ]({
                                  count: numberFormat.format(
                                    visibleDiagnostics.length,
                                  ),
                                })}
                          </UI.MyoxusText>
                        </UI.AccordionControl>
                        <UI.AccordionPanel>
                          <UI.Stack gap="xs">
                            {visibleDiagnostics.map((d, i) => {
                              const title =
                                Diag.getWorkspaceImportDiagnosticTitle(
                                  t,
                                  d.code,
                                );
                              const detail =
                                Diag.getWorkspaceImportDiagnosticText(
                                  t,
                                  d.code,
                                );
                              const src =
                                Imp.workspaceImportDiagnosticSourcePath(
                                  d.context,
                                );
                              const suffix = src ? ` (${src})` : "";
                              return (
                                <UI.Stack key={`${d.code}-${i}`} gap="2xs">
                                  <UI.MyoxusText typographySlot="body-small">
                                    {title}
                                    {title === detail ? suffix : ""}
                                  </UI.MyoxusText>
                                  {title !== detail && (
                                    <UI.MyoxusText
                                      typographySlot="caption"
                                      tone="secondary"
                                    >
                                      {detail}
                                      {suffix}
                                    </UI.MyoxusText>
                                  )}
                                </UI.Stack>
                              );
                            })}
                          </UI.Stack>
                        </UI.AccordionPanel>
                      </UI.AccordionItem>
                    </UI.Accordion>
                  )}

                  {needsConfirm && preview.applyAllowed ? (
                    <UI.Checkbox
                      data-testid="workspace-import-confirm-changes"
                      checked={state.accepted}
                      label={t["com.myoxus.workspace-import.confirm-changes"]()}
                      onChange={(_e, checked) => patch({ accepted: checked })}
                    />
                  ) : null}
                </UI.Stack>

                <UI.Divider />

                <UI.DialogFooterActions>
                  {startOver}
                  <UI.Button
                    variant="primary"
                    data-testid="workspace-import-apply"
                    disabled={
                      state.busy ||
                      !preview.applyAllowed ||
                      (needsConfirm && !state.accepted)
                    }
                    onClick={() =>
                      void runJob(
                        async () =>
                          (
                            await applyImport.trigger({
                              workspaceImportId: state.importId!,
                            })
                          ).applyWorkspaceImport,
                        true,
                      )
                    }
                  >
                    {t["com.myoxus.workspace-import.apply"]()}
                  </UI.Button>
                </UI.DialogFooterActions>
              </UI.Stack>
            );
          })()
        ) : (
          <UI.Stack gap="md">
            <UI.SettingsNotice
              tone={terminalMeta.tone}
              title={terminalMeta.title}
            >
              {terminalMeta.body ? (
                <UI.MyoxusText typographySlot="body-small">
                  {terminalMeta.body}
                </UI.MyoxusText>
              ) : null}
            </UI.SettingsNotice>
            <UI.Divider />
            <UI.DialogFooterActions>
              {record.status === "succeeded" ? (
                <UI.Button
                  data-testid="workspace-import-open"
                  variant="primary"
                  disabled={state.busy}
                  onClick={() => void handleOpen()}
                >
                  {t["com.myoxus.workspace-import.open"]()}
                </UI.Button>
              ) : record.status === "cleanup_required" ? (
                <UI.Button variant="secondary" onClick={() => setOpen(false)}>
                  {t["com.myoxus.workspace-import.close"]()}
                </UI.Button>
              ) : (
                startOver
              )}
            </UI.DialogFooterActions>
          </UI.Stack>
        )}
      </UI.Stack>
    </UI.Modal>
  );
}
