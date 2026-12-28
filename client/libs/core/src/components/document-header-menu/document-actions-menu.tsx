// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  DocumentLinksDialog,
  DocumentLinksMenuItem,
} from "@myoxus/core/components/document-links";
import { useGuard } from "@myoxus/core/components/guard";
import { useDocumentOperations } from "@myoxus/core/components/hooks/myoxus/use-document-operations";
import { useEnableServer } from "@myoxus/core/components/hooks/myoxus/use-enable-server";
import { useExportPage } from "@myoxus/core/components/hooks/myoxus/use-export-page";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { Export, Import, MoveToTrash } from "@myoxus/core/components/page-list";
import { WorkbenchToolsMenuSub } from "@myoxus/core/components/workbench-tools-menu";
import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import { DocumentReviewRequestModal } from "@myoxus/core/modules/database/assistance/document-review-request-modal";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { useHistoryNavigation } from "@myoxus/core/modules/doc-versioning/history-navigation";
import { EditorService } from "@myoxus/core/modules/editor";
import { EditorSettingService } from "@myoxus/core/modules/editor-setting";
import { MermaidDiagramsService } from "@myoxus/core/modules/mermaid-diagrams";
import { OpenInAppService } from "@myoxus/core/modules/open-in-app/services";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { ShareMenuContent } from "@myoxus/core/modules/share-menu";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import {
  CollapseIcon,
  CopyIcon,
  DuplicateIcon,
  EditIcon,
  ExpandFullIcon,
  ExpandIcon,
  ExpandWideIcon,
  EyeIcon,
  FileClockIcon,
  HistoryIcon,
  InformationIcon,
  LocalWorkspaceIcon,
  OpenInNewIcon,
  ShareIcon,
  SplitViewIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import { Fragment, type ReactNode, useMemo, useRef, useState } from "react";

import { TemplateCheckDialog } from "../../modules/template-doc/view/template-check-dialog";

export type DocumentHeaderMenuButtonProps = {
  isJournal?: boolean;
  page: Store;
  rename?: () => void;
};

type HeaderActionDescriptor =
  | {
      disabled?: boolean;
      disabledReason?: string;
      icon?: ReactNode;
      id: string;
      kind: "command";
      label: string;
      run: () => void;
      testId: string;
    }
  | {
      id: string;
      kind: "slot";
      render: () => ReactNode;
    };

type ModalChannel =
  "none" | "template-check" | "share" | "links" | "request-review";

function renderCommandGroup(entries: readonly HeaderActionDescriptor[]) {
  return entries.map((entry) => {
    if (entry.kind === "slot") {
      return <Fragment key={entry.id}>{entry.render()}</Fragment>;
    }
    if (entry.disabled && entry.disabledReason) {
      return (
        <UI.Tooltip
          key={entry.id}
          content={entry.disabledReason}
          events={{ hover: true, focus: true, touch: false }}
        >
          <UI.MenuItem
            aria-disabled
            aria-description={entry.disabledReason}
            closeMenuOnClick={false}
            data-testid={entry.testId}
            onSelect={() => {}}
            prefixIcon={entry.icon}
            suffixIcon={<InformationIcon />}
          >
            {entry.label}
          </UI.MenuItem>
        </UI.Tooltip>
      );
    }
    return (
      <UI.MenuItem
        key={entry.id}
        data-testid={entry.testId}
        disabled={entry.disabled}
        onSelect={entry.run}
        prefixIcon={entry.icon}
      >
        {entry.label}
      </UI.MenuItem>
    );
  });
}

/** Declarative document overflow menu organized into Edit & View, Info & History, Export & Share, and Delete groups. */
export function DocumentHeaderMenuButton(props: DocumentHeaderMenuButtonProps) {
  const { isJournal, page, rename } = props;
  const copy = useI18n();
  const workspace = useService(WorkspaceService).workspace;
  const editor = useService(EditorService).editor;
  const workbench = useService(WorkbenchService).workbench;
  const dialogs = useService(WorkspaceDialogService);
  const guards = useService(GuardService);
  const diagrams = useService(MermaidDiagramsService);
  const openInApp = useServiceOptional(OpenInAppService);
  const appSidebar = useServiceOptional(AppSidebarService)?.sidebar;
  const editorSetting = useServiceOptional(EditorSettingService)?.editorSetting;
  const server = useLiveData(useService(WorkspaceServerService).server$);

  const historyNav = useHistoryNavigation();
  const migrateWorkspace = useEnableServer();
  const online = useSystemOnline();
  const { duplicate, moveToTrash } = useDocumentOperations();
  const { openConfirmModal } = UI.useConfirmModal();

  const triggerRef = useRef<HTMLButtonElement>(null);
  const exportActions = useExportPage(triggerRef);

  const [menuOpen, setMenuOpen] = useState(false);
  const [activeModal, setActiveModal] = useState<ModalChannel>("none");

  const trashed$ = useMemo(
    () => editor.doc.meta$.map((m) => m.trash),
    [editor.doc],
  );
  const trashed = useLiveData(trashed$);
  const isTemplateDoc = useLiveData(editor.doc.record.isTemplate$);
  const editorMode = useLiveData(editor.mode$);
  const readingMode = useLiveData(editor.readingMode$);
  const focusMode = useLiveData(workbench.focusMode$);
  const pageWidth = useLiveData(editor.doc.pageWidth$);
  const defaultFullWidth = useLiveData(
    useMemo(
      () =>
        editorSetting
          ? editorSetting.settings$.selector((s) => s.fullWidthLayout)
          : null,
      [editorSetting],
    ),
  );
  const isFullWidth = pageWidth
    ? pageWidth === "fullWidth"
    : Boolean(defaultFullWidth);
  const isDiagramDoc = useLiveData(diagrams.isDiagramDoc$(page.id));

  // DetailPagePermissionGate populates all document permissions in one query;
  // use `if-missing` here to avoid three redundant revalidations on every open.
  const canRead = useGuard("Doc_Read", page.id, { revalidate: "if-missing" });
  const canEdit = useGuard("Doc_Update", page.id, { revalidate: "if-missing" });
  const canTrash = useGuard("Doc_Trash", page.id, { revalidate: "if-missing" });
  const canCreateWorkspaceDoc = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });

  if (trashed) {
    return null;
  }

  const isRemote = workspace.flavour !== "local";
  const reviewUnavailableReason =
    !online || !server
      ? copy["com.myoxus.database.review.menu.offline-unavailable"]()
      : canCreateWorkspaceDoc === false
        ? copy["com.myoxus.no-permission"]()
        : canCreateWorkspaceDoc === undefined
          ? copy["Loading"]()
          : undefined;
  const officeBlockedReason =
    !isRemote || !server || !online
      ? copy["com.myoxus.export.office.unavailable"]()
      : canRead === false
        ? copy["com.myoxus.no-permission"]()
        : undefined;
  const pptxBlockedReason =
    !isRemote || !server || !online
      ? copy["com.myoxus.export.pptx.unavailable"]()
      : canRead === false
        ? copy["com.myoxus.no-permission"]()
        : undefined;
  const hasFrames =
    typeof page.getBlocksByFlavour === "function"
      ? page.getBlocksByFlavour("myoxus:frame").length > 0
      : false;

  const openModalChannel = (channel: ModalChannel) => {
    setMenuOpen(false);
    setActiveModal(channel);
  };

  const closeModalChannel = (stillOpen: boolean) => {
    if (!stillOpen) setActiveModal("none");
  };

  const confirmTrash = () => {
    track.$.header.docOptions.deleteDoc();
    openConfirmModal({
      cancelText: copy["com.myoxus.confirmModal.button.cancel"](),
      confirmButtonOptions: { variant: "error" },
      confirmText: copy["Delete"](),
      description: copy["com.myoxus.moveToTrash.confirmModal.description"]({
        title: editor.doc.title$.value || copy["Untitled"](),
      }),
      onConfirm: async () => {
        if (!(await guards.can("Doc_Trash", page.id))) {
          UI.notify({ title: copy["com.myoxus.no-permission"]() });
          return;
        }
        await moveToTrash(page.id);
      },
      title: copy["com.myoxus.moveToTrash.confirmModal.title"](),
    });
  };

  const openImportedResult = (result: {
    docIds: string[];
    entryId?: string;
    isWorkspaceFile?: boolean;
    pptx?: unknown;
  }) => {
    if (result.isWorkspaceFile && result.entryId) {
      workbench.openDoc(result.entryId);
      return;
    }
    if (result.docIds.length === 0) return;
    if (result.docIds.length > 1) {
      workbench.openAll();
    } else if (result.pptx) {
      workbench.openDoc({ docId: result.docIds[0], mode: "edgeless" });
    } else {
      workbench.openDoc(result.docIds[0]);
    }
  };

  const shareGroup: HeaderActionDescriptor[] = [
    {
      icon: <ShareIcon />,
      id: "share",
      kind: "command",
      label: copy["com.myoxus.share-menu.shareButton"](),
      run: () => {
        track.$.sharePanel.$.open();
        openModalChannel("share");
      },
      testId: "editor-option-menu-share",
    },
  ];

  const renameGroup: HeaderActionDescriptor[] =
    !isJournal && rename
      ? [
          {
            disabled: !canEdit,
            icon: <EditIcon />,
            id: "rename",
            kind: "command" as const,
            label: copy["Rename"](),
            run: () => {
              rename();
              track.$.header.docOptions.renameDoc();
            },
            testId: "editor-option-menu-rename",
          },
        ]
      : [];

  const openViewGroup: HeaderActionDescriptor[] = [
    {
      icon: <OpenInNewIcon />,
      id: "new-tab",
      kind: "command",
      label: copy["com.myoxus.workbench.tab.page-menu-open"](),
      run: () => workbench.openDoc(page.id, { at: "new-tab" }),
      testId: "editor-option-menu-open-in-new-tab",
    },
    {
      icon: <SplitViewIcon />,
      id: "split-view",
      kind: "command",
      label: copy["com.myoxus.workbench.split-view.page-menu-open"](),
      run: () => workbench.openDoc(page.id, { at: "tail" }),
      testId: "editor-option-menu-open-in-split-new",
    },
    ...(editorMode === "page"
      ? [
          ...(canEdit
            ? [
                {
                  icon: readingMode ? <EditIcon /> : <EyeIcon />,
                  id: "reading-mode",
                  kind: "command" as const,
                  label: readingMode
                    ? copy["com.myoxus.editor.reading-mode.toggle-to-editing"]()
                    : copy[
                        "com.myoxus.editor.reading-mode.toggle-to-reading"
                      ](),
                  run: () => editor.toggleReadingMode(),
                  testId: "editor-option-menu-reading-mode",
                },
                {
                  icon: <ExpandWideIcon />,
                  id: "page-width",
                  kind: "command" as const,
                  label: isFullWidth
                    ? copy[
                        "com.myoxus.cmdk.current-page-width-layout.standard"
                      ]()
                    : copy[
                        "com.myoxus.cmdk.current-page-width-layout.full-width"
                      ](),
                  run: () => {
                    void editor.doc.setPageWidth(
                      isFullWidth ? "standard" : "fullWidth",
                    );
                  },
                  testId: "editor-option-menu-page-width",
                },
              ]
            : []),
          {
            icon: <CollapseIcon />,
            id: "fold-all",
            kind: "command" as const,
            label: copy["com.myoxus.editor.fold-all"](),
            run: () => editor.requestFoldAll(true),
            testId: "editor-option-menu-fold-all",
          },
          {
            icon: <ExpandIcon />,
            id: "unfold-all",
            kind: "command" as const,
            label: copy["com.myoxus.editor.unfold-all"](),
            run: () => editor.requestFoldAll(false),
            testId: "editor-option-menu-unfold-all",
          },
        ]
      : []),
    {
      icon: <ExpandFullIcon />,
      id: "focus-mode",
      kind: "command",
      label: focusMode
        ? copy["com.myoxus.editor.focus-mode.exit"]()
        : copy["com.myoxus.editor.focus-mode.enter"](),
      run: () => workbench.toggleFocusMode(appSidebar),
      testId: "editor-option-menu-focus-mode",
    },
  ];

  const infoAndHistoryGroup: HeaderActionDescriptor[] = [
    ...(isTemplateDoc
      ? [
          {
            disabled: !canRead,
            id: "template-check",
            kind: "command" as const,
            label: copy["com.myoxus.template-check.action"](),
            run: () => openModalChannel("template-check"),
            testId: "template-check-action",
          },
        ]
      : []),
    {
      icon: <InformationIcon />,
      id: "info",
      kind: "command",
      label: copy["com.myoxus.page-properties.page-info.view"](),
      run: () => {
        setMenuOpen(false);
        track.$.header.pageInfo.open();
        dialogs.open("doc-info", {
          docId: page.id,
          returnFocusRef: triggerRef,
        });
      },
      testId: "editor-option-menu-info",
    },
    {
      id: "links",
      kind: "slot",
      render: () => (
        <DocumentLinksMenuItem
          onSelect={() => {
            const activeView = workbench.activeView$.value;
            const hasLinksSidecard = activeView?.contextSurfaces$.value.some(
              (surface) => surface.id === "links",
            );
            if (hasLinksSidecard) {
              setMenuOpen(false);
              workbench.openContextPanel();
              activeView.showTool("links");
            } else {
              openModalChannel("links");
            }
          }}
          visible={menuOpen}
        />
      ),
    },
    {
      id: "tools",
      kind: "slot",
      render: () => <WorkbenchToolsMenuSub />,
    },
    ...(isRemote && canRead !== false
      ? [
          {
            disabled: Boolean(reviewUnavailableReason),
            disabledReason: reviewUnavailableReason,
            icon: <FileClockIcon />,
            id: "request-review",
            kind: "command" as const,
            label: copy["com.myoxus.database.review.request.submit"](),
            run: () => openModalChannel("request-review"),
            testId: "editor-option-menu-request-review",
          },
        ]
      : []),
    ...(isRemote
      ? [
          {
            icon: <HistoryIcon />,
            id: "history",
            kind: "command" as const,
            label: copy["com.myoxus.history.version-history"](),
            run: () => {
              track.$.header.history.open();
              setMenuOpen(false);
              historyNav.open(undefined, triggerRef.current);
            },
            testId: "editor-option-menu-history",
          },
        ]
      : []),
  ];

  const duplicateAndTransferGroup: HeaderActionDescriptor[] = [
    ...(!isJournal
      ? [
          {
            icon: <DuplicateIcon />,
            id: "duplicate",
            kind: "command" as const,
            label: copy["com.myoxus.header.option.duplicate"](),
            run: () => {
              duplicate(page.id);
              track.$.header.docOptions.createDoc({ control: "duplicate" });
            },
            testId: "editor-option-menu-duplicate",
          },
        ]
      : []),
    {
      disabled: !canRead,
      icon: <CopyIcon />,
      id: "copy-markdown",
      kind: "command" as const,
      label: copy["com.myoxus.editor.copy-as-markdown"](),
      run: () => {
        setMenuOpen(false);
        void exportActions("copy-markdown");
      },
      testId: "editor-option-menu-copy-markdown",
    },
    {
      id: "import",
      kind: "slot",
      render: () => (
        <Import onComplete={openImportedResult} returnFocusRef={triggerRef} />
      ),
    },
    {
      id: "export",
      kind: "slot",
      render: () => (
        <Export
          officeUnavailableReason={officeBlockedReason}
          exportHandler={exportActions}
          hasFrames={hasFrames}
          isMermaidDiagram={isDiagramDoc}
          pageMode={editorMode}
          pptxUnavailableReason={pptxBlockedReason}
        />
      ),
    },
    ...(BUILD_CONFIG.isWeb && isRemote
      ? [
          {
            icon: <LocalWorkspaceIcon />,
            id: "open-desktop",
            kind: "command" as const,
            label: copy["com.myoxus.header.option.open-in-desktop"](),
            run: () => openInApp?.showOpenInAppPage(),
            testId: "editor-option-menu-link",
          },
        ]
      : []),
  ];

  const deleteGroup: HeaderActionDescriptor[] = [
    {
      id: "trash",
      kind: "slot",
      render: () => (
        <MoveToTrash
          data-testid="editor-option-menu-delete"
          disabled={!canTrash}
          onSelect={confirmTrash}
        />
      ),
    },
  ];

  const orderedSections = [
    shareGroup,
    renameGroup,
    openViewGroup,
    infoAndHistoryGroup,
    duplicateAndTransferGroup,
    deleteGroup,
  ].filter((group) => group.length > 0);

  return (
    <>
      <UI.HeaderMenuButton
        ref={triggerRef}
        ariaLabel={copy["com.myoxus.common.open-menu"]()}
        data-testid="header-dropDownButton"
        items={orderedSections.map((group, idx) => (
          <Fragment key={idx}>
            {idx > 0 ? <UI.MenuSeparator /> : null}
            {renderCommandGroup(group)}
          </Fragment>
        ))}
        onOpenChange={(next) => {
          setMenuOpen(next);
          if (next) track.$.header.docOptions.open();
        }}
        open={menuOpen}
      />

      <TemplateCheckDialog
        onOpenChange={closeModalChannel}
        open={activeModal === "template-check"}
        returnFocusRef={triggerRef}
        sourceDocId={page.id}
      />

      <UI.Modal
        contentOptions={{ "data-testid": "document-share-dialog" }}
        onOpenChange={closeModalChannel}
        open={activeModal === "share"}
        returnFocus={activeModal === "none"}
        returnFocusRef={activeModal === "none" ? triggerRef : undefined}
        title={copy["com.myoxus.share-menu.shareButton"]()}
        width="lg"
      >
        <ShareMenuContent
          currentPage={page}
          onEnableServer={() =>
            migrateWorkspace(workspace, { openPageId: page.id })
          }
          workspaceMetadata={workspace.meta}
        />
      </UI.Modal>

      <DocumentLinksDialog
        onOpenChange={closeModalChannel}
        open={activeModal === "links"}
        returnFocusRef={activeModal === "none" ? triggerRef : undefined}
      />

      {isRemote ? (
        <DocumentReviewRequestModal
          open={activeModal === "request-review"}
          onOpenChange={closeModalChannel}
          initialDocument={{
            externalId: page.id,
            title: editor.doc.title$.value || copy["Untitled"](),
          }}
          lockDocument
          onOpenShare={() => setActiveModal("share")}
          returnFocus={activeModal === "none"}
          returnFocusRef={activeModal === "none" ? triggerRef : undefined}
        />
      ) : null}
    </>
  );
}
