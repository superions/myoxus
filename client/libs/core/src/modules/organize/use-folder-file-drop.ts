// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { showDocxImportNotification } from "@myoxus/core/desktop/dialogs/import/docx-result";
import { formatEmailImportErrorMessage } from "@myoxus/core/desktop/dialogs/import/email-result";
import {
  formatPptxImportErrorMessage,
  showPptxImportNotification,
} from "@myoxus/core/desktop/dialogs/import/pptx-result";
import { getStoreManager } from "@myoxus/core/editor/manager/store";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { CoreDocEmbedProvider, DocsService } from "@myoxus/core/modules/doc";
import type { DocxImportErrorReason } from "@myoxus/core/modules/doc/services/docs";
import { MermaidDiagramsService } from "@myoxus/core/modules/mermaid-diagrams";
import {
  prepareBpmnImport,
  runBpmnImport,
} from "@myoxus/core/modules/mermaid-diagrams/services/bpmn-import";
import { importMermaidFilesToDocs } from "@myoxus/core/modules/mermaid-diagrams/services/mermaid-import";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { StructureTreeStateService } from "@myoxus/core/modules/structure-tree";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import {
  getMyoxusWorkspaceSchema,
  WorkspaceService,
} from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { useServiceOptional, useServices } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import {
  HtmlTransformer,
  MarkdownTransformer,
} from "@virgultum/editor/interchange";
import { useCallback } from "react";

import type { FolderNode } from "./entities/folder-node";
import {
  classifyFolderDropFile,
  expandFolderBranchInSidebar,
  type ExtractedDroppedFiles,
  type FolderDropFileKind,
  isCloudOnlyFolderDropKind,
} from "./folder-file-drop";
import { OrganizeService } from "./services/organize";

function formatDocxImportErrorMessage(
  t: ReturnType<typeof useI18n>,
  reason: DocxImportErrorReason,
): string {
  switch (reason) {
    case "format":
      return t["com.myoxus.import.text-doc.format"]();
    case "empty":
      return t["com.myoxus.import.text-doc.empty"]();
    case "size":
      return t["com.myoxus.import.text-doc.size"]();
    case "policy":
      return t["com.myoxus.import.text-doc.policy"]();
    case "permission":
      return t["com.myoxus.import.text-doc.permission"]();
    case "unavailable":
      return t["com.myoxus.import.text-doc.unavailable"]();
    case "conversion":
      return t["com.myoxus.import.text-doc.conversion"]();
    case "password_required":
      return t["com.myoxus.import.text-doc.password-required"]();
    case "invalid_password":
      return t["com.myoxus.import.text-doc.invalid-password"]();
    case "unknown":
      return t["com.myoxus.import.text-doc.unknown"]();
  }
}

function formatXlsxImportErrorMessage(
  t: ReturnType<typeof useI18n>,
  reason:
    | "format"
    | "permission"
    | "size"
    | "quota"
    | "unavailable"
    | "uncertain"
    | "failed",
): string {
  switch (reason) {
    case "format":
      return t["com.myoxus.import.xlsx.format"]();
    case "permission":
      return t["com.myoxus.import.text-doc.permission"]();
    case "size":
      return t["com.myoxus.import.text-doc.size"]();
    case "quota":
      return t["com.myoxus.import.xlsx.quota"]();
    case "unavailable":
      return t["com.myoxus.import.xlsx.unavailable"]();
    case "uncertain":
      return t["com.myoxus.import.xlsx.uncertain"]();
    case "failed":
      return t["com.myoxus.import.status.failed.message"]();
  }
}

function scrollDocIntoSidebarView(docId: string) {
  if (typeof window === "undefined" || typeof document === "undefined") return;
  window.requestAnimationFrame(() => {
    window.requestAnimationFrame(() => {
      const selector = `[data-testid="structure-tree-doc-${CSS.escape(docId)}"]`;
      document
        .querySelector<HTMLElement>(selector)
        ?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    });
  });
}

/**
 * Shared sequential file-drop import pipeline for folders in both the sidebar
 * structure tree and the opened Folder Overview route.
 *
 * Imports all supported single-file document formats directly into the target
 * folder without stealing focus or replacing the user's active view: expands
 * the folder, marks newly imported documents for visual highlight, refreshes
 * any open folder overview, and emits concise progress/summary notifications.
 */
export function useFolderFileDrop() {
  const t = useI18n();
  const { workspaceService, organizeService, docsService } = useServices({
    WorkspaceService,
    OrganizeService,
    DocsService,
  });
  const guardService = useServiceOptional(GuardService);
  const workspaceServerService = useServiceOptional(WorkspaceServerService);
  const workspaceDialogService = useServiceOptional(WorkspaceDialogService);
  const diagramRegistry = useServiceOptional(MermaidDiagramsService);
  const structureTreeStateService = useServiceOptional(
    StructureTreeStateService,
  );
  const workbenchService = useServiceOptional(WorkbenchService);
  const { jumpToPage } = useNavigateHelper();

  return useCallback(
    async (
      folder: FolderNode,
      dropped: ExtractedDroppedFiles,
      options?: { onImported?: (docIds: string[]) => void },
    ): Promise<string[]> => {
      const folderId = folder.id;
      if (!folderId || folder.type$.value !== "folder") {
        return [];
      }
      const totalDropped = dropped.files.length + dropped.directoryCount;
      if (totalDropped === 0) {
        return [];
      }

      // Claim the workspace-scoped lock synchronously before any async
      // permission or network await so rapid double-drops cannot race.
      if (!organizeService.tryAcquireFileDropLock()) {
        notify({ title: t["com.myoxus.folder-drop.busy"]() });
        return [];
      }

      const progressToastId = `folder-file-drop-${folderId}`;
      const clientEmbedAccess: { current: CoreDocEmbedProvider | null } = {
        current: null,
      };
      const importedIds: string[] = [];
      const importedTitles: string[] = [];
      let unsupportedCount = 0;
      let offlineOfficeCount = 0;
      let offlineEmailCount = 0;
      let failedCount = 0;
      let skippedEmailAttachments = 0;
      let passwordPromptedCount = 0;
      let armedPasswordAttemptId: string | null = null;
      let armedPasswordFile: File | null = null;
      let firstFailureMessage: string | null = null;
      const recordFailure = (message?: string) => {
        failedCount += 1;
        if (!firstFailureMessage && message) {
          firstFailureMessage = message;
        }
      };

      const workspace = workspaceService.workspace;
      const isLocal = workspace.flavour === "local";
      const originPath =
        workbenchService?.workbench.location$.value.pathname ?? "/overview";
      let folderName = folder.name$.value || t["Untitled"]();

      const handlePasswordRetryComplete = (docId: string) => {
        expandFolderBranchInSidebar(
          organizeService,
          structureTreeStateService,
          folderId,
        );
        organizeService.markRecentlyImportedDocs([docId]);
        organizeService.notifyFolderImportCompleted();
        options?.onImported?.([docId]);
        scrollDocIntoSidebarView(docId);
      };

      try {
        if (!isLocal && guardService) {
          const [canOrganize, canCreate] = await Promise.all([
            guardService.can("Workspace_Properties_Update"),
            guardService.can("Workspace_CreateDoc"),
          ]);
          if (!canOrganize || !canCreate) {
            notify.error({ title: t["com.myoxus.no-permission"]() });
            return [];
          }
        }

        if (folder.type$.value !== "folder") {
          notify.error({ title: t["com.myoxus.common.operation-failed"]() });
          return [];
        }

        const server = workspaceServerService?.server;
        const canRunCloudOffice =
          !isLocal && Boolean(server) && navigator.onLine !== false;

        const eligible: Array<{ file: File; kind: FolderDropFileKind }> = [];
        for (const file of dropped.files) {
          const kind = classifyFolderDropFile(file);
          if (!kind) {
            unsupportedCount += 1;
            continue;
          }
          if (isCloudOnlyFolderDropKind(kind) && !canRunCloudOffice) {
            offlineOfficeCount += 1;
            if (kind === "email") offlineEmailCount += 1;
            continue;
          }
          eligible.push({ file, kind });
        }

        if (eligible.length === 0) {
          if (
            dropped.directoryCount > 0 &&
            unsupportedCount === 0 &&
            offlineOfficeCount === 0
          ) {
            notify.error({
              title: t["com.myoxus.folder-drop.directories-unsupported"](),
            });
          } else if (offlineOfficeCount > 0 && unsupportedCount === 0) {
            notify.error({
              title:
                offlineEmailCount === offlineOfficeCount
                  ? t["com.myoxus.import.email.unavailable"]()
                  : t["com.myoxus.import.text-doc.unavailable"](),
            });
          } else {
            notify.error({
              title: t["com.myoxus.folder-drop.unsupported"](),
            });
          }
          return [];
        }

        folderName = folder.name$.value || t["Untitled"]();

        expandFolderBranchInSidebar(
          organizeService,
          structureTreeStateService,
          folderId,
        );

        const getClientEmbedAccess = () => {
          if (!clientEmbedAccess.current && guardService) {
            clientEmbedAccess.current = new CoreDocEmbedProvider(
              guardService,
              docsService,
              workspace,
            );
          }
          return clientEmbedAccess.current;
        };

        const linkClientCreatedDoc = (
          docId: string,
          fallbackName: string,
        ): boolean => {
          if (folder.type$.value !== "folder") {
            return false;
          }
          folder.createLink("doc", docId, folder.indexAt("before"));
          importedIds.push(docId);
          const title =
            docsService.list.doc$(docId).value?.title$.value || fallbackName;
          importedTitles.push(title);
          return true;
        };

        for (let index = 0; index < eligible.length; index += 1) {
          if (folder.type$.value !== "folder") {
            const remaining = eligible.length - index;
            failedCount += remaining;
            firstFailureMessage ??= t["com.myoxus.common.operation-failed"]();
            break;
          }

          const { file, kind } = eligible[index];
          organizeService.setActiveFileDropImport({
            folderId,
            folderName,
            current: index + 1,
            total: eligible.length,
            filename: file.name,
          });
          notify(
            {
              title: t["com.myoxus.import.status.importing.title"](),
              message: t["com.myoxus.folder-drop.progress"]({
                current: String(index + 1),
                total: String(eligible.length),
                folder: folderName,
                filename: file.name,
              }),
            },
            { id: progressToastId, duration: 0 },
          );

          try {
            if (kind === "text_doc") {
              const existingDocx = docsService.docxImport$.value;
              if (
                docsService.isDocxImportBusy() ||
                (existingDocx?.status === "error" &&
                  existingDocx.reason === "unknown")
              ) {
                showDocxImportNotification(docsService, jumpToPage);
                recordFailure(
                  existingDocx?.status === "error" &&
                    existingDocx.reason === "unknown"
                    ? t["com.myoxus.import.text-doc.unknown"]()
                    : t["com.myoxus.folder-drop.busy"](),
                );
                continue;
              }
              const res = await docsService.importDocx(
                async () => file,
                originPath,
                {
                  mode: "text_doc",
                  folderId,
                  onPasswordRetryComplete: handlePasswordRetryComplete,
                },
              );
              if (res?.status === "complete") {
                importedIds.push(res.id);
                importedTitles.push(res.title || file.name);
                docsService.dismissDocxImportResult(res.attemptId);
              } else if (
                res?.status === "error" &&
                (res.reason === "password_required" ||
                  res.reason === "invalid_password")
              ) {
                if (!armedPasswordFile) {
                  passwordPromptedCount = 1;
                  armedPasswordAttemptId = res.attemptId;
                  armedPasswordFile = file;
                } else {
                  recordFailure(formatDocxImportErrorMessage(t, res.reason));
                  docsService.dismissDocxImportResult(res.attemptId);
                }
              } else if (res?.status === "error") {
                recordFailure(formatDocxImportErrorMessage(t, res.reason));
                if (res.reason === "unknown") {
                  showDocxImportNotification(docsService, jumpToPage);
                } else {
                  docsService.dismissDocxImportResult(res.attemptId);
                }
              } else {
                recordFailure();
              }
            } else if (kind === "xlsx") {
              const res = await docsService.importXlsx(async () => file, {
                folderId,
              });
              if (res === null) {
                const currentXlsx = docsService.xlsxImport$.value;
                if (currentXlsx) {
                  workspaceDialogService?.open("import", {
                    xlsxId: currentXlsx.operationId,
                    ...(currentXlsx.folderId
                      ? { targetFolderId: currentXlsx.folderId }
                      : {}),
                  });
                }
                recordFailure(
                  currentXlsx?.status === "error" &&
                    currentXlsx.reason === "uncertain"
                    ? t["com.myoxus.import.xlsx.uncertain"]()
                    : t["com.myoxus.folder-drop.busy"](),
                );
              } else if (res.status === "complete") {
                importedIds.push(res.id);
                importedTitles.push(res.title || file.name);
                docsService.dismissXlsxImportResult(res.operationId);
              } else if (res.status === "error") {
                recordFailure(formatXlsxImportErrorMessage(t, res.reason));
                if (res.reason === "uncertain") {
                  workspaceDialogService?.open("import", {
                    xlsxId: res.operationId,
                    targetFolderId: res.folderId ?? folderId,
                  });
                } else {
                  docsService.dismissXlsxImportResult(res.operationId);
                }
              } else {
                recordFailure();
              }
            } else if (kind === "pptx") {
              const existingPptx = docsService.pptxImport$.value;
              if (
                docsService.isPptxImportBusy() ||
                (existingPptx?.status === "error" &&
                  existingPptx.reason === "unknown")
              ) {
                showPptxImportNotification(docsService, jumpToPage);
                recordFailure(
                  existingPptx?.status === "error" &&
                    existingPptx.reason === "unknown"
                    ? t["com.myoxus.import.text-doc.unknown"]()
                    : t["com.myoxus.folder-drop.busy"](),
                );
                continue;
              }
              const res = await docsService.importPptx(
                async () => file,
                originPath,
                { folderId },
              );
              if (res?.status === "complete") {
                importedIds.push(res.id);
                importedTitles.push(res.title || file.name);
                docsService.dismissPptxImportResult(res.attemptId);
              } else if (res?.status === "error") {
                recordFailure(formatPptxImportErrorMessage(t, res.reason));
                if (res.reason === "unknown") {
                  showPptxImportNotification(docsService, jumpToPage);
                } else {
                  docsService.dismissPptxImportResult(res.attemptId);
                }
              } else {
                recordFailure();
              }
            } else if (kind === "email") {
              const res = await docsService.importEmail(file, { folderId });
              if (res.status === "complete") {
                importedIds.push(res.id);
                importedTitles.push(res.title || file.name);
                if (res.attachmentsSkipped > 0) {
                  skippedEmailAttachments += res.attachmentsSkipped;
                }
              } else {
                recordFailure(formatEmailImportErrorMessage(t, res.reason));
              }
            } else if (kind === "markdown") {
              const schema = getMyoxusWorkspaceSchema();
              const extensions = getStoreManager()
                .config.init()
                .value.get("store");
              const access = getClientEmbedAccess();
              const out = await MarkdownTransformer.importMarkdownToDoc({
                collection: workspace.docCollection,
                schema,
                markdown: await file.text(),
                fileName: file.name.replace(/\.(md|markdown)$/i, ""),
                extensions,
                access: access ?? undefined,
              });
              const docId = typeof out === "string" ? out : out?.docId;
              if (!docId || !linkClientCreatedDoc(docId, file.name)) {
                recordFailure();
              }
            } else if (kind === "html") {
              const schema = getMyoxusWorkspaceSchema();
              const extensions = getStoreManager()
                .config.init()
                .value.get("store");
              const docId = await HtmlTransformer.importHTMLToDoc({
                collection: workspace.docCollection,
                schema,
                html: await file.text(),
                fileName: file.name.replace(/\.html?$/i, ""),
                extensions,
              });
              if (!docId || !linkClientCreatedDoc(docId, file.name)) {
                recordFailure();
              }
            } else if (kind === "mermaid") {
              const docIds = await importMermaidFilesToDocs({
                collection: workspace.docCollection,
                files: [file],
              });
              if (docIds.length > 0) {
                let linkedAny = false;
                for (const docId of docIds) {
                  if (linkClientCreatedDoc(docId, file.name)) {
                    linkedAny = true;
                  }
                }
                if (!linkedAny) recordFailure();
              } else {
                recordFailure();
              }
            } else if (kind === "bpmn") {
              if (!diagramRegistry) {
                recordFailure();
              } else {
                const existingCreation = diagramRegistry.creation$.value;
                if (existingCreation?.busy || existingCreation?.failed) {
                  recordFailure(t["com.myoxus.folder-drop.busy"]());
                  continue;
                }
                const prepared = await prepareBpmnImport([file]);
                const result = await runBpmnImport(diagramRegistry, prepared);
                if (result.docIds.length > 0) {
                  let linkedAny = false;
                  for (const docId of result.docIds) {
                    if (linkClientCreatedDoc(docId, file.name)) {
                      linkedAny = true;
                    }
                  }
                  if (!linkedAny) recordFailure();
                } else {
                  const failedCreation = result.entries[0]?.creation;
                  if (failedCreation?.status === "failed") {
                    try {
                      diagramRegistry.discardCreation(failedCreation.docId);
                    } catch {
                      // Record may never have registered locally before failing.
                    }
                  }
                  recordFailure();
                }
              }
            }
          } catch {
            recordFailure();
          }
        }

        // If a password-protected Office file was encountered earlier in the
        // batch and a subsequent `text_doc` overwrote the workspace-scoped
        // attempt state, restore the pending password prompt locally without
        // re-uploading. If the slot cannot be re-armed (e.g. an `"unknown"`
        // attempt owns the slot or the folder was deleted), report it as failed
        // instead of silently dropping it.
        if (passwordPromptedCount > 0 && armedPasswordFile) {
          const currentDocx = docsService.docxImport$.value;
          if (
            folder.type$.value === "folder" &&
            currentDocx?.attemptId === armedPasswordAttemptId
          ) {
            showDocxImportNotification(docsService, jumpToPage);
          } else if (
            folder.type$.value === "folder" &&
            docsService.restorePendingOfficePasswordRetry({
              file: armedPasswordFile,
              origin: originPath,
              mode: "text_doc",
              folderId,
              onPasswordRetryComplete: handlePasswordRetryComplete,
            })
          ) {
            showDocxImportNotification(docsService, jumpToPage);
          } else {
            if (currentDocx?.attemptId === armedPasswordAttemptId) {
              docsService.dismissDocxImportResult(armedPasswordAttemptId);
            }
            passwordPromptedCount = 0;
            recordFailure(formatDocxImportErrorMessage(t, "password_required"));
          }
        }
      } finally {
        clientEmbedAccess.current?.dispose();
        organizeService.releaseFileDropLock();
        notify.dismiss(progressToastId);
      }

      const skippedCount =
        dropped.directoryCount +
        unsupportedCount +
        offlineOfficeCount +
        failedCount;

      if (importedIds.length > 0) {
        expandFolderBranchInSidebar(
          organizeService,
          structureTreeStateService,
          folderId,
        );
        organizeService.markRecentlyImportedDocs(importedIds);
        organizeService.notifyFolderImportCompleted();
        options?.onImported?.(importedIds);
        scrollDocIntoSidebarView(importedIds[0]);

        const skippedEmailNote =
          skippedEmailAttachments > 0
            ? t["com.myoxus.import.email.attachments-skipped"]({
                count: new Intl.NumberFormat(t.language).format(
                  skippedEmailAttachments,
                ),
              })
            : null;
        if (skippedCount > 0 || passwordPromptedCount > 0) {
          const summaryDetails = [firstFailureMessage, skippedEmailNote]
            .filter(Boolean)
            .join(" ");
          notify({
            title: t["com.myoxus.folder-drop.partial-summary"]({
              imported: String(importedIds.length),
              total: String(totalDropped),
              folder: folderName,
              skipped: String(skippedCount + passwordPromptedCount),
            }),
            ...(summaryDetails ? { message: summaryDetails } : {}),
          });
        } else if (importedIds.length === 1) {
          const title = t["com.myoxus.folder-drop.single-success"]({
            title: importedTitles[0] || t["Untitled"](),
            folder: folderName,
          });
          if (skippedEmailNote) {
            notify.warning({ title, message: skippedEmailNote });
          } else {
            notify.success({ title });
          }
        } else {
          const title = t["com.myoxus.folder-drop.multi-success"]({
            count: String(importedIds.length),
            folder: folderName,
          });
          if (skippedEmailNote) {
            notify.warning({ title, message: skippedEmailNote });
          } else {
            notify.success({ title });
          }
        }
      } else if (failedCount > 0) {
        notify.error({
          title: t["com.myoxus.import.status.failed.title"](),
          message:
            firstFailureMessage ??
            t["com.myoxus.import.status.failed.message"](),
        });
      } else if (skippedCount > 0) {
        if (
          dropped.directoryCount > 0 &&
          unsupportedCount === 0 &&
          offlineOfficeCount === 0
        ) {
          notify.error({
            title: t["com.myoxus.folder-drop.directories-unsupported"](),
          });
        } else if (offlineOfficeCount > 0 && unsupportedCount === 0) {
          notify.error({
            title:
              offlineEmailCount === offlineOfficeCount
                ? t["com.myoxus.import.email.unavailable"]()
                : t["com.myoxus.import.text-doc.unavailable"](),
          });
        } else {
          notify.error({
            title: t["com.myoxus.folder-drop.unsupported"](),
          });
        }
      }

      return importedIds;
    },
    [
      diagramRegistry,
      docsService,
      guardService,
      jumpToPage,
      organizeService,
      structureTreeStateService,
      t,
      workbenchService,
      workspaceDialogService,
      workspaceServerService,
      workspaceService,
    ],
  );
}
