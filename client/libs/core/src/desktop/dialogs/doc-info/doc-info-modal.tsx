// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import {
  type DialogComponentProps,
  WorkspaceDialogService,
} from "@myoxus/core/modules/dialogs";
import type { WORKSPACE_DIALOG_SCHEMA } from "@myoxus/core/modules/dialogs/constant";
import { type Doc, DocService, DocsService } from "@myoxus/core/modules/doc";
import { DocumentPropertiesPanel } from "@myoxus/core/modules/document-custom-properties";
import {
  DocumentMetadataCacheService,
  DocumentMetadataEditorView,
} from "@myoxus/core/modules/document-metadata";
import {
  GraphQLService,
  ServerService,
  UserFeatureService,
} from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench/services/workbench";
import { useI18n } from "@myoxus/i18n";
import {
  FrameworkScope,
  useLiveData,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import { Modal, Stack } from "@myoxus/ui-facade";
import { useCallback, useEffect, useState } from "react";

interface DialogState {
  activeDoc: Doc | null;
  visible: boolean;
  shouldRestoreFocus: boolean;
}

function useDocumentDialogLifecycle(docId: string | undefined) {
  const docs = useService(DocsService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const [state, setState] = useState<DialogState>({
    activeDoc: null,
    shouldRestoreFocus: true,
    visible: true,
  });

  useEffect(() => {
    if (!docId) return;
    const opened = docs.open(docId);
    if (!opened) return;
    setState((prev) => ({ ...prev, activeDoc: opened.doc }));
    return () => {
      opened.release();
      setState((prev) => ({ ...prev, activeDoc: null }));
    };
  }, [docId, docs]);

  useEffect(() => {
    if (!workbench) return;
    const initialPath = `${workbench.location$.value.pathname}?${workbench.location$.value.search}`;
    const subscription = workbench.location$.subscribe((location) => {
      const currentPath = `${location.pathname}?${location.search}`;
      if (currentPath !== initialPath) {
        setState((prev) => ({
          ...prev,
          shouldRestoreFocus: false,
          visible: false,
        }));
      }
    });
    return () => subscription.unsubscribe();
  }, [workbench]);

  const setVisible = useCallback((visible: boolean) => {
    setState((prev) => ({ ...prev, visible }));
  }, []);

  return { ...state, setVisible };
}

function DocumentTitleHeader() {
  const docService = useService(DocService);
  const rawTitle = useLiveData(docService.doc.record.title$);
  const i18n = useI18n();
  return rawTitle ? rawTitle : i18n["Untitled"]();
}

/** Desktop document-metadata modal bound to the server metadata editor view. */
export function DocInfoDialog(
  props: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["doc-info"]>,
) {
  const i18n = useI18n();
  const metadataCacheService = useService(DocumentMetadataCacheService);
  const graphql = useService(GraphQLService);
  const server = useService(ServerService);
  const userFeatures = useService(UserFeatureService);
  const dialogs = useService(WorkspaceDialogService);

  const allowDocumentUpdate = useGuard("Doc_Update", props.docId);
  const allowWorkspaceDefaults = useGuard("Workspace_Settings_Update");
  const isServerAdmin = Boolean(useLiveData(userFeatures.userFeature.isAdmin$));
  const { activeDoc, setVisible, shouldRestoreFocus, visible } =
    useDocumentDialogLifecycle(props.docId);

  useEffect(() => {
    userFeatures.userFeature.revalidate();
  }, [userFeatures]);

  const openWorkspaceDefaults = useCallback(() => {
    dialogs.open("workspace-settings", { activeTab: "workspace:documents" });
  }, [dialogs]);

  const openAdminPolicy = useCallback(() => {
    const target = new URL(
      "/adminfrontend/documents?tab=metadata",
      server.server.baseUrl,
    );
    window.open(target.href, "_blank", "noopener,noreferrer");
  }, [server]);

  if (!activeDoc || !props.docId) {
    return null;
  }

  const readOnlyMode = Boolean(props.readonly) || !allowDocumentUpdate;
  const allowEditingPolicy = !props.readonly;

  return (
    <FrameworkScope scope={activeDoc.scope}>
      <Modal
        contentOptions={{
          "aria-label": i18n["com.myoxus.document-metadata.title"](),
          "data-testid": "document-metadata-dialog",
        }}
        onExitTransitionEnd={props.close}
        onOpenChange={setVisible}
        open={visible}
        returnFocus={shouldRestoreFocus}
        returnFocusRef={props.returnFocusRef}
        title={<DocumentTitleHeader />}
        width="xl"
      >
        <Stack>
          <DocumentMetadataEditorView
            canConfigureWorkspaceDefaults={
              allowEditingPolicy && allowWorkspaceDefaults
            }
            canOpenGlobalPolicy={allowEditingPolicy && isServerAdmin}
            detailsLayout="dialog"
            docId={props.docId}
            graphqlService={graphql}
            metadataCache={metadataCacheService}
            onConfigureWorkspaceDefaults={openWorkspaceDefaults}
            onOpenGlobalPolicy={openAdminPolicy}
            readonly={readOnlyMode}
            showSummary={false}
          />
          <DocumentPropertiesPanel
            docId={props.docId}
            readonly={readOnlyMode}
          />
        </Stack>
      </Modal>
    </FrameworkScope>
  );
}
