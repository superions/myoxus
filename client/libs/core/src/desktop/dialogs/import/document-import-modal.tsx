// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard/use-guard";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { getStoreManager } from "@myoxus/core/editor/manager/store";
import { bpmnSourceErrorText } from "@myoxus/core/modules/bpmn-editor/source-message";
import {
  type DialogComponentProps,
  GlobalDialogService,
  type WORKSPACE_DIALOG_SCHEMA,
  WorkspaceDialogService,
} from "@myoxus/core/modules/dialogs";
import { CoreDocEmbedProvider } from "@myoxus/core/modules/doc";
import {
  type DocxImportAttempt,
  type PptxImportAttempt,
  DocsService,
} from "@myoxus/core/modules/doc/services/docs";
import { MermaidDiagramsService } from "@myoxus/core/modules/mermaid-diagrams";
import {
  type BpmnImportResult,
  isPreservableBpmnImport,
  prepareBpmnImport,
  runBpmnImport,
} from "@myoxus/core/modules/mermaid-diagrams/services/bpmn-import";
import { importMermaidFilesToDocs } from "@myoxus/core/modules/mermaid-diagrams/services/mermaid-import";
import { GuardService } from "@myoxus/core/modules/permissions";
import {
  DefaultServerService,
  GraphQLService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { StructureTreeStateService } from "@myoxus/core/modules/structure-tree";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import {
  getMyoxusWorkspaceSchema,
  type WorkspaceMetadata,
  WorkspaceService,
} from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import * as Icons from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  HtmlTransformer,
  MarkdownTransformer,
  ZipTransformer,
} from "@virgultum/editor/interchange";
import {
  emptyMarkdownImportDiagnostics,
  hasMarkdownImportDiagnostics,
  type MarkdownImportDiagnostics,
} from "@virgultum/editor/shared/adapters";
import { downloadBlob, openFilesWith } from "@virgultum/editor/shared/utils";
import { nanoid } from "nanoid";
import {
  type ReactElement,
  type RefObject,
  type SVGAttributes,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

import { isSupportedEmailFile } from "../../../editor/attachment-viewer/attachment-actions";
import {
  isSupportedOfficeFile,
  isSupportedPresentationFile,
} from "../../../editor/virgultum/doc-editor/office-block-insert";
import {
  expandFolderBranchInSidebar,
  linkDocIdsIntoFolder,
} from "../../../modules/organize/folder-file-drop";
import { OrganizeService } from "../../../modules/organize/services/organize";
import {
  DocxImportStatus,
  showDocxImportNotification,
  useOwnedDocxImport,
} from "./docx-result";
import {
  type EmailImportComplete,
  EmailImportStatus,
  formatEmailImportErrorMessage,
  notifyEmailImportResult,
} from "./email-result";
import { XlsxImportStatus } from "./xlsx-result";
import { snapshotLabelImportHooks } from "./import-labels";
import {
  PptxImportStatus,
  showPptxImportNotification,
  useOwnedPptxImport,
} from "./pptx-result";

export type ImportType =
  | "markdown"
  | "mermaid"
  | "bpmn"
  | "markdownZip"
  | "okfBundle"
  | "snapshot"
  | "html"
  | "docx"
  | "docxPage"
  | "pptx"
  | "xlsx"
  | "email"
  | "workspace";
export type ImportStatus = "idle" | "importing" | "success" | "error";
export type ImportResult = {
  readonly docIds: string[];
  readonly entryId?: string;
  readonly rootFolderId?: string;
  readonly isWorkspaceFile?: boolean;
  readonly docx?: Extract<DocxImportAttempt, { status: "complete" }>;
  readonly pptx?: Extract<PptxImportAttempt, { status: "complete" }>;
  readonly email?: EmailImportComplete;
  readonly emailNavigatedAway?: boolean;
  readonly bpmn?: BpmnImportResult;
  readonly markdownDiagnostics?: MarkdownImportDiagnostics;
};

type FormatDef = {
  key: ImportType;
  label: string;
  testId: string;
  icon: ReactElement<SVGAttributes<SVGElement>>;
};

function getFormats(t: ReturnType<typeof useI18n>): FormatDef[] {
  return [
    {
      key: "bpmn",
      label: t["com.myoxus.editor.bpmn.slash-name"](),
      testId: "editor-option-menu-import-bpmn",
      icon: <Icons.WorkflowIcon />,
    },
    {
      key: "markdown",
      label: t["com.myoxus.import.markdown-files"](),
      testId: "editor-option-menu-import-markdown-files",
      icon: <Icons.FileIconMdIcon />,
    },
    {
      key: "mermaid",
      label: "Mermaid (.mmd)",
      testId: "editor-option-menu-import-mermaid",
      icon: <Icons.FileIconMdIcon />,
    },
    {
      key: "markdownZip",
      label: t["com.myoxus.import.markdown-with-media-files"](),
      testId: "editor-option-menu-import-markdown-with-media",
      icon: <Icons.FileIconZipIcon />,
    },
    {
      key: "okfBundle",
      label: t["com.myoxus.import.okf-bundle"](),
      testId: "editor-option-menu-import-okf-bundle",
      icon: <Icons.FileIconZipIcon />,
    },
    {
      key: "html",
      label: t["com.myoxus.import.html-files"](),
      testId: "editor-option-menu-import-html",
      icon: <Icons.FileIconHtmlIcon />,
    },
    {
      key: "docx",
      label: t["com.myoxus.import.office"](),
      testId: "editor-option-menu-import-docx",
      icon: <Icons.FileIconDocxIcon />,
    },
    {
      key: "docxPage",
      label: t["com.myoxus.import.office-as-page"](),
      testId: "editor-option-menu-import-docx-page",
      icon: <Icons.FileTextIcon />,
    },
    {
      key: "xlsx",
      label: t["com.myoxus.import.xlsx"](),
      testId: "editor-option-menu-import-xlsx",
      icon: <Icons.FileIconXlsxIcon />,
    },
    {
      key: "pptx",
      label: t["com.myoxus.import.pptx"](),
      testId: "editor-option-menu-import-pptx",
      icon: <Icons.FileIconPptxIcon />,
    },
    {
      key: "email",
      label: t["com.myoxus.import.email"](),
      testId: "editor-option-menu-import-email",
      icon: <Icons.MailIcon />,
    },
    {
      key: "snapshot",
      label: t["com.myoxus.import.snapshot"](),
      testId: "editor-option-menu-import-snapshot",
      icon: <Icons.FileIconZipIcon />,
    },
    {
      key: "workspace",
      label: t["com.myoxus.cmdk.import-workspace"](),
      testId: "editor-option-menu-import-workspace",
      icon: <Icons.ArchiveRestoreIcon />,
    },
  ];
}

function inferDroppedImportType(files: readonly File[]): ImportType | null {
  const firstFile = files[0];
  const first = firstFile?.name.toLowerCase();
  if (!first || !firstFile) return null;
  if (files.some((file) => /\.xlsx$/i.test(file.name)))
    return files.length === 1 ? "xlsx" : null;
  if (files.some((file) => isSupportedEmailFile(file)))
    return files.length === 1 ? "email" : null;
  if (first.endsWith(".md") || first.endsWith(".markdown")) return "markdown";
  if (first.endsWith(".mmd") || first.endsWith(".mermaid")) return "mermaid";
  if (first.endsWith(".bpmn")) return "bpmn";
  if (first.endsWith(".html") || first.endsWith(".htm")) return "html";
  if (isSupportedPresentationFile(firstFile)) return "pptx";
  if (isSupportedOfficeFile(firstFile)) return "docx";
  return null;
}

function useImportFormatAvailability(targetFolderId?: string) {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const online = useSystemOnline();
  const canCreate = useGuard("Workspace_CreateDoc") as boolean | undefined;
  const canOrganize = useGuard("Workspace_Properties_Update") as
    boolean | undefined;
  const folderPermissionUnavailable =
    targetFolderId && workspace.flavour !== "local"
      ? canCreate === false || canOrganize === false
        ? t["com.myoxus.import.text-doc.permission"]()
        : canCreate === undefined || canOrganize === undefined
          ? t["Loading"]()
          : undefined
      : undefined;

  const textDocUnavailable =
    workspace.flavour === "local" || !server || !online
      ? t["com.myoxus.import.text-doc.unavailable"]()
      : (folderPermissionUnavailable ??
        (canCreate === false
          ? t["com.myoxus.import.text-doc.permission"]()
          : canCreate === undefined
            ? t["Loading"]()
            : undefined));
  const pptxUnavailable =
    workspace.flavour === "local" || !server || !online
      ? t["com.myoxus.import.pptx.unavailable"]()
      : (folderPermissionUnavailable ??
        (canCreate === false
          ? t["com.myoxus.import.text-doc.permission"]()
          : canCreate === undefined
            ? t["Loading"]()
            : undefined));
  const xlsxUnavailable =
    workspace.flavour === "local" || !server || !online
      ? t["com.myoxus.import.xlsx.unavailable"]()
      : textDocUnavailable;
  const emailUnavailable =
    workspace.flavour === "local" || !server || !online
      ? t["com.myoxus.import.email.unavailable"]()
      : (folderPermissionUnavailable ??
        (canCreate === false
          ? t["com.myoxus.import.text-doc.permission"]()
          : canCreate === undefined
            ? t["Loading"]()
            : undefined));
  const okfUnavailable =
    workspace.flavour === "local" || !server || !online
      ? t["com.myoxus.import.okf-bundle.unavailable"]()
      : canCreate === false || canOrganize === false
        ? t["com.myoxus.import.text-doc.permission"]()
        : canCreate === undefined || canOrganize === undefined
          ? t["Loading"]()
          : undefined;

  return (type: ImportType): string | undefined =>
    type === "docx" || type === "docxPage"
      ? textDocUnavailable
      : type === "xlsx"
        ? xlsxUnavailable
        : type === "pptx"
          ? pptxUnavailable
          : type === "email"
            ? emailUnavailable
            : type === "okfBundle"
              ? okfUnavailable
              : folderPermissionUnavailable;
}

/** Shared format selector menu items for workspace import dropdowns and modals. */
export function ImportMenuItems({
  onImport,
  disabled,
  targetFolderId,
}: {
  onImport: (type: ImportType) => void;
  disabled?: boolean;
  targetFolderId?: string;
}) {
  const t = useI18n();
  const getUnavailableReason = useImportFormatAvailability(targetFolderId);

  const formats = targetFolderId
    ? getFormats(t).filter(
        (opt) => opt.key !== "workspace" && opt.key !== "snapshot",
      )
    : getFormats(t);

  return (
    <>
      {formats.map((opt) => {
        const unavailableReason = getUnavailableReason(opt.key);
        const item = (
          <UI.MenuItem
            key={opt.key}
            data-testid={opt.testId}
            prefixIcon={opt.icon}
            suffixIcon={
              unavailableReason ? <Icons.InformationIcon /> : undefined
            }
            disabled={disabled}
            aria-disabled={Boolean(unavailableReason) || undefined}
            aria-description={unavailableReason}
            closeMenuOnClick={!unavailableReason}
            onSelect={() => {
              if (!unavailableReason) onImport(opt.key);
            }}
          >
            {opt.label}
          </UI.MenuItem>
        );
        return unavailableReason ? (
          <UI.Tooltip
            key={opt.key}
            content={unavailableReason}
            events={{ hover: true, focus: true, touch: false }}
          >
            {item}
          </UI.Tooltip>
        ) : (
          item
        );
      })}
    </>
  );
}

/** Per-file BPMN import diagnostics, source download, and original-ID retry view. */
export function BpmnImportStatus({
  result,
  onRetry,
  onComplete,
}: {
  result: BpmnImportResult;
  onRetry: () => void;
  onComplete: () => void;
}) {
  const t = useI18n();
  const registry = useService(MermaidDiagramsService);
  const workbench = useService(WorkbenchService).workbench;
  const creation = useLiveData(registry.creation$);

  const unfinished = result.entries.some(
    (entry) =>
      isPreservableBpmnImport(entry) && entry.creation?.status !== "ready",
  );
  const blocked = Boolean(
    creation?.failed &&
    !result.entries.some((entry) => entry.creation?.docId === creation.docId),
  );
  const firstProblemIndex = result.entries.findIndex(
    (entry) =>
      entry.inspection.status !== "accepted" ||
      entry.creation?.status !== "ready",
  );

  return (
    <UI.Stack gap="sm">
      {blocked && creation ? (
        <UI.Notice
          tone="warning"
          title={t["com.myoxus.diagrams.catalog.create-error"]()}
        >
          <UI.Stack gap="xs">
            <UI.MyoxusText>{creation.title || t["Untitled"]()}</UI.MyoxusText>
            <UI.Button
              variant="secondary"
              onClick={() => {
                onComplete();
                workbench.open(
                  `/diagrams?recoverDiagram=${encodeURIComponent(creation.docId)}`,
                  { at: "active" },
                );
              }}
            >
              {t["Retry"]()}
            </UI.Button>
          </UI.Stack>
        </UI.Notice>
      ) : null}

      <UI.Accordion
        data-testid="bpmn-import-results"
        defaultValue={
          firstProblemIndex >= 0 ? String(firstProblemIndex) : undefined
        }
      >
        {result.entries.map((entry, idx) => {
          const accepted = entry.inspection.status === "accepted";
          const ready = entry.creation?.status === "ready";
          const safe = isPreservableBpmnImport(entry);
          const tone =
            ready && accepted ? "success" : safe ? "warning" : "error";
          const badgeLabel = ready
            ? t["com.myoxus.import.status.success.title"]()
            : !safe
              ? t["com.myoxus.import.status.failed.title"]()
              : entry.creation
                ? t["com.myoxus.diagrams.catalog.create-error"]()
                : t["Pending"]();

          return (
            <UI.AccordionItem
              key={`${entry.file.name}-${idx}`}
              value={String(idx)}
            >
              <UI.AccordionControl>
                <UI.Group justify="space-between" wrap="nowrap">
                  <UI.MyoxusText truncate="end" typographySlot="body-small">
                    {entry.file.name}
                  </UI.MyoxusText>
                  <UI.Badge tone={tone}>{badgeLabel}</UI.Badge>
                </UI.Group>
              </UI.AccordionControl>
              <UI.AccordionPanel>
                <UI.Stack gap="xs">
                  {ready && !accepted ? (
                    <UI.MyoxusText typographySlot="body-small" tone="secondary">
                      {t["com.myoxus.editor.bpmn.source-error"]()}
                    </UI.MyoxusText>
                  ) : null}
                  {entry.inspection.status !== "accepted" ? (
                    <UI.MyoxusText typographySlot="caption" tone="secondary">
                      {bpmnSourceErrorText(t, entry.inspection.error.code)}
                    </UI.MyoxusText>
                  ) : null}
                  <UI.Group justify="flex-start">
                    <UI.Button
                      variant="secondary"
                      onClick={() => downloadBlob(entry.file, entry.file.name)}
                    >
                      {t["com.myoxus.attachment.download"]()}
                    </UI.Button>
                  </UI.Group>
                </UI.Stack>
              </UI.AccordionPanel>
            </UI.AccordionItem>
          );
        })}
      </UI.Accordion>

      <UI.DialogFooterActions>
        {unfinished ? (
          <UI.Button variant="primary" disabled={blocked} onClick={onRetry}>
            {t["Retry"]()}
          </UI.Button>
        ) : null}
        <UI.Button
          variant={unfinished ? "secondary" : "primary"}
          onClick={onComplete}
        >
          {t["Complete"]()}
        </UI.Button>
      </UI.DialogFooterActions>
    </UI.Stack>
  );
}

/** Completion banner surfacing non-empty Markdown conversion diagnostics. */
export function SuccessStatus({
  result,
  onComplete,
}: {
  result: ImportResult;
  onComplete: () => void;
}) {
  const t = useI18n();
  const d = result.markdownDiagnostics;
  const lines =
    d && hasMarkdownImportDiagnostics(d)
      ? [
          (d.unresolvedReferences || d.unsupportedReferences) &&
            t["com.myoxus.import.markdown.reference-diagnostics.message"]({
              unresolved: String(d.unresolvedReferences),
              unsupported: String(d.unsupportedReferences),
            }),
          (d.unsupportedAnnotations || d.normalizedAnnotations) &&
            t["com.myoxus.markdown.annotation-diagnostics.message"]({
              unsupported: String(d.unsupportedAnnotations ?? 0),
              normalized: String(d.normalizedAnnotations ?? 0),
            }),
          d.unsupportedCallouts &&
            t["com.myoxus.markdown.callout-diagnostics"]({
              count: String(d.unsupportedCallouts),
            }),
          d.unsupportedMath &&
            t["com.myoxus.markdown.math-diagnostics"]({
              count: String(d.unsupportedMath),
            }),
          d.unsupportedTables &&
            t["com.myoxus.markdown.table-diagnostics"]({
              count: String(d.unsupportedTables),
            }),
        ].filter((v): v is string => Boolean(v))
      : [];

  return (
    <UI.Stack gap="sm">
      <UI.Alert
        color={lines.length > 0 ? "myoxusWarning" : "myoxusSuccess"}
        title={t["com.myoxus.import.status.success.title"]()}
      >
        <UI.Stack gap="xs">
          <UI.MyoxusText>
            {t["com.myoxus.import.status.success.message"]()}
          </UI.MyoxusText>
          {lines.map((line) => (
            <UI.MyoxusText key={line} typographySlot="caption" tone="secondary">
              {line}
            </UI.MyoxusText>
          ))}
        </UI.Stack>
      </UI.Alert>
      <UI.DialogFooterActions>
        <UI.Button variant="primary" onClick={onComplete}>
          {t["Complete"]()}
        </UI.Button>
      </UI.DialogFooterActions>
    </UI.Stack>
  );
}

/** Callable hook orchestrating document imports (Markdown, HTML, Zip, Office, PPTX, E-Mail, BPMN, Mermaid, Workspace). */
export function useWorkspaceImport({
  returnFocusRef,
  targetFolderId,
  onComplete,
  onError,
  onStatusChange,
  docxPresentation = "notification",
  onWorkbook,
}: {
  returnFocusRef?: RefObject<HTMLElement | null>;
  targetFolderId?: string;
  onComplete?: (result: ImportResult) => void;
  onError?: (
    error: string | null,
    options?: { readonly uncertain?: boolean },
  ) => void;
  onStatusChange?: (status: ImportStatus) => void;
  onWorkbook?: (id: string) => void;
  docxPresentation?: "dialog" | "notification";
} = {}) {
  const workspace = useService(WorkspaceService).workspace;
  const docsService = useService(DocsService);
  const t = useI18n();
  const guardService = useService(GuardService);
  const diagramRegistry = useService(MermaidDiagramsService);
  const workspaceServer = useService(WorkspaceServerService);
  const defaultServer = useService(DefaultServerService);
  const globalDialogs = useService(GlobalDialogService);
  const workspaceDialogs = useServiceOptional(WorkspaceDialogService);
  const organizeService = useServiceOptional(OrganizeService);
  const structureTreeStateService = useServiceOptional(
    StructureTreeStateService,
  );
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const { jumpToPage } = useNavigateHelper();
  const mountedRef = useRef(true);
  const emailBusyRef = useRef(false);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const runDocx = useOwnedDocxImport({
    onComplete,
    presentation: docxPresentation,
    targetFolderId,
  });
  const runPptx = useOwnedPptxImport({
    onComplete,
    presentation: docxPresentation,
    targetFolderId,
  });

  return useCallback(
    async (
      type: ImportType,
      droppedFiles?: File[],
    ): Promise<ImportResult | undefined> => {
      if (type === "okfBundle") {
        if (!workspaceDialogs) return undefined;
        return new Promise((resolve) =>
          workspaceDialogs.open(
            "okf-bundle-import",
            {
              ...(targetFolderId ? { targetFolderId } : {}),
              returnFocusRef,
            },
            (result) => {
              if (result?.imported) {
                const effectiveFolderId =
                  result.targetFolderId ?? targetFolderId;
                if (effectiveFolderId && organizeService) {
                  expandFolderBranchInSidebar(
                    organizeService,
                    structureTreeStateService,
                    effectiveFolderId,
                  );
                  organizeService.notifyFolderImportCompleted();
                }
              }
              resolve(undefined);
            },
          ),
        );
      }
      if (type === "workspace") {
        track.$.navigationPanel.workspaceList.createWorkspace({
          control: "import",
        });
        return new Promise((resolve) =>
          globalDialogs.open(
            "import-workspace",
            { returnFocusRef },
            (payload: { workspace: WorkspaceMetadata } | undefined) => {
              if (payload) {
                jumpToPage(payload.workspace.id, "home");
                resolve({ docIds: [], isWorkspaceFile: true });
              } else resolve(undefined);
            },
          ),
        );
      }
      if (type === "xlsx") {
        const selectXlsx = droppedFiles?.length
          ? async () => droppedFiles[0]
          : async () => (await openFilesWith("Excel", false))?.[0];
        const id = targetFolderId
          ? docsService.startXlsxImport(selectXlsx, {
              folderId: targetFolderId,
            })
          : docsService.startXlsxImport(selectXlsx);
        if (id) {
          const activeFolderId =
            docsService.xlsxImport$?.value?.operationId === id
              ? docsService.xlsxImport$.value.folderId
              : targetFolderId;
          if (onWorkbook) onWorkbook(id);
          else
            workspaceDialogs?.open("import", {
              xlsxId: id,
              ...(activeFolderId ? { targetFolderId: activeFolderId } : {}),
              returnFocusRef,
            });
        }
        return;
      }
      if (type === "docx") {
        await runDocx(droppedFiles?.[0], "text_doc");
        return undefined;
      }
      if (type === "docxPage") {
        await runDocx(droppedFiles?.[0], "page");
        return undefined;
      }
      if (type === "pptx") {
        await runPptx(droppedFiles?.[0]);
        return undefined;
      }
      if (type === "email") {
        const isDialog = docxPresentation === "dialog";
        if (emailBusyRef.current) {
          if (!isDialog) {
            UI.notify({
              title: t["com.myoxus.import.status.importing.title"](),
            });
          }
          return undefined;
        }
        emailBusyRef.current = true;
        if (!isDialog || mountedRef.current) {
          onStatusChange?.("importing");
        }
        let progressToastId: string | null = null;
        try {
          let selectedFile: File | undefined;
          try {
            selectedFile = droppedFiles?.length
              ? droppedFiles[0]
              : (await openFilesWith("Email", false))?.[0];
          } catch (err) {
            if (err instanceof Error && err.name === "AbortError") {
              if (!isDialog || mountedRef.current) onStatusChange?.("idle");
              return undefined;
            }
            if (!isDialog) {
              onError?.(null);
            } else if (mountedRef.current) {
              onError?.(null);
              onStatusChange?.("error");
            }
            return undefined;
          }
          if (!selectedFile) {
            if (!isDialog || mountedRef.current) onStatusChange?.("idle");
            return undefined;
          }
          const originView = workbench?.activeView$?.value;
          const originPath = workbench?.location$?.value?.pathname ?? "/";
          if (!isDialog) {
            progressToastId = `email-import-${workspace.id}-${nanoid()}`;
            UI.notify(
              {
                title: t["com.myoxus.import.status.importing.title"](),
                message: selectedFile.name,
              },
              { id: progressToastId, duration: 0 },
            );
          }
          try {
            const outcome = targetFolderId
              ? await docsService.importEmail(selectedFile, {
                  folderId: targetFolderId,
                })
              : await docsService.importEmail(selectedFile);
            const navigatedAway = Boolean(
              workbench &&
              ((workbench.activeView$ &&
                workbench.activeView$.value !== originView) ||
                (workbench.location$ &&
                  (workbench.location$.value?.pathname ?? "/") !== originPath)),
            );
            if (outcome.status === "complete") {
              if (targetFolderId && organizeService) {
                expandFolderBranchInSidebar(
                  organizeService,
                  structureTreeStateService,
                  targetFolderId,
                );
                organizeService.markRecentlyImportedDocs([outcome.id]);
                organizeService.notifyFolderImportCompleted();
              }
              const res: ImportResult = {
                docIds: [outcome.id],
                email: outcome,
                emailNavigatedAway: navigatedAway,
              };
              if (!isDialog || mountedRef.current) {
                onComplete?.(res);
                if (!isDialog || mountedRef.current) {
                  onStatusChange?.("success");
                }
              } else {
                notifyEmailImportResult(t, outcome, {
                  onOpen: () => jumpToPage(outcome.workspaceId, outcome.id),
                  onInspect: () => jumpToPage(outcome.workspaceId, "all"),
                });
              }
              return res;
            }
            const message = formatEmailImportErrorMessage(t, outcome.reason);
            const uncertain = outcome.reason === "unknown";
            if (!isDialog || mountedRef.current) {
              onError?.(message, { uncertain });
              if (isDialog && mountedRef.current) {
                onStatusChange?.("error");
              }
            } else if (uncertain) {
              UI.notify.warning({
                title: t["com.myoxus.import.text-doc.unknown-title"](),
                message,
              });
            } else {
              UI.notify.error({
                title: t["com.myoxus.import.status.failed.title"](),
                message,
              });
            }
            return undefined;
          } catch {
            if (!isDialog || mountedRef.current) {
              onError?.(null);
              if (isDialog && mountedRef.current) {
                onStatusChange?.("error");
              }
            } else {
              UI.notify.error({
                title: t["com.myoxus.import.status.failed.title"](),
                message: t["com.myoxus.import.status.failed.message"](),
              });
            }
            return undefined;
          }
        } finally {
          emailBusyRef.current = false;
          if (progressToastId) UI.notify.dismiss(progressToastId);
        }
      }

      onStatusChange?.("importing");
      const access = new CoreDocEmbedProvider(
        guardService,
        docsService,
        workspace,
      );
      try {
        const collection = workspace.docCollection;
        const schema = getMyoxusWorkspaceSchema();
        const extensions = getStoreManager().config.init().value.get("store");

        const specs: Record<
          Exclude<
            ImportType,
            | "docx"
            | "docxPage"
            | "xlsx"
            | "pptx"
            | "email"
            | "workspace"
            | "okfBundle"
          >,
          [
            Parameters<typeof openFilesWith>[0],
            boolean,
            (files: File[]) => Promise<ImportResult>,
          ]
        > = {
          bpmn: [
            "Bpmn",
            true,
            async (files) => {
              const bpmn = await runBpmnImport(
                diagramRegistry,
                await prepareBpmnImport(files),
              );
              return { docIds: bpmn.docIds, bpmn };
            },
          ],
          mermaid: [
            "Mermaid",
            true,
            async (files) => ({
              docIds: await importMermaidFilesToDocs({ collection, files }),
            }),
          ],
          markdown: [
            "Markdown",
            true,
            async (files) => {
              const docIds: string[] = [];
              const markdownDiagnostics = emptyMarkdownImportDiagnostics();
              for (const file of files) {
                const out = await MarkdownTransformer.importMarkdownToDoc({
                  collection,
                  schema,
                  markdown: await file.text(),
                  fileName: file.name.replace(/\.(md|markdown)$/i, ""),
                  extensions,
                  access,
                });
                const docId = typeof out === "string" ? out : out?.docId;
                const diagnostics =
                  typeof out === "string" ? undefined : out?.diagnostics;
                if (diagnostics) {
                  markdownDiagnostics.unresolvedReferences +=
                    diagnostics.unresolvedReferences;
                  markdownDiagnostics.unsupportedReferences +=
                    diagnostics.unsupportedReferences;
                  for (const key of [
                    "unsupportedAnnotations",
                    "normalizedAnnotations",
                    "unsupportedCallouts",
                    "unsupportedMath",
                    "unsupportedTables",
                  ] as const) {
                    if (diagnostics[key]) {
                      markdownDiagnostics[key] =
                        (markdownDiagnostics[key] ?? 0) + diagnostics[key];
                    }
                  }
                }
                if (docId) docIds.push(docId);
              }
              return {
                docIds,
                markdownDiagnostics: hasMarkdownImportDiagnostics(
                  markdownDiagnostics,
                )
                  ? markdownDiagnostics
                  : undefined,
              };
            },
          ],
          markdownZip: [
            "Zip",
            false,
            async ([imported]) => {
              const out = await MarkdownTransformer.importMarkdownZip({
                collection,
                schema,
                imported,
                extensions,
                access,
              });
              return {
                docIds: Array.isArray(out) ? out : out.docIds,
                markdownDiagnostics: Array.isArray(out)
                  ? undefined
                  : out.diagnostics,
              };
            },
          ],
          html: [
            "Html",
            true,
            async (files) => {
              const docIds: string[] = [];
              for (const file of files) {
                const id = await HtmlTransformer.importHTMLToDoc({
                  collection,
                  schema,
                  html: await file.text(),
                  fileName: file.name.replace(/\.html?$/i, ""),
                  extensions,
                });
                if (id) docIds.push(id);
              }
              return { docIds };
            },
          ],
          snapshot: [
            "Zip",
            false,
            async ([picked]) => {
              const hooks =
                workspace.flavour !== "local"
                  ? await snapshotLabelImportHooks(
                      workspace,
                      docsService,
                      (
                        workspaceServer.server ?? defaultServer.server
                      ).scope.get(GraphQLService),
                      picked,
                    )
                  : undefined;
              const docs = await ZipTransformer.importDocs(
                collection,
                schema,
                picked,
                hooks,
              );
              return {
                docIds: docs
                  .filter((d): d is NonNullable<typeof d> => Boolean(d))
                  .map((d) => d.id),
              };
            },
          ],
        };

        const [acceptType, multiple, run] = specs[type];
        const files = droppedFiles?.length
          ? multiple
            ? droppedFiles
            : [droppedFiles[0]]
          : ((await openFilesWith(acceptType, multiple)) ?? []);
        if (!files.length) {
          onStatusChange?.("idle");
          return undefined;
        }
        const res = await run(files);
        if (targetFolderId && type !== "snapshot" && res.docIds.length > 0) {
          linkDocIdsIntoFolder(
            organizeService,
            structureTreeStateService,
            targetFolderId,
            res.docIds,
          );
        }
        onComplete?.(res);
        onStatusChange?.("success");
        return res;
      } catch (err) {
        if (err instanceof Error && err.name === "AbortError") {
          onStatusChange?.("idle");
          return undefined;
        }
        onError?.(err instanceof Error && err.message ? err.message : null);
        onStatusChange?.("error");
        return undefined;
      } finally {
        access.dispose();
      }
    },
    [
      defaultServer,
      diagramRegistry,
      docsService,
      docxPresentation,
      globalDialogs,
      guardService,
      jumpToPage,
      onComplete,
      onError,
      onStatusChange,
      organizeService,
      returnFocusRef,
      runDocx,
      runPptx,
      structureTreeStateService,
      t,
      targetFolderId,
      onWorkbook,
      workbench,
      workspace,
      workspaceDialogs,
      workspaceServer,
    ],
  );
}

/** Document import modal backed by `useWorkspaceImport` and Facade primitives. */
export function ImportDialog({
  close,
  bpmnImport,
  xlsxId,
  targetFolderId,
  returnFocusRef,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["import"]>) {
  const t = useI18n();
  const docsService = useService(DocsService);
  const diagramRegistry = useService(MermaidDiagramsService);
  const workbench = useService(WorkbenchService).workbench;
  const workspace = useService(WorkspaceService).workspace;
  const organizeService = useServiceOptional(OrganizeService);
  const structureTreeStateService = useServiceOptional(
    StructureTreeStateService,
  );
  const { jumpToPage } = useNavigateHelper();
  const [workbookId, setWorkbookId] = useState(xlsxId);
  const workbook = useLiveData(docsService.xlsxImport$ ?? null);
  const notifiedWorkbookFolderRef = useRef<string | null>(null);
  useEffect(() => {
    const authoritativeFolderId = workbook?.folderId;
    if (
      !authoritativeFolderId ||
      !organizeService ||
      !workbook ||
      workbookId !== workbook.operationId ||
      workbook.status !== "complete" ||
      notifiedWorkbookFolderRef.current === workbook.operationId
    ) {
      return;
    }
    notifiedWorkbookFolderRef.current = workbook.operationId;
    expandFolderBranchInSidebar(
      organizeService,
      structureTreeStateService,
      authoritativeFolderId,
    );
    organizeService.markRecentlyImportedDocs([workbook.id]);
    organizeService.notifyFolderImportCompleted();
  }, [organizeService, structureTreeStateService, workbook, workbookId]);
  const getUnavailableReason = useImportFormatAvailability(targetFolderId);
  const textDocAttempt = useLiveData(docsService.docxImport$);
  const pptxAttempt = useLiveData(docsService.pptxImport$ ?? null);
  const [textDocActive, setTextDocActive] = useState(
    textDocAttempt?.status === "selecting" ||
      textDocAttempt?.status === "importing",
  );
  const [pptxActive, setPptxActive] = useState(
    pptxAttempt?.status === "selecting" || pptxAttempt?.status === "importing",
  );
  const [machine, setMachine] = useState<{
    status: ImportStatus;
    error: string | null;
    uncertain: boolean;
    result: ImportResult | null;
  }>(() => ({
    status: bpmnImport ? "success" : "idle",
    error: null,
    uncertain: false,
    result: bpmnImport ? { docIds: bpmnImport.docIds, bpmn: bpmnImport } : null,
  }));

  const runImport = useWorkspaceImport({
    docxPresentation: "dialog",
    onWorkbook: setWorkbookId,
    returnFocusRef,
    targetFolderId,
    onStatusChange: (s) => {
      if (s === "importing") {
        setMachine((m) => ({
          ...m,
          status: "importing",
          error: null,
          uncertain: false,
        }));
      }
      if (s === "idle") {
        setMachine({
          status: "idle",
          error: null,
          uncertain: false,
          result: null,
        });
      }
    },
    onComplete: (result) =>
      setMachine({
        status: "success",
        error: null,
        uncertain: false,
        result,
      }),
    onError: (err, options) =>
      setMachine((m) => ({
        ...m,
        status: "error",
        error: err,
        uncertain: Boolean(options?.uncertain),
      })),
  });

  const handleSelectOption = (type: ImportType, droppedFiles?: File[]) => {
    if (type === "okfBundle") {
      close();
      void runImport(type, droppedFiles);
      return;
    }
    setWorkbookId(undefined);
    setTextDocActive(type === "docx" || type === "docxPage");
    setPptxActive(type === "pptx");
    void runImport(type, droppedFiles);
  };

  const handleRetryBpmn = async () => {
    const current = machine.result?.bpmn;
    if (!current) return;
    setMachine((m) => ({ ...m, status: "importing", error: null }));
    const previousDocIds = new Set(current.docIds);
    try {
      const bpmn = await runBpmnImport(diagramRegistry, current);
      if (targetFolderId) {
        const newlyCreatedDocIds = bpmn.docIds.filter(
          (id) => !previousDocIds.has(id),
        );
        if (newlyCreatedDocIds.length > 0) {
          linkDocIdsIntoFolder(
            organizeService,
            structureTreeStateService,
            targetFolderId,
            newlyCreatedDocIds,
          );
        }
      }
      setMachine({
        status: "success",
        error: null,
        uncertain: false,
        result: { docIds: bpmn.docIds, bpmn },
      });
    } finally {
      setMachine((m) =>
        m.status === "importing" ? { ...m, status: "success" } : m,
      );
    }
  };

  const handleRetry = () => {
    setTextDocActive(false);
    setPptxActive(false);
    setMachine({ status: "idle", error: null, uncertain: false, result: null });
  };

  const closeEmailResultWithoutNavigating = (email: EmailImportComplete) => {
    if (email.ready) {
      close({ docIds: [email.id], opened: true });
    } else {
      close();
    }
    if (returnFocusRef) {
      requestAnimationFrame(() => returnFocusRef.current?.focus());
    }
  };

  const blockingImport =
    !textDocActive && !pptxActive && machine.status === "importing";

  return (
    <UI.Modal
      open
      width="md"
      title={t["Import"]()}
      withoutCloseButton={blockingImport}
      persistent={blockingImport}
      contentOptions={{
        ["data-testid" as string]: "import-modal",
        "aria-label": t["Import"](),
      }}
      onOpenChange={(open: boolean) => {
        if (!open) {
          if (
            workbook &&
            workbookId === workbook.operationId &&
            workbook.status !== "reading" &&
            !(workbook.status === "error" && workbook.reason === "uncertain")
          ) {
            docsService.cancelXlsxImport(workbookId);
          }
          if (textDocActive && docsService.docxImport$.value) {
            showDocxImportNotification(docsService, jumpToPage);
            close();
            return;
          }
          if (pptxActive && docsService.pptxImport$?.value) {
            showPptxImportNotification(docsService, jumpToPage);
            close();
            return;
          }
          if (machine.result?.email) {
            closeEmailResultWithoutNavigating(machine.result.email);
            return;
          }
          close(machine.result ?? undefined);
          if (!machine.result && returnFocusRef)
            requestAnimationFrame(() => returnFocusRef.current?.focus());
        }
      }}
    >
      <UI.Stack
        data-testid="import-dialog"
        data-myoxus-ui-role="import-dialog-content"
      >
        {workbook && workbookId === workbook.operationId ? (
          <XlsxImportStatus
            attempt={workbook}
            onCancel={() => docsService.cancelXlsxImport(workbookId)}
            onRetry={() => docsService.retryXlsxImport(workbookId)}
            onSelect={() => {
              docsService.cancelXlsxImport(workbookId);
              handleSelectOption("xlsx");
            }}
            onOpen={(sheetId, address) => {
              if (
                docsService.xlsxImport$.value !== workbook ||
                workbook.status !== "complete" ||
                !workbook.info
              )
                return;
              const query = new URLSearchParams();
              if (sheetId) {
                query.set("sheet", sheetId);
                query.set("revision", workbook.info.revisionId);
                if (address) query.set("cell", address);
              }
              docsService.cancelXlsxImport(workbookId);
              close({ docIds: [workbook.id], opened: true });
              workbench.open(
                {
                  pathname: "/" + encodeURIComponent(workbook.id),
                  search: query.toString(),
                },
                { at: "active" },
              );
            }}
          />
        ) : textDocActive && textDocAttempt ? (
          <DocxImportStatus
            attempt={textDocAttempt}
            onOpen={() => {
              if (textDocAttempt.status !== "complete") return;
              close({ docIds: [textDocAttempt.id], opened: true });
              jumpToPage(textDocAttempt.workspaceId, textDocAttempt.id);
            }}
            onInspect={() => {
              close();
              jumpToPage(textDocAttempt.workspaceId, "all");
              showDocxImportNotification(docsService, jumpToPage);
            }}
            onSelect={() =>
              handleSelectOption(
                textDocAttempt.mode === "page" ? "docxPage" : "docx",
              )
            }
            onUnlock={(password) => {
              void docsService.retryOfficeImportWithPassword(
                textDocAttempt.attemptId,
                password,
              );
            }}
          />
        ) : pptxActive && pptxAttempt ? (
          <PptxImportStatus
            attempt={pptxAttempt}
            onOpen={() => {
              if (pptxAttempt.status !== "complete") return;
              close({ docIds: [pptxAttempt.id], opened: true });
              if (
                pptxAttempt.workspaceId === workspace.id &&
                typeof workbench.openDoc === "function"
              ) {
                workbench.openDoc({
                  docId: pptxAttempt.id,
                  mode: "edgeless",
                });
              } else {
                jumpToPage(pptxAttempt.workspaceId, pptxAttempt.id);
              }
            }}
            onInspect={() => {
              close();
              jumpToPage(pptxAttempt.workspaceId, "all");
              showPptxImportNotification(docsService, jumpToPage);
            }}
            onSelect={() => handleSelectOption("pptx")}
          />
        ) : machine.status === "importing" ? (
          <UI.Stack align="center" gap="sm" py="md">
            <UI.MyoxusLoader />
            <UI.MyoxusText>
              {t["com.myoxus.import.status.importing.title"]()}
            </UI.MyoxusText>
          </UI.Stack>
        ) : machine.status === "success" && machine.result ? (
          machine.result.bpmn ? (
            <BpmnImportStatus
              result={machine.result.bpmn}
              onRetry={() => void handleRetryBpmn()}
              onComplete={() => close(machine.result ?? undefined)}
            />
          ) : machine.result.email ? (
            <EmailImportStatus
              result={machine.result.email}
              onOpen={() => {
                const email = machine.result?.email;
                if (!email) return;
                close({ docIds: [email.id], opened: true });
                jumpToPage(email.workspaceId, email.id);
              }}
              onInspect={() => {
                const email = machine.result?.email;
                if (!email) return;
                close();
                jumpToPage(email.workspaceId, "all");
              }}
              onComplete={() => {
                const email = machine.result?.email;
                if (!email) {
                  close();
                  return;
                }
                closeEmailResultWithoutNavigating(email);
              }}
            />
          ) : (
            <SuccessStatus
              result={machine.result}
              onComplete={() => close(machine.result ?? undefined)}
            />
          )
        ) : machine.status === "error" ? (
          <UI.Stack gap="sm">
            <UI.Alert
              color={machine.uncertain ? "myoxusWarning" : "myoxusError"}
              title={
                machine.uncertain
                  ? t["com.myoxus.import.text-doc.unknown-title"]()
                  : t["com.myoxus.import.status.failed.title"]()
              }
            >
              {machine.error || t["com.myoxus.import.status.failed.message"]()}
            </UI.Alert>
            <UI.DialogFooterActions>
              <UI.Button onClick={() => close()}>{t["Cancel"]()}</UI.Button>
              {machine.uncertain ? (
                <UI.Button
                  variant="primary"
                  onClick={() => {
                    close();
                    jumpToPage(workspace.id, "all");
                  }}
                >
                  {t["All content"]()}
                </UI.Button>
              ) : (
                <UI.Button variant="primary" onClick={handleRetry}>
                  {t["Retry"]()}
                </UI.Button>
              )}
            </UI.DialogFooterActions>
          </UI.Stack>
        ) : (
          <UI.Dropzone
            activateOnClick={false}
            activateOnKeyboard={false}
            enablePointerEvents
            data-myoxus-ui-role="import-dialog-dropzone"
            onDrop={(files) => {
              const detected = inferDroppedImportType(files);
              if (detected) {
                const unavailableReason = getUnavailableReason(detected);
                if (unavailableReason) {
                  UI.notify.error({
                    title: t["com.myoxus.import.status.failed.title"](),
                    message: unavailableReason,
                  });
                  return;
                }
                handleSelectOption(detected, files);
                return;
              }
              UI.notify.error({
                title: t["com.myoxus.import.status.failed.title"](),
                message: files[0]?.name,
              });
            }}
          >
            <UI.MyoxusText tone="secondary">
              {t["com.myoxus.import.drop"]()}
            </UI.MyoxusText>
            <UI.MenuPanel panelWidth="wide">
              <ImportMenuItems
                targetFolderId={targetFolderId}
                onImport={(type) => handleSelectOption(type)}
              />
            </UI.MenuPanel>
          </UI.Dropzone>
        )}
      </UI.Stack>
    </UI.Modal>
  );
}
