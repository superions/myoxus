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
import {
  applyWorkspaceImportMutation,
  cancelWorkspaceImportMutation,
  completeWorkspaceImportUploadMutation,
  createWorkspaceImportUploadMutation,
  previewWorkspaceImportMutation,
  type WorkspaceImportProjectionFragment,
  workspaceImportQuery,
  WorkspaceImportSourceFormatInput,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useService } from "@myoxus/infra";
import {
  Accordion,
  AccordionControl,
  AccordionItem,
  AccordionPanel,
  Badge,
  Button,
  Checkbox,
  DialogFooterActions,
  Group,
  Modal,
  MyoxusText,
  MyoxusTitle,
  Progress,
  RadioGroup,
  SettingsNotice,
  SimpleGrid,
  Stack,
  StatCell,
  StatGrid,
  Stepper,
  StepperStep,
  UploadTarget,
} from "@myoxus/ui-facade";
import { useEffect, useRef, useState } from "react";

import {
  getWorkspaceImportDiagnosticText,
  getWorkspaceImportDiagnosticTitle,
  getWorkspaceImportFormatText,
  workspaceImportRequiresConfirmation,
} from "./diagnostics";
import { workspaceImportSessionStore } from "./session-store";
import {
  isWorkspaceImportPollingStatus,
  prepareWorkspaceImport,
  uploadWorkspaceImportParts,
  WORKSPACE_IMPORT_PART_BYTES,
  workspaceImportDiagnosticSourcePath,
  workspaceImportProgress,
} from "./workspace-import";

// Keep historical archive extensions here so active-path contracts and user
// archive pickers accept existing backup formats.
const WORKSPACE_IMPORT_ACCEPT =
  ".affine,.affine.zip,.bs.zip,.zip,.db,.myoxus,application/zip,application/x-sqlite3";
const TERMINAL = new Set([
  "succeeded",
  "failed",
  "cancelled",
  "expired",
  "cleanup_required",
]);

type SourceKind = "workspace-backup" | "obsidian-vault";
type UploadPhase = "idle" | "preparing" | "uploading" | "completing" | "error";

const stepIndex = (
  phase: UploadPhase,
  record?: WorkspaceImportProjectionFragment,
) =>
  !record
    ? phase === "idle"
      ? 0
      : 1
    : record.status === "previewed" ||
        record.status === "staged" ||
        (record.status === "queued" && record.queuedOperation === "preview")
      ? 1
      : 2;

/**
 * Server-backed workspace import wizard built on Mantine `Stepper` and
 * `UploadTarget` over AGPL `workspace-import.ts`, `diagnostics.ts`, and `session-store.ts`.
 */
export function ImportWorkspaceDialog({
  close,
  returnFocusRef,
}: DialogComponentProps<GLOBAL_DIALOG_SCHEMA["import-workspace"]>) {
  const t = useI18n();
  const workspacesService = useService(WorkspacesService);
  const [open, setOpen] = useState(true);
  const abortRef = useRef<AbortController | null>(null);
  const pendingCloseRef = useRef<{ workspace: WorkspaceMetadata } | undefined>(
    undefined,
  );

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
    mutation: createWorkspaceImportUploadMutation,
  });
  const completeUpload = useMutation({
    mutation: completeWorkspaceImportUploadMutation,
  });
  const previewImport = useMutation({
    mutation: previewWorkspaceImportMutation,
  });
  const applyImport = useMutation({ mutation: applyWorkspaceImportMutation });
  const cancelImport = useMutation({ mutation: cancelWorkspaceImportMutation });

  const query = useQuery(
    state.importId
      ? {
          query: workspaceImportQuery,
          variables: { workspaceImportId: state.importId },
        }
      : undefined,
    {
      refreshInterval: (d) =>
        isWorkspaceImportPollingStatus(d?.workspaceImport?.status) ? 1500 : 0,
    },
  );
  const record = query.data?.workspaceImport;
  useEffect(() => () => abortRef.current?.abort(), []);

  const handleUpload = async (file: File) => {
    abortRef.current?.abort();
    const ac = new AbortController();
    abortRef.current = ac;
    patch({ phase: "preparing", progress: 0, hasError: false });
    try {
      const prepared = await prepareWorkspaceImport(file, {
        partSizeBytes: WORKSPACE_IMPORT_PART_BYTES,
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
              ? WorkspaceImportSourceFormatInput.ObsidianZip
              : undefined,
          sourceHash: prepared.sourceHash,
          sourceSizeBytes: prepared.sourceSizeBytes,
          parts: prepared.parts,
        });
      workspaceImportSessionStore.set({ importId: upload.workspaceImportId });
      await uploadWorkspaceImportParts(file, upload.parts, {
        signal: ac.signal,
        onProgress: (done, total) =>
          patch({
            phase: "uploading",
            progress: 35 + (total > 0 ? Math.round((done / total) * 50) : 0),
          }),
      });
      patch({ phase: "completing", progress: 90 });
      await completeUpload.trigger({
        workspaceImportId: upload.workspaceImportId,
        sourceHash: prepared.sourceHash,
        sourceSizeBytes: prepared.sourceSizeBytes,
      });
      const queued = await previewImport.trigger({
        workspaceImportId: upload.workspaceImportId,
      });
      patch({
        importId: upload.workspaceImportId,
        phase: "idle",
        progress: 100,
        hasError: false,
      });
      await query.mutate({ workspaceImport: queued.previewWorkspaceImport });
    } catch (err) {
      if (err instanceof DOMException && err.name === "AbortError") reset();
      else
        patch({
          busy: false,
          phase: state.importId ? "idle" : "error",
          hasError: true,
        });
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
      workspaceImportSessionStore.clear();
      pendingCloseRef.current = found ? { workspace: found } : undefined;
      setOpen(false);
      close(pendingCloseRef.current);
    } finally {
      patch({ busy: false });
    }
  };

  const preview = record?.preview;
  const needsConfirm = workspaceImportRequiresConfirmation(preview);
  const blocking =
    preview?.diagnostics.filter((d) => d.severity === "blocking") ?? [];
  const startOver = (
    <Button
      data-testid="workspace-import-start-over"
      disabled={state.busy}
      onClick={() => void handleStartOver()}
    >
      {t["com.myoxus.workspace-import.start-over"]()}
    </Button>
  );

  const terminalMeta =
    record?.status === "succeeded"
      ? {
          tone: "success" as const,
          title: t["com.myoxus.workspace-import.success-title"](),
          body: t["com.myoxus.workspace-import.success-description"](),
        }
      : record?.status === "cleanup_required"
        ? {
            tone: "warning" as const,
            title: t["com.myoxus.workspace-import.cleanup-title"](),
            body: t["com.myoxus.workspace-import.cleanup-description"](),
          }
        : {
            tone: "warning" as const,
            title:
              record?.status === "cancelled"
                ? t["com.myoxus.workspace-import.cancelled"]()
                : t["com.myoxus.import.status.failed.title"](),
            body:
              record?.errorMessage ||
              t["com.myoxus.workspace-import.error.generic"](),
          };

  return (
    <Modal
      open={open}
      width="lg"
      returnFocusRef={returnFocusRef}
      title={t["com.myoxus.cmdk.import-workspace"]()}
      onOpenChange={(next) => {
        if (!next) {
          setOpen(false);
          close(pendingCloseRef.current);
        }
      }}
      contentOptions={{ "aria-label": t["com.myoxus.cmdk.import-workspace"]() }}
    >
      <Stack gap="md">
        <Stepper
          active={stepIndex(state.phase, record)}
          ariaLabel={t["com.myoxus.cmdk.import-workspace"]()}
        >
          <StepperStep label={t["Upload"]()} />
          <StepperStep label={t["com.myoxus.editCollection.rules.preview"]()} />
          <StepperStep label={t["Apply"]()} />
        </Stepper>

        {state.hasError ? (
          <SettingsNotice tone="error">
            <MyoxusText>
              {t["com.myoxus.workspace-import.error.generic"]()}
            </MyoxusText>
          </SettingsNotice>
        ) : null}

        {!state.importId && state.phase === "idle" ? (
          <Stack gap="sm">
            <RadioGroup
              items={[
                {
                  value: "workspace-backup",
                  label:
                    t["com.myoxus.workspace-import.source.workspace-backup"](),
                  testId: "workspace-import-source-backup",
                },
                {
                  value: "obsidian-vault",
                  label:
                    t["com.myoxus.workspace-import.source.obsidian-vault"](),
                  testId: "workspace-import-source-obsidian-vault",
                },
              ]}
              value={state.source}
              onChange={(val) => patch({ source: val as SourceKind })}
            />
            <UploadTarget
              accept={WORKSPACE_IMPORT_ACCEPT}
              title={
                state.source === "obsidian-vault"
                  ? t["com.myoxus.workspace-import.upload-vault-title"]()
                  : t["com.myoxus.workspace-import.upload-title"]()
              }
              description={
                state.source === "obsidian-vault"
                  ? t["com.myoxus.workspace-import.upload-vault-description"]()
                  : t["com.myoxus.workspace-import.upload-description"]()
              }
              pickLabel={t["com.myoxus.workspace-import.choose-file"]()}
              data-testid="workspace-import-upload"
              onFile={(file) => void handleUpload(file)}
            />
          </Stack>
        ) : !state.importId && state.phase === "error" ? (
          <DialogFooterActions>{startOver}</DialogFooterActions>
        ) : !state.importId ||
          !record ||
          isWorkspaceImportPollingStatus(record.status) ? (
          <Stack gap="sm">
            <MyoxusText>
              {record?.queuedOperation === "apply"
                ? t["com.myoxus.workspace-import.applying"]()
                : t["com.myoxus.workspace-import.previewing"]()}
            </MyoxusText>
            <Progress
              value={
                record
                  ? workspaceImportProgress(
                      record.progressCurrent,
                      record.progressTotal,
                    )
                  : state.progress
              }
            />
            <DialogFooterActions>
              <Button
                disabled={state.busy}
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
              </Button>
            </DialogFooterActions>
          </Stack>
        ) : record.status === "previewed" && preview ? (
          <Stack gap="sm">
            <Group justify="space-between">
              <MyoxusTitle order={5}>
                {preview.proposedWorkspaceTitle}
              </MyoxusTitle>
              <Badge>
                {getWorkspaceImportFormatText(t, preview.detectedFormat)}
              </Badge>
            </Group>
            <StatGrid>
              <SimpleGrid cols={4}>
                {(
                  [
                    [t["Documents"](), preview.counts.documents],
                    [
                      t["com.myoxus.workspace-import.count.assets"](),
                      preview.counts.assets,
                    ],
                    [
                      t["com.myoxus.workspace-import.count.fields"](),
                      preview.counts.fields,
                    ],
                    [
                      t["com.myoxus.workspace-import.count.views"](),
                      preview.counts.views,
                    ],
                  ] as const
                ).map(([label, value]) => (
                  <StatCell key={label} label={label} value={value} />
                ))}
              </SimpleGrid>
            </StatGrid>

            {blocking.length > 0 ? (
              <SettingsNotice
                tone="error"
                title={t["com.myoxus.workspace-import.preview-blocked"]()}
              >
                {blocking.map((d, idx) => (
                  <MyoxusText key={`${d.code}-${idx}`}>
                    {getWorkspaceImportDiagnosticText(t, d.code)}
                  </MyoxusText>
                ))}
              </SettingsNotice>
            ) : null}

            {preview.diagnostics.length > 0 ? (
              <Accordion>
                <AccordionItem value="diagnostics">
                  <AccordionControl>
                    {t["com.myoxus.workspace-import.diagnostics.changes"]()}
                  </AccordionControl>
                  <AccordionPanel>
                    <Stack gap="xs">
                      {preview.diagnostics.map((d, idx) => {
                        const title = getWorkspaceImportDiagnosticTitle(
                          t,
                          d.code,
                        );
                        const detail = getWorkspaceImportDiagnosticText(
                          t,
                          d.code,
                        );
                        const src = workspaceImportDiagnosticSourcePath(
                          d.context,
                        );
                        return (
                          <Stack key={`${d.code}-${idx}`} gap={2}>
                            <MyoxusText typographySlot="body-small">
                              {title}
                              {title === detail && src ? ` (${src})` : ""}
                            </MyoxusText>
                            {title !== detail ? (
                              <MyoxusText
                                typographySlot="caption"
                                tone="secondary"
                              >
                                {detail}
                                {src ? ` (${src})` : ""}
                              </MyoxusText>
                            ) : null}
                          </Stack>
                        );
                      })}
                    </Stack>
                  </AccordionPanel>
                </AccordionItem>
              </Accordion>
            ) : null}

            {needsConfirm && preview.applyAllowed ? (
              <Checkbox
                data-testid="workspace-import-confirm-changes"
                checked={state.accepted}
                label={t["com.myoxus.workspace-import.confirm-changes"]()}
                onChange={(_e, checked) => patch({ accepted: checked })}
              />
            ) : null}

            <DialogFooterActions>
              {startOver}
              <Button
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
              </Button>
            </DialogFooterActions>
          </Stack>
        ) : (
          <Stack gap="sm">
            <SettingsNotice tone={terminalMeta.tone} title={terminalMeta.title}>
              {terminalMeta.body ? (
                <MyoxusText>{terminalMeta.body}</MyoxusText>
              ) : null}
            </SettingsNotice>
            <DialogFooterActions>
              {record.status === "succeeded" ? (
                <Button
                  variant="primary"
                  disabled={state.busy}
                  onClick={() => void handleOpen()}
                >
                  {t["com.myoxus.workspace-import.open"]()}
                </Button>
              ) : (
                startOver
              )}
            </DialogFooterActions>
          </Stack>
        )}
      </Stack>
    </Modal>
  );
}
