import { useEffect, useRef, useState } from "react";
import type { WorkbookDownload } from "../../../modules/file-export/run-server-xlsx-export";
import type { WordDocExportSource } from "../../../modules/word-doc/export";
import type { RefObject } from "react";
import { EditorService } from "@myoxus/core/modules/editor";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc";
import { GuardService } from "@myoxus/core/modules/permissions";
import {
  GraphQLService,
  FetchService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import { notify, useConfirmModal } from "@myoxus/ui-facade";
import { useAsyncCallback } from "../myoxus-async-hooks";
import type { ExportType } from "./page-export-actions";
/** Map a server error_class string to an i18n key. */
function pdfErrorI18nKey(
  errorClass: string | null | undefined,
  t: ReturnType<typeof useI18n>,
): { title: string; message: string } {
  switch (errorClass) {
    case "Unavailable":
      return {
        title: t["com.myoxus.export.pdf.error.unavailable"](),
        message: t["com.myoxus.export.pdf.error.unavailable"](),
      };
    case "PermissionDenied":
      return {
        title: t["com.myoxus.export.pdf.error.permission"](),
        message: t["com.myoxus.export.pdf.error.permission"](),
      };
    case "TemplateError":
      return {
        title: t["com.myoxus.export.pdf.error.template"](),
        message: t["com.myoxus.export.pdf.error.template"](),
      };
    case "Timeout":
      return {
        title: t["com.myoxus.export.pdf.error.timeout"](),
        message: t["com.myoxus.export.pdf.error.timeout"](),
      };
    case "TooLarge":
      return {
        title: t["com.myoxus.export.pdf.error.too-large"](),
        message: t["com.myoxus.export.pdf.error.too-large"](),
      };
    default:
      return {
        title: t["com.myoxus.export.pdf.error.generic"](),
        message: t["com.myoxus.export.pdf.error.generic"](),
      };
  }
}

export const useExportPage = (
  returnFocusRef?: RefObject<HTMLElement | null>,
) => {
  const editor = useService(EditorService).editor;
  const graphqlService = useService(GraphQLService);
  const workspaceService = useService(WorkspaceService);
  const workspaceDialogService = useService(WorkspaceDialogService);
  const guardService = useService(GuardService);
  const docsService = useService(DocsService);
  const workspaceServerService = useService(WorkspaceServerService);
  const editorContainer = useLiveData(editor.editorContainer$);
  const pageOrigin = useLiveData(editor.nativeOrigin$);
  const editorMode = useLiveData(editor.mode$);
  const virgultumDoc = editor.doc.virgultumDoc;
  const t = useI18n();

  const onClickHandler = useAsyncCallback(
    async (type: ExportType) => {
      if (type === "docx" || type === "odt") {
        track.$.sharePanel.$.export({ type });
        const { startOfficeExport } =
          await import("../../../modules/file-export/docx-export-notification");
        await startOfficeExport(
          type,
          {
            page: virgultumDoc,
            pageMode: editorMode ?? "page",
            workspace: workspaceService.workspace,
            fetchService:
              workspaceServerService.server?.scope.get(FetchService),
          },
          returnFocusRef,
        );
        // Office exports own their complete result, including neutral save
        // cancellation. They must never enter global loading or generic toasts.
        return;
      }
      if (type === "pptx") {
        track.$.sharePanel.$.export({ type });
        const { startPptxExport } =
          await import("../../../modules/file-export/pptx-export-notification");
        await startPptxExport(
          {
            page: virgultumDoc,
            pageMode: editorMode ?? "page",
            workspace: workspaceService.workspace,
            fetchService:
              workspaceServerService.server?.scope.get(FetchService),
          },
          returnFocusRef,
        );
        return;
      }
      // Only the browser-print export path needs the mounted editor container.
      // Server PDF export opens its own dialog and performs a source-sync
      // preflight before rendering. Blocking it here made narrow Web layouts
      // unusable when the editor-container observable was not populated yet.
      if (type === "pdf" && editorContainer === null && !pageOrigin) {
        console.warn("export: browser print ignored before editor mount", {
          workspaceId: virgultumDoc.workspace.id,
          docId: virgultumDoc.id,
        });
        return;
      }

      const originEditorContainer =
        editorContainer === null
          ? pageOrigin
          : // editor container is the typed MyoxusEditorContainer
            // adapter; .origin resolves to the underlying
            // HTMLDivElement (B-03).
            editorContainer.origin;

      let actions: typeof import("./page-export-actions") | undefined;
      try {
        actions = await import("./page-export-actions");
        const result = await actions.exportHandler({
          editorRoot: editorContainer?.host ?? null,
          page: virgultumDoc,
          type,
          editorContainer: originEditorContainer,
          graphqlService,
          workspaceDialogService,
          guardService,
          docsService,
          pageMode: editorMode ?? "page",
          workspace: workspaceService.workspace,
          returnFocusRef: returnFocusRef ?? {
            current:
              document.activeElement instanceof HTMLElement
                ? document.activeElement
                : null,
          },
        });
        if (type === "pdf-export") {
          if (
            result === null ||
            (result && "saved" in result && !result.saved)
          ) {
            return;
          }
          notify.success({
            title: t["com.myoxus.export.pdf.success"](),
            message: t["com.myoxus.export.pdf.success"](),
          });
          const unmapped =
            result && "unmappedFontFamilies" in result
              ? (result.unmappedFontFamilies ?? [])
              : [];
          if (unmapped.length > 0) {
            notify.warning({
              title: t["com.myoxus.export.pdf.unmapped-fonts.title"](),
              message: t["com.myoxus.export.pdf.unmapped-fonts.message"]({
                families: unmapped.join(", "),
              }),
            });
          }
        } else if (type === "copy-markdown") {
          notify.success({
            title: t["com.myoxus.editor.copy-as-markdown.copied"](),
          });
        } else {
          notify.success({
            title: t["com.myoxus.export.success.title"](),
            message: t["com.myoxus.export.success.message"](),
          });
          if (
            result &&
            "markdownDiagnostics" in result &&
            result.markdownDiagnostics &&
            actions.hasMarkdownImportDiagnostics(result.markdownDiagnostics)
          ) {
            if (
              result.markdownDiagnostics.unsupportedAnnotations ||
              result.markdownDiagnostics.normalizedAnnotations
            )
              notify.warning({
                title: t["com.myoxus.markdown.annotation-diagnostics.title"](),
                message: t[
                  "com.myoxus.markdown.annotation-diagnostics.message"
                ]({
                  unsupported: String(
                    result.markdownDiagnostics.unsupportedAnnotations ?? 0,
                  ),
                  normalized: String(
                    result.markdownDiagnostics.normalizedAnnotations ?? 0,
                  ),
                }),
              });
            if (result.markdownDiagnostics.unsupportedCallouts)
              notify.warning({
                message: t["com.myoxus.markdown.callout-diagnostics"]({
                  count: String(result.markdownDiagnostics.unsupportedCallouts),
                }),
              });
            if (result.markdownDiagnostics.unsupportedTables)
              notify.warning({
                message: t["com.myoxus.markdown.table-diagnostics"]({
                  count: String(result.markdownDiagnostics.unsupportedTables),
                }),
              });
            if (result.markdownDiagnostics.unsupportedMath)
              notify.warning({
                message: t["com.myoxus.markdown.math-diagnostics"]({
                  count: String(result.markdownDiagnostics.unsupportedMath),
                }),
              });
            if (result.markdownDiagnostics.normalizedEndnotes)
              notify.warning({
                message: t["com.myoxus.markdown.endnote-diagnostics"]({
                  count: String(result.markdownDiagnostics.normalizedEndnotes),
                }),
              });
          }
        }
      } catch (err: any) {
        if (type === "pdf-export") {
          if (err?.errorClass === "WorkspaceConfigurationRequired") {
            notify.warning({
              title:
                t[
                  "com.myoxus.pdf-export.dialog.empty.no-templates.notice-title"
                ](),
              message:
                t["com.myoxus.pdf-export.dialog.empty.no-templates.body"](),
            });
          } else if (err?.errorClass === "PdfExportBootstrapFailed") {
            notify.error({
              title: t["com.myoxus.pdf-export.dialog.error.load-settings"](),
              message: t["com.myoxus.export.pdf.error.unavailable"](),
            });
          } else {
            console.error(err);
            const { title, message } = pdfErrorI18nKey(err?.errorClass, t);
            notify.error({ title, message });
          }
        } else if (actions && err instanceof actions.MermaidRenderSourceError) {
          notify.error({
            title: t["com.myoxus.export.error.title"](),
            message: err.message,
          });
        } else {
          console.error(err);
          notify.error({
            title: t["com.myoxus.export.error.title"](),
            message: t["com.myoxus.export.error.message"](),
          });
        }
      }
    },
    [
      virgultumDoc,
      editor,
      editorContainer,
      pageOrigin,
      editorMode,
      graphqlService,
      workspaceService.workspace,
      workspaceDialogService,
      guardService,
      docsService,
      workspaceServerService,
      returnFocusRef,
      t,
    ],
  );

  return onClickHandler;
};

/** Standalone workbooks have a document identity but no Page editor scope. */
export function useExportWorkbook(docId: string) {
  const workspaceId = useService(WorkspaceService).workspace.id;
  const server = useService(WorkspaceServerService).server;
  const t = useI18n();
  const [busy, setBusy] = useState(false);
  async function download(source: WorkbookDownload) {
    if (busy) return;
    setBusy(true);
    try {
      const { runServerXlsxExport } =
        await import("../../../modules/file-export/run-server-xlsx-export");
      if (!server) throw new Error("Workbook server unavailable");
      const { outcome, filename } = await runServerXlsxExport(
        server.scope.get(FetchService),
        workspaceId,
        docId,
        source,
      );
      if (outcome !== "cancelled") {
        notify.success({
          title:
            outcome === "saved"
              ? t["com.myoxus.workbook.saved"]()
              : t["com.myoxus.export.word.provided"](),
          message: filename,
        });
      }
    } catch (error) {
      const diagnostics =
        await import("../../../modules/file-export/conversion-diagnostics").catch(
          () => undefined,
        );
      notify.error({
        title: t["com.myoxus.editor.resource.download-failed"](),
        message:
          diagnostics?.workbookDownloadError(error, t) ??
          t["com.myoxus.workbook.download-error"](),
      });
    } finally {
      setBusy(false);
    }
  }
  return { busy, download };
}

/** Standalone native Text documents export packages and audited WordCraft PDFs without Page scopes. */
export function useExportWordDoc(docId: string) {
  const workspaceId = useService(WorkspaceService).workspace.id;
  const server = useService(WorkspaceServerService).server;
  const { openConfirmModal } = useConfirmModal();
  const t = useI18n();
  const [busy, setBusy] = useState(false);
  const mountedRef = useRef(true);
  const pendingCancelRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      pendingCancelRef.current?.();
      pendingCancelRef.current = null;
    };
  }, []);

  async function runDownload(source: WordDocExportSource): Promise<void> {
    let WordDocExportErrorCtor:
      | (typeof import("../../../modules/word-doc/export"))["WordDocExportError"]
      | undefined;
    let WordDocSaveErrorCtor:
      | (typeof import("../../../modules/word-doc/export"))["WordDocSaveError"]
      | undefined;
    let NativeUnavailableCtor:
      | (typeof import("../../../modules/file-export/deliver-file"))["NativeFileExportUnavailable"]
      | undefined;

    try {
      if (!server) throw new Error("Word document server unavailable");
      const [exportMod, deliverMod] = await Promise.all([
        import("../../../modules/word-doc/export"),
        import("../../../modules/file-export/deliver-file"),
      ]);
      WordDocExportErrorCtor = exportMod.WordDocExportError;
      WordDocSaveErrorCtor = exportMod.WordDocSaveError;
      NativeUnavailableCtor = deliverMod.NativeFileExportUnavailable;

      const { outcome, filename, format } =
        await exportMod.runServerWordDocExport(
          server.scope.get(FetchService),
          workspaceId,
          docId,
          source,
        );
      if (outcome !== "cancelled") {
        notify.success({
          title:
            format === "pdf"
              ? t["com.myoxus.export.pdf.success"]()
              : outcome === "saved"
                ? t["com.myoxus.export.word.saved"]()
                : t["com.myoxus.export.word.provided"](),
          message: filename,
        });
      }
    } catch (error) {
      if (
        source.kind === "package" &&
        !source.discardMailMerge &&
        WordDocExportErrorCtor &&
        error instanceof WordDocExportErrorCtor &&
        error.status === 409 &&
        error.code === "mail_merge_consent_required"
      ) {
        const confirmed = await new Promise<boolean>((resolve) => {
          let settled = false;
          const settle = (value: boolean) => {
            if (settled) return;
            settled = true;
            if (pendingCancelRef.current === cancel) {
              pendingCancelRef.current = null;
            }
            resolve(value);
          };
          const cancel = () => settle(false);
          if (!mountedRef.current) {
            settle(false);
            return;
          }
          pendingCancelRef.current = cancel;
          openConfirmModal({
            title: t["com.myoxus.word-doc.export.mail-merge-title"](),
            description:
              t["com.myoxus.word-doc.export.mail-merge-description"](),
            confirmText: t["Confirm"](),
            cancelText: t["Cancel"](),
            onConfirm: () => settle(true),
            onCancel: () => settle(false),
            onExitTransitionEnd: () => settle(false),
          });
        });
        if (confirmed && mountedRef.current) {
          await runDownload({ ...source, discardMailMerge: true });
        }
        return;
      }

      let message = t["com.myoxus.export.word.connection"]();
      if (WordDocExportErrorCtor && error instanceof WordDocExportErrorCtor) {
        if (
          error.status === 422 &&
          error.code === "document_metadata_incomplete"
        ) {
          const base =
            t["com.myoxus.pdf-export.dialog.document-metadata.blocked"]();
          message = error.missingRequiredMetadataFields?.length
            ? `${base}: ${error.missingRequiredMetadataFields.join(", ")}`
            : base;
        } else if (error.status === 422) {
          message = t["com.myoxus.export.word.conversion-failed"]();
        } else if ([401, 403, 404].includes(error.status)) {
          message = t["com.myoxus.no-permission"]();
        } else if (error.status === 413) {
          message = t["com.myoxus.export.word.size"]();
        }
      } else if (
        NativeUnavailableCtor &&
        error instanceof NativeUnavailableCtor
      ) {
        message = t["com.myoxus.export.word.update-required"]();
      } else if (
        WordDocSaveErrorCtor &&
        error instanceof WordDocSaveErrorCtor
      ) {
        message = t["com.myoxus.export.word.save-failed"]();
      }
      notify.error({
        title: t["com.myoxus.editor.resource.download-failed"](),
        message,
      });
    }
  }

  async function download(source: WordDocExportSource) {
    if (busy) return;
    setBusy(true);
    try {
      await runDownload(source);
    } finally {
      if (mountedRef.current) {
        setBusy(false);
      }
    }
  }

  return { busy, download };
}
