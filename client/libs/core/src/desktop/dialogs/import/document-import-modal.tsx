// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { getStoreManager } from "@myoxus/core/editor/manager/store";
import {
  type DialogComponentProps,
  GlobalDialogService,
  type WORKSPACE_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs";
import { CoreDocEmbedProvider } from "@myoxus/core/modules/doc";
import {
  type DocxImportAttempt,
  DocsService,
} from "@myoxus/core/modules/doc/services/docs";
import { GuardService } from "@myoxus/core/modules/permissions";
import { MermaidDiagramsService } from "@myoxus/core/modules/mermaid-diagrams";
import {
  type BpmnImportResult,
  prepareBpmnImport,
  runBpmnImport,
} from "@myoxus/core/modules/mermaid-diagrams/services/bpmn-import";
import { importMermaidFilesToDocs } from "@myoxus/core/modules/mermaid-diagrams/services/mermaid-import";
import {
  DefaultServerService,
  GraphQLService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import {
  getMyoxusWorkspaceSchema,
  type WorkspaceMetadata,
  WorkspaceService,
} from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import * as Icons from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import {
  HtmlTransformer,
  MarkdownTransformer,
  ZipTransformer,
} from "@virgultum/editor/interchange";
import {
  hasMarkdownImportDiagnostics,
  type MarkdownImportDiagnostics,
} from "@virgultum/editor/shared/adapters";
import {
  type ReactElement,
  type RefObject,
  type SVGAttributes,
  useCallback,
  useState,
} from "react";

import { DocxImportStatus, useOwnedDocxImport } from "./docx-result";
import { snapshotLabelImportHooks } from "./import-labels";

export type ImportType =
  | "markdown"
  | "mermaid"
  | "bpmn"
  | "markdownZip"
  | "snapshot"
  | "html"
  | "docx"
  | "workspace";
export type ImportStatus = "idle" | "importing" | "success" | "error";
export type ImportResult = {
  readonly docIds: string[];
  readonly entryId?: string;
  readonly rootFolderId?: string;
  readonly isWorkspaceFile?: boolean;
  readonly docx?: Extract<DocxImportAttempt, { status: "complete" }>;
  readonly bpmn?: BpmnImportResult;
  readonly markdownDiagnostics?: MarkdownImportDiagnostics;
};

type FormatDef = {
  key: ImportType;
  label: string;
  testId: string;
  icon: ReactElement<SVGAttributes<SVGElement>>;
};

const ICONS: Record<ImportType, () => ReactElement<SVGAttributes<SVGElement>>> =
  {
    bpmn: () => <Icons.WorkflowIcon />,
    markdown: () => <Icons.FileIconMdIcon />,
    mermaid: () => <Icons.FileIconMdIcon />,
    markdownZip: () => <Icons.FileIconZipIcon />,
    html: () => <Icons.FileIconHtmlIcon />,
    docx: () => <Icons.FileIconDocxIcon />,
    snapshot: () => <Icons.FileIconZipIcon />,
    workspace: () => <Icons.ArchiveRestoreIcon />,
  };

const FORMAT_ROWS: ReadonlyArray<[ImportType, string | null, string]> = [
  ["bpmn", "com.myoxus.editor.bpmn.slash-name", "bpmn"],
  ["markdown", "com.myoxus.import.markdown-files", "markdown-files"],
  ["mermaid", null, "mermaid"],
  [
    "markdownZip",
    "com.myoxus.import.markdown-with-media-files",
    "markdown-with-media-files",
  ],
  ["html", "com.myoxus.import.html-files", "html-files"],
  ["docx", "com.myoxus.import.docx", "word-document"],
  ["snapshot", "com.myoxus.import.snapshot", "snapshot"],
  ["workspace", "com.myoxus.cmdk.import-workspace", "workspace"],
];

function getFormats(t: ReturnType<typeof useI18n>): FormatDef[] {
  return FORMAT_ROWS.map(([key, i18nKey, slug]) => ({
    key,
    label: i18nKey
      ? (t as Record<string, () => string>)[i18nKey]()
      : "Mermaid diagrams (.mmd)",
    testId: `editor-option-menu-import-${slug}`,
    icon: ICONS[key](),
  }));
}

const pickFiles = (accept: string, multiple: boolean): Promise<File[]> =>
  new Promise((resolve) => {
    const input = Object.assign(document.createElement("input"), {
      type: "file",
      accept,
      multiple,
    });
    input.onchange = () => resolve(Array.from(input.files ?? []));
    input.oncancel = () => resolve([]);
    input.click();
  });

const hasBpmnFailures = (r?: BpmnImportResult) =>
  Boolean(
    r?.entries.some(
      (e) => e.creation?.status === "failed" || !e.inspection.source,
    ),
  );

/** Shared format selector menu items for workspace import dropdowns. */
export function ImportMenuItems({
  onImport,
  disabled,
}: {
  onImport: (type: ImportType) => void;
  disabled?: boolean;
}) {
  const t = useI18n();
  return (
    <>
      {getFormats(t).map((opt) => (
        <UI.MenuItem
          key={opt.key}
          data-testid={opt.testId}
          prefixIcon={opt.icon}
          disabled={disabled}
          onSelect={() => onImport(opt.key)}
        >
          {opt.label}
        </UI.MenuItem>
      ))}
    </>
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

/** Callable hook orchestrating document imports (Markdown, HTML, Zip, DOCX, BPMN, Mermaid, Workspace). */
export function useWorkspaceImport({
  returnFocusRef,
  onComplete,
  onError,
  onStatusChange,
  docxPresentation = "notification",
}: {
  returnFocusRef?: RefObject<HTMLElement | null>;
  onComplete?: (result: ImportResult) => void;
  onError?: (error: string | null) => void;
  onStatusChange?: (status: ImportStatus) => void;
  docxPresentation?: "dialog" | "notification";
} = {}) {
  const workspace = useService(WorkspaceService).workspace;
  const docsService = useService(DocsService);
  const guardService = useService(GuardService);
  const diagramRegistry = useService(MermaidDiagramsService);
  const workspaceServer = useService(WorkspaceServerService);
  const defaultServer = useService(DefaultServerService);
  const globalDialogs = useService(GlobalDialogService);
  const { jumpToPage } = useNavigateHelper();
  const runDocx = useOwnedDocxImport({
    onComplete,
    presentation: docxPresentation,
  });

  return useCallback(
    async (type: ImportType): Promise<ImportResult | undefined> => {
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
      if (type === "docx") {
        await runDocx();
        return undefined;
      }

      onStatusChange?.("importing");
      try {
        const collection = workspace.docCollection;
        const schema = getMyoxusWorkspaceSchema();
        const extensions = getStoreManager().config.init().value.get("store");
        const access = new CoreDocEmbedProvider(
          guardService,
          docsService,
          workspace,
        );

        const specs: Record<
          Exclude<ImportType, "docx" | "workspace">,
          [string, boolean, (files: File[]) => Promise<ImportResult>]
        > = {
          bpmn: [
            ".bpmn,.xml",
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
            ".mmd,.mermaid",
            true,
            async (files) => ({
              docIds: await importMermaidFilesToDocs({ collection, files }),
            }),
          ],
          markdown: [
            ".md,.markdown",
            true,
            async (files) => {
              const docIds: string[] = [];
              let markdownDiagnostics: MarkdownImportDiagnostics | undefined;
              for (const file of files) {
                const out = await MarkdownTransformer.importMarkdownToDoc({
                  collection,
                  schema,
                  markdown: await file.text(),
                  fileName: file.name.replace(/\.(md|markdown)$/i, ""),
                  extensions,
                  access,
                });
                if (typeof out === "string") docIds.push(out);
                else if (out?.docId) {
                  docIds.push(out.docId);
                  markdownDiagnostics = out.diagnostics ?? markdownDiagnostics;
                }
              }
              return { docIds, markdownDiagnostics };
            },
          ],
          markdownZip: [
            ".zip",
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
            ".html,.htm",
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
            ".zip",
            false,
            async ([picked]) => {
              const graphql = (
                workspaceServer.server ?? defaultServer.server
              ).scope.get(GraphQLService);
              const hooks = await snapshotLabelImportHooks(
                workspace,
                docsService,
                graphql,
                picked,
              );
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

        const [accept, multiple, run] = specs[type];
        const files = await pickFiles(accept, multiple);
        if (!files.length) return (onStatusChange?.("idle"), undefined);
        const res = await run(files);
        onComplete?.(res);
        onStatusChange?.(hasBpmnFailures(res.bpmn) ? "error" : "success");
        return res;
      } catch (err) {
        onError?.(err instanceof Error ? err.message : "Import failed");
        onStatusChange?.("error");
        return undefined;
      }
    },
    [
      defaultServer,
      diagramRegistry,
      docsService,
      globalDialogs,
      guardService,
      jumpToPage,
      onComplete,
      onError,
      onStatusChange,
      returnFocusRef,
      runDocx,
      workspace,
      workspaceServer,
    ],
  );
}

/** Document import modal backed by `useWorkspaceImport` and Facade primitives. */
export function ImportDialog({
  close,
  bpmnImport,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["import"]>) {
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const docsService = useService(DocsService);
  const { jumpToPage } = useNavigateHelper();
  const docxAttempt = useLiveData(docsService.docxImport$);
  const [machine, setMachine] = useState<{
    status: ImportStatus;
    error: string | null;
    result: ImportResult | null;
  }>(() => ({
    status: bpmnImport
      ? hasBpmnFailures(bpmnImport)
        ? "error"
        : "success"
      : "idle",
    error: null,
    result: bpmnImport ? { docIds: bpmnImport.docIds, bpmn: bpmnImport } : null,
  }));

  const runImport = useWorkspaceImport({
    docxPresentation: "dialog",
    onStatusChange: (s) => {
      if (s === "importing")
        setMachine((m) => ({ ...m, status: "importing", error: null }));
      if (s === "idle")
        setMachine({ status: "idle", error: null, result: null });
    },
    onComplete: (result) =>
      setMachine({
        status: hasBpmnFailures(result.bpmn) ? "error" : "success",
        error: null,
        result,
      }),
    onError: (err) =>
      setMachine((m) => ({
        ...m,
        status: "error",
        error: err ?? "Import failed",
      })),
  });

  return (
    <UI.Modal
      open
      width="md"
      title={t["Import"]()}
      onOpenChange={(next) => !next && close(machine.result ?? undefined)}
    >
      {docxAttempt ? (
        <DocxImportStatus
          attempt={docxAttempt}
          onOpen={() => {
            if (docxAttempt.status === "complete") {
              jumpToPage(workspace.id, docxAttempt.id);
              close({ docIds: [docxAttempt.id] });
            }
          }}
          onInspect={() => {
            jumpToPage(workspace.id, "all");
            close();
          }}
          onSelect={() => void runImport("docx")}
        />
      ) : machine.status === "importing" ? (
        <UI.Stack align="center" gap="sm" py="md">
          <UI.MyoxusLoader />
          <UI.MyoxusText>
            {t["com.myoxus.import.status.importing.title"]()}
          </UI.MyoxusText>
        </UI.Stack>
      ) : machine.status === "success" && machine.result ? (
        <SuccessStatus
          result={machine.result}
          onComplete={() => close(machine.result ?? undefined)}
        />
      ) : machine.status === "error" ? (
        <UI.Stack gap="sm">
          <UI.Alert
            color="myoxusError"
            title={t["com.myoxus.import.status.failed.title"]()}
          >
            {machine.error || t["com.myoxus.import.status.failed.message"]()}
          </UI.Alert>
          <UI.DialogFooterActions>
            <UI.Button onClick={() => close()}>{t["Cancel"]()}</UI.Button>
            <UI.Button
              variant="primary"
              onClick={() =>
                setMachine({ status: "idle", error: null, result: null })
              }
            >
              {t["Retry"]()}
            </UI.Button>
          </UI.DialogFooterActions>
        </UI.Stack>
      ) : (
        <UI.SurfaceList>
          {getFormats(t).map((opt) => (
            <UI.SurfaceListItem
              key={opt.key}
              data-testid={opt.testId}
              onClick={() => void runImport(opt.key)}
            >
              <UI.SurfaceListItemIcon>{opt.icon}</UI.SurfaceListItemIcon>
              <UI.SurfaceListText kind="title">{opt.label}</UI.SurfaceListText>
            </UI.SurfaceListItem>
          ))}
        </UI.SurfaceList>
      )}
    </UI.Modal>
  );
}
