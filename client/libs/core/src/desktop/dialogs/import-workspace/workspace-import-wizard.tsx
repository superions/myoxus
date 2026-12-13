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
import { useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useEffect, useRef, useState } from "react";

import * as Diag from "./diagnostics";
import { parseOkfImportTargetPlan } from "../okf-bundle/okf-bundle-client";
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
const TERMINAL = new Set([
  "succeeded",
  "failed",
  "cancelled",
  "expired",
  "cleanup_required",
]);

type SourceKind = "workspace-backup" | "obsidian-vault" | "okf-bundle";
type UploadPhase = "idle" | "preparing" | "uploading" | "completing" | "error";

const stepIndex = (
  phase: UploadPhase,
  r?: WorkspaceImportProjectionFragment,
) =>
  !r
    ? phase === "idle"
      ? 0
      : 1
    : r.status === "previewed" ||
        r.status === "staged" ||
        (r.status === "queued" && r.queuedOperation === "preview")
      ? 1
      : 2;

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

  useEffect(() => () => abortRef.current?.abort(), []);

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

  const queuePreview = async (workspaceImportId: string) => {
    const queued = await previewImport.trigger({ workspaceImportId });
    await query.mutate({ workspaceImport: queued.previewWorkspaceImport });
  };

  const uploadPrepared = async (recovery: WorkspaceImportUploadRecovery) => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    patch({ phase: "uploading", progress: 35, hasError: false });
    await Imp.uploadWorkspaceImportParts(recovery.file, recovery.signedParts, {
      signal: ac.signal,
      onProgress: (done, total) =>
        patch({
          phase: "uploading",
          progress: 35 + (total > 0 ? Math.round((done / total) * 50) : 0),
        }),
    });
    patch({ phase: "completing", progress: 90 });
    const completed = await completeUpload.trigger({
      workspaceImportId: recovery.importId,
      sourceHash: recovery.prepared.sourceHash,
      sourceSizeBytes: recovery.prepared.sourceSizeBytes,
    });
    await query.mutate(
      { workspaceImport: completed.completeWorkspaceImportUpload },
      { revalidate: false },
    );
    workspaceImportSessionStore.clearUpload(recovery.importId);
    patch({
      importId: recovery.importId,
      phase: "idle",
      progress: 100,
      hasError: false,
    });
    await queuePreview(recovery.importId);
  };

  const handleUpload = async (file: File) => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    patch({ phase: "preparing", progress: 0, hasError: false });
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
      const { createWorkspaceImportUpload: upload } =
        await createUpload.trigger({
          sourceFormat:
            state.source === "obsidian-vault"
              ? GQL.WorkspaceImportSourceFormatInput.ObsidianZip
              : state.source === "okf-bundle"
                ? GQL.WorkspaceImportSourceFormatInput.OkfBundle
                : undefined,
          sourceHash: prepared.sourceHash,
          sourceSizeBytes: prepared.sourceSizeBytes,
          parts: prepared.parts,
        });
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
      await uploadPrepared(recovery);
    } catch (err) {
      if (err instanceof DOMException && err.name === "AbortError") {
        reset();
      } else {
        const hasPersistedImport = Boolean(
          workspaceImportSessionStore.get()?.importId,
        );
        patch({
          busy: false,
          phase: hasPersistedImport ? "idle" : "error",
          hasError: true,
        });
      }
    }
  };

  const resumeUpload = async () => {
    const recovery = workspaceImportSessionStore.get()?.upload;
    if (!recovery) return;
    try {
      await uploadPrepared(recovery);
    } catch (err) {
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
  const errorText = record?.errorCode
    ? Diag.getWorkspaceImportDiagnosticText(t, record.errorCode)
    : t["com.myoxus.workspace-import.error.generic"]();

  const startOver = (
    <UI.Button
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

  return (
    <UI.Modal
      open={open}
      width="lg"
      scrollable
      persistent={localBusy}
      withoutCloseButton={localBusy}
      returnFocusRef={returnFocusRef}
      title={t["com.myoxus.cmdk.import-workspace"]()}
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

        {state.hasError && !query.error ? (
          <UI.SettingsNotice tone="error">
            <UI.MyoxusText>
              {t["com.myoxus.workspace-import.error.generic"]()}
            </UI.MyoxusText>
          </UI.SettingsNotice>
        ) : null}

        {!state.importId && state.phase === "idle" ? (
          <UI.Stack gap="sm">
            <UI.RadioGroup
              items={[
                {
                  value: "workspace-backup",
                  label:
                    t["com.myoxus.workspace-import.source.workspace-backup"](),
                  testId: "workspace-import-source-workspace-backup",
                },
                {
                  value: "obsidian-vault",
                  label:
                    t["com.myoxus.workspace-import.source.obsidian-vault"](),
                  testId: "workspace-import-source-obsidian-vault",
                },
                {
                  value: "okf-bundle",
                  label: t["com.myoxus.workspace-import.source.okf-bundle"](),
                  testId: "workspace-import-source-okf-bundle",
                },
              ]}
              value={state.source}
              onChange={(val) => patch({ source: val as SourceKind })}
            />
            <UI.UploadTarget
              accept={
                state.source === "okf-bundle"
                  ? OKF_BUNDLE_ACCEPT
                  : WORKSPACE_IMPORT_ACCEPT
              }
              title={
                state.source === "okf-bundle"
                  ? t["com.myoxus.okf-bundle.import.upload-title"]()
                  : state.source === "obsidian-vault"
                    ? t["com.myoxus.workspace-import.upload-vault-title"]()
                    : t["com.myoxus.workspace-import.upload-title"]()
              }
              description={
                state.source === "okf-bundle"
                  ? t["com.myoxus.okf-bundle.import.upload-description"]()
                  : state.source === "obsidian-vault"
                    ? t[
                        "com.myoxus.workspace-import.upload-vault-description"
                      ]()
                    : t["com.myoxus.workspace-import.upload-description"]()
              }
              pickLabel={t["com.myoxus.workspace-import.choose-file"]()}
              data-testid="workspace-import-upload"
              onFile={(file) => void handleUpload(file)}
            />
          </UI.Stack>
        ) : !state.importId && state.phase === "error" ? (
          <UI.DialogFooterActions>{startOver}</UI.DialogFooterActions>
        ) : state.importId && query.error ? (
          <UI.Stack gap="sm">
            <UI.SettingsNotice tone="error">
              <UI.MyoxusText>{errorText}</UI.MyoxusText>
            </UI.SettingsNotice>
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
          <UI.Stack gap="sm">
            <UI.MyoxusText>
              {state.phase === "preparing"
                ? t["com.myoxus.workspace-import.preparing"]()
                : t["com.myoxus.workspace-import.uploading"]()}
            </UI.MyoxusText>
            <UI.Progress value={state.progress} />
          </UI.Stack>
        ) : record?.status === "staged" ? (
          uploadRecovery ? (
            <UI.Stack gap="sm">
              <UI.SettingsNotice
                title={t["com.myoxus.workspace-import.resume-title"]()}
              >
                <UI.MyoxusText>
                  {t["com.myoxus.workspace-import.resume-description"]()}
                </UI.MyoxusText>
              </UI.SettingsNotice>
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
            <UI.Stack gap="sm">
              <UI.SettingsNotice
                title={t["com.myoxus.workspace-import.preview-retry-title"]()}
              >
                <UI.MyoxusText>
                  {t["com.myoxus.workspace-import.preview-retry-description"]()}
                </UI.MyoxusText>
              </UI.SettingsNotice>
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
          <UI.Stack gap="sm">
            <UI.MyoxusText>
              {record?.queuedOperation === "apply"
                ? t["com.myoxus.workspace-import.applying"]()
                : t["com.myoxus.workspace-import.previewing"]()}
            </UI.MyoxusText>
            <UI.Progress
              value={
                record
                  ? Imp.workspaceImportProgress(
                      record.progressCurrent,
                      record.progressTotal,
                    )
                  : state.progress
              }
            />
            <UI.DialogFooterActions>
              <UI.Button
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
            return (
              <UI.Stack gap="sm">
                <UI.Group justify="space-between">
                  <UI.MyoxusTitle order={5}>
                    {okfPlan?.bundleTitle || preview.proposedWorkspaceTitle}
                  </UI.MyoxusTitle>
                  <UI.Badge>
                    {Diag.getWorkspaceImportFormatText(
                      t,
                      preview.detectedFormat,
                    )}
                  </UI.Badge>
                </UI.Group>
                <UI.StatGrid>
                  <UI.SimpleGrid cols={4}>
                    {okfPlan ? (
                      <>
                        <UI.StatCell
                          label={t["com.myoxus.okf-bundle.count.concepts"]()}
                          value={
                            okfPlan.conceptCount ?? preview.counts.documents
                          }
                        />
                        <UI.StatCell
                          label={t["com.myoxus.okf-bundle.count.overviews"]()}
                          value={okfPlan.overviewCount ?? 0}
                        />
                        <UI.StatCell
                          label={t[
                            "com.myoxus.workspace-import.count.assets"
                          ]()}
                          value={preview.counts.assets}
                        />
                        <UI.StatCell
                          label={t[
                            "com.myoxus.okf-bundle.count.skipped-logs"
                          ]()}
                          value={okfPlan.skippedLogCount ?? 0}
                        />
                      </>
                    ) : (
                      <>
                        <UI.StatCell
                          label={t["Documents"]()}
                          value={preview.counts.documents}
                        />
                        <UI.StatCell
                          label={t[
                            "com.myoxus.workspace-import.count.assets"
                          ]()}
                          value={preview.counts.assets}
                        />
                        <UI.StatCell
                          label={t[
                            "com.myoxus.workspace-import.count.fields"
                          ]()}
                          value={preview.counts.fields}
                        />
                        <UI.StatCell
                          label={t["com.myoxus.workspace-import.count.views"]()}
                          value={preview.counts.views}
                        />
                      </>
                    )}
                  </UI.SimpleGrid>
                </UI.StatGrid>

                {okfFindings.length > 0 ? (
                  <UI.Accordion>
                    <UI.AccordionItem value="okf-findings">
                      <UI.AccordionControl>
                        {t["com.myoxus.okf-bundle.validation.findings"]({
                          count: new Intl.NumberFormat(t.language).format(
                            okfFindings.length,
                          ),
                        })}
                      </UI.AccordionControl>
                      <UI.AccordionPanel>
                        <UI.Stack gap="xs">
                          {okfFindings.map((finding, idx) => (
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
                              <UI.MyoxusText typographySlot="body-small">
                                {finding.message} ({finding.path})
                              </UI.MyoxusText>
                            </UI.Group>
                          ))}
                        </UI.Stack>
                      </UI.AccordionPanel>
                    </UI.AccordionItem>
                  </UI.Accordion>
                ) : null}

                {blocking.length > 0 && (
                  <UI.SettingsNotice
                    tone="error"
                    title={t["com.myoxus.workspace-import.preview-blocked"]()}
                  >
                    {blocking.map((d, i) => (
                      <UI.MyoxusText key={`${d.code}-${i}`}>
                        {Diag.getWorkspaceImportDiagnosticText(t, d.code)}
                      </UI.MyoxusText>
                    ))}
                  </UI.SettingsNotice>
                )}

                {preview.diagnostics.length > 0 && (
                  <UI.Accordion>
                    <UI.AccordionItem value="diagnostics">
                      <UI.AccordionControl>
                        {t["com.myoxus.workspace-import.diagnostics.changes"]()}
                      </UI.AccordionControl>
                      <UI.AccordionPanel>
                        <UI.Stack gap="xs">
                          {preview.diagnostics.map((d, i) => {
                            const title =
                              Diag.getWorkspaceImportDiagnosticTitle(t, d.code);
                            const detail =
                              Diag.getWorkspaceImportDiagnosticText(t, d.code);
                            const src = Imp.workspaceImportDiagnosticSourcePath(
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
          <UI.Stack gap="sm">
            <UI.SettingsNotice
              tone={terminalMeta.tone}
              title={terminalMeta.title}
            >
              {terminalMeta.body ? (
                <UI.MyoxusText>{terminalMeta.body}</UI.MyoxusText>
              ) : null}
            </UI.SettingsNotice>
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
