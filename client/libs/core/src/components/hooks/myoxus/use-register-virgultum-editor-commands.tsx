import {
  PreconditionStrategy,
  registerMyoxusCommand,
} from "@myoxus/core/commands";
import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocService } from "@myoxus/core/modules/doc";
import type { Editor } from "@myoxus/core/modules/editor";
import { EditorSettingService } from "@myoxus/core/modules/editor-setting";
import { CompatibleFavoriteItemsAdapter } from "@myoxus/core/modules/favorite";
import {
  createDocumentFindHotkeyListener,
  FindReplaceService,
  openDocumentFind,
} from "@myoxus/core/modules/find-replace";
import { OpenInAppService } from "@myoxus/core/modules/open-in-app";
import { GuardService } from "@myoxus/core/modules/permissions";
import { ViewService, WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import {
  CollapseIcon,
  CopyIcon,
  EdgelessIcon,
  EditIcon,
  ExpandFullIcon,
  ExpandIcon,
  EyeIcon,
  HistoryIcon,
  LocalWorkspaceIcon,
  PageIcon,
  PresentationIcon,
  ReplaceIcon,
  SearchIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { track } from "@myoxus/track";
import { notify, useConfirmModal } from "@myoxus/ui-facade";
import { useCallback, useEffect } from "react";

import { useHistoryNavigation } from "@myoxus/core/modules/doc-versioning/history-navigation";
import { useDocumentOperations } from "./use-document-operations";
import { useExportPage } from "./use-export-page";

export function useRegisterVirgultumEditorCommands(
  editor: Editor,
  active: boolean,
  readonly?: boolean,
) {
  const doc = useService(DocService).doc;
  const guardService = useService(GuardService);
  const view = useServiceOptional(ViewService)?.view;
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const appSidebar = useServiceOptional(AppSidebarService)?.sidebar;
  const findReplace = useServiceOptional(FindReplaceService);
  const docId = doc.id;
  const mode = useLiveData(editor.mode$);
  const readingMode = useLiveData(editor.readingMode$);
  const focusMode = useLiveData(workbench?.focusMode$ ?? null);
  const t = useI18n();
  const workspace = useService(WorkspaceService).workspace;

  const editorSetting = useService(EditorSettingService).editorSetting;
  const defaultPageWidth = useLiveData(editorSetting.settings$).fullWidthLayout;
  const pageWidth = useLiveData(doc.pageWidth$);
  const checked = pageWidth ? pageWidth === "fullWidth" : defaultPageWidth;

  const favAdapter = useService(CompatibleFavoriteItemsAdapter);
  const favorite = useLiveData(favAdapter.isFavorite$(docId, "doc"));
  const trash = useLiveData(doc.trash$);

  const historyNavigation = useHistoryNavigation();
  const workspaceDialogService = useService(WorkspaceDialogService);

  const openHistory = useCallback(() => {
    historyNavigation.open();
  }, [historyNavigation]);

  const openInfoModal = useCallback(() => {
    workspaceDialogService.open("doc-info", { docId });
  }, [docId, workspaceDialogService]);

  const { duplicate, moveToTrash } = useDocumentOperations();
  const exportHandler = useExportPage();
  const { openConfirmModal } = useConfirmModal();
  const onClickDelete = useCallback(() => {
    openConfirmModal({
      title: t["com.myoxus.moveToTrash.confirmModal.title"](),
      description: t["com.myoxus.moveToTrash.confirmModal.description"]({
        title: doc.title$.value || t["Untitled"](),
      }),
      cancelText: t["com.myoxus.confirmModal.button.cancel"](),
      confirmButtonOptions: {
        variant: "error",
      },
      confirmText: t.Delete(),
      onConfirm: async () => {
        try {
          const canTrash = await guardService.can("Doc_Trash", docId);
          if (!canTrash) {
            notify({ title: t["com.myoxus.no-permission"]() });
            return;
          }
          await moveToTrash(docId);
        } catch (error) {
          console.error(error);
          const userFriendlyError = UserFriendlyError.fromAny(error);
          notify({
            title: t.t(
              `error.${userFriendlyError.name}`,
              userFriendlyError.message,
              userFriendlyError.data,
            ),
          });
        }
      },
    });
  }, [doc, docId, guardService, moveToTrash, openConfirmModal, t]);

  const isCloudWorkspace = workspace.flavour !== "local";

  const openInAppService = useServiceOptional(OpenInAppService);

  useEffect(() => {
    if (!active) {
      return;
    }

    const unsubs: Array<() => void> = [];
    const preconditionStrategy = () =>
      PreconditionStrategy.InPaperOrEdgeless && !trash;

    unsubs.push(
      registerMyoxusCommand({
        id: "editor:edgeless-presentation-start",
        preconditionStrategy: () => mode === "edgeless" && !trash,
        category: "editor:edgeless",
        icon: <PresentationIcon />,
        label: t["com.myoxus.cmdk.editor.edgeless.presentation-start"](),
        run() {
          editor.togglePresentation();
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-copy-as-markdown`,
        preconditionStrategy,
        category: `editor:${mode}`,
        icon: <CopyIcon />,
        label: t["com.myoxus.editor.copy-as-markdown"](),
        run() {
          void exportHandler("copy-markdown");
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-view-info`,
        preconditionStrategy: () =>
          PreconditionStrategy.InPaperOrEdgeless && !trash,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: t["com.myoxus.page-properties.page-info.view"](),
        run() {
          track.$.cmdk.docInfo.open();

          openInfoModal();
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-${favorite ? "remove-from" : "add-to"}-favourites`,
        preconditionStrategy,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: favorite
          ? t["com.myoxus.favoritePageOperation.remove"]()
          : t["com.myoxus.favoritePageOperation.add"](),
        run() {
          favAdapter.toggle(docId, "doc");
          track.$.cmdk.editor.toggleFavorite();

          notify({
            title: favorite
              ? t["com.myoxus.cmdk.editor.remove-from-favourites"]()
              : t["com.myoxus.cmdk.editor.add-to-favourites"](),
          });
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-convert-to-${
          mode === "page" ? "edgeless" : "page"
        }`,
        preconditionStrategy,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: `${t["Convert to "]()}${
          mode === "page"
            ? t["com.myoxus.pageMode.edgeless"]()
            : t["com.myoxus.pageMode.page"]()
        }`,
        run() {
          track.$.cmdk.editor.switchPageMode({
            mode: mode === "page" ? "edgeless" : "page",
          });

          editor.toggleMode();
          notify({
            title:
              mode === "page"
                ? t["com.myoxus.toastMessage.edgelessMode"]()
                : t["com.myoxus.toastMessage.pageMode"](),
          });
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:page-set-width`,
        preconditionStrategy: () => mode === "page",
        category: `editor:page`,
        icon: <PageIcon />,
        label: checked
          ? t["com.myoxus.cmdk.current-page-width-layout.standard"]()
          : t["com.myoxus.cmdk.current-page-width-layout.full-width"](),
        async run() {
          const canEdit = await guardService.can("Doc_Update", docId);
          if (!canEdit) {
            notify({ title: t["com.myoxus.no-permission"]() });
            return;
          }
          void doc.record.setPageWidth(checked ? "standard" : "fullWidth");
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: "editor:page-toggle-reading-mode",
        preconditionStrategy: () => mode === "page" && !trash && !readonly,
        category: "editor:page",
        icon: readingMode ? <EditIcon /> : <EyeIcon />,
        label: readingMode
          ? t["com.myoxus.editor.reading-mode.toggle-to-editing"]()
          : t["com.myoxus.editor.reading-mode.toggle-to-reading"](),
        keyBinding: {
          binding: "$mod+Shift+E",
        },
        run() {
          editor.toggleReadingMode();
        },
      }),
    );

    if (workbench) {
      unsubs.push(
        registerMyoxusCommand({
          id: "editor:toggle-focus-mode",
          preconditionStrategy: () => !trash,
          category: `editor:${mode}`,
          icon: <ExpandFullIcon />,
          label: focusMode
            ? t["com.myoxus.editor.focus-mode.exit"]()
            : t["com.myoxus.editor.focus-mode.enter"](),
          keyBinding: {
            binding: "$mod+Shift+\\",
          },
          run() {
            workbench.toggleFocusMode(appSidebar);
          },
        }),
      );
    }

    unsubs.push(
      registerMyoxusCommand({
        id: "editor:page-fold-all",
        preconditionStrategy: () => mode === "page" && !trash,
        category: "editor:page",
        icon: <CollapseIcon />,
        label: t["com.myoxus.editor.fold-all"](),
        run() {
          editor.requestFoldAll(true);
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: "editor:page-unfold-all",
        preconditionStrategy: () => mode === "page" && !trash,
        category: "editor:page",
        icon: <ExpandIcon />,
        label: t["com.myoxus.editor.unfold-all"](),
        run() {
          editor.requestFoldAll(false);
        },
      }),
    );

    // TODO(@Peng): should not show duplicate for journal
    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-duplicate`,
        preconditionStrategy,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: t["com.myoxus.header.option.duplicate"](),
        run() {
          duplicate(docId);
          track.$.cmdk.editor.createDoc({
            control: "duplicate",
          });
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-export-to-html`,
        preconditionStrategy,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: t["Export to HTML"](),
        async run() {
          track.$.cmdk.editor.export({
            type: "html",
          });

          exportHandler("html");
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-export-to-png`,
        preconditionStrategy: () => mode === "page" && !trash,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: t["Export to PNG"](),
        async run() {
          track.$.cmdk.editor.export({
            type: "png",
          });

          exportHandler("png");
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-export-to-markdown`,
        preconditionStrategy,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: t["Export to Markdown"](),
        async run() {
          track.$.cmdk.editor.export({
            type: "markdown",
          });

          exportHandler("markdown");
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-export-to-snapshot`,
        preconditionStrategy,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: t["Export to Snapshot"](),
        async run() {
          track.$.cmdk.editor.export({
            type: "snapshot",
          });

          exportHandler("snapshot");
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-move-to-trash`,
        preconditionStrategy,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: t["com.myoxus.moveToTrash.title"](),
        run() {
          track.$.cmdk.editor.deleteDoc();

          onClickDelete();
        },
      }),
    );

    unsubs.push(
      registerMyoxusCommand({
        id: `editor:${mode}-restore-from-trash`,
        preconditionStrategy: () =>
          PreconditionStrategy.InPaperOrEdgeless && trash,
        category: `editor:${mode}`,
        icon: mode === "page" ? <PageIcon /> : <EdgelessIcon />,
        label: t["com.myoxus.cmdk.editor.restore-from-trash"](),
        async run() {
          const canRestore = await guardService.can("Doc_Restore", docId);
          if (!canRestore) {
            notify({ title: t["com.myoxus.no-permission"]() });
            return;
          }
          track.$.cmdk.editor.restoreDoc();

          await doc.restoreFromTrash();
        },
      }),
    );

    if (isCloudWorkspace) {
      unsubs.push(
        registerMyoxusCommand({
          id: `editor:${mode}-page-history`,
          category: `editor:${mode}`,
          icon: <HistoryIcon />,
          label: t["com.myoxus.history.view-history-version"](),
          run() {
            track.$.cmdk.docHistory.open();

            openHistory();
          },
        }),
      );
    }

    if (isCloudWorkspace && BUILD_CONFIG.isWeb) {
      unsubs.push(
        registerMyoxusCommand({
          id: "editor:open-in-app",
          category: `editor:${mode}`,
          icon: <LocalWorkspaceIcon />,
          label: t["com.myoxus.header.option.open-in-desktop"](),
          run() {
            openInAppService?.showOpenInAppPage();
          },
        }),
      );
    }

    if (view && findReplace) {
      const effectiveReadonly = Boolean(
        readonly || doc.virgultumDoc.readonly || trash,
      );

      unsubs.push(
        registerMyoxusCommand({
          id: "editor:find-in-document",
          preconditionStrategy,
          category: `editor:${mode}`,
          icon: <SearchIcon />,
          label: t["com.myoxus.find-replace.command.find"](),
          keyBinding: {
            binding: "$mod+f",
            skipRegister: true,
          },
          run() {
            openDocumentFind({
              view,
              findReplace,
              expandReplace: false,
              readonly: effectiveReadonly,
              captureSelection: false,
            });
          },
        }),
      );

      unsubs.push(
        registerMyoxusCommand({
          id: "editor:find-and-replace-in-document",
          preconditionStrategy,
          category: `editor:${mode}`,
          icon: <ReplaceIcon />,
          label: t["com.myoxus.find-replace.command.find-replace"](),
          keyBinding: {
            binding: "$mod+Shift+h",
            skipRegister: true,
          },
          run() {
            openDocumentFind({
              view,
              findReplace,
              expandReplace: true,
              readonly: effectiveReadonly,
              captureSelection: false,
            });
          },
        }),
      );

      if (!trash) {
        const hotkeyListener = createDocumentFindHotkeyListener({
          view,
          findReplace,
          isReadonly: () =>
            Boolean(readonly || doc.virgultumDoc.readonly || doc.trash$.value),
        });
        window.addEventListener("keydown", hotkeyListener);
        unsubs.push(() => {
          window.removeEventListener("keydown", hotkeyListener);
        });
      }
    }

    unsubs.push(
      registerMyoxusCommand({
        id: "alert-ctrl-s",
        category: "myoxus:general",
        preconditionStrategy: PreconditionStrategy.Never,
        keyBinding: {
          binding: "$mod+s",
        },
        label: "",
        icon: null,
        run() {
          // do nothing
        },
      }),
    );

    return () => {
      unsubs.forEach((unsub) => unsub());
    };
  }, [
    editor,
    favorite,
    mode,
    onClickDelete,
    exportHandler,
    t,
    trash,
    isCloudWorkspace,
    openHistory,
    duplicate,
    favAdapter,
    docId,
    doc,
    openInfoModal,
    pageWidth,
    defaultPageWidth,
    checked,
    openInAppService,
    active,
    guardService,
    view,
    workbench,
    appSidebar,
    readingMode,
    focusMode,
    findReplace,
    readonly,
  ]);
}
