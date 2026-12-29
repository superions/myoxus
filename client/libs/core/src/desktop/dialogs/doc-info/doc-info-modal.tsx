// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { DocumentReviewRequestModal } from "@myoxus/core/modules/database/assistance/document-review-request-modal";
import {
  type DialogComponentProps,
  WorkspaceDialogService,
} from "@myoxus/core/modules/dialogs";
import type { WORKSPACE_DIALOG_SCHEMA } from "@myoxus/core/modules/dialogs/constant";
import { type Doc, DocService, DocsService } from "@myoxus/core/modules/doc";
import {
  historySearch,
  type HistoryMode,
} from "@myoxus/core/modules/doc-versioning/history-navigation";
import { DocumentPropertiesPanel } from "@myoxus/core/modules/document-custom-properties";
import {
  DocumentMetadataCacheService,
  DocumentMetadataEditorView,
  type DocumentReviewRequestPrefill,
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
import { Modal } from "@myoxus/ui-facade";
import { useCallback, useEffect, useRef, useState } from "react";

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

  const closeWithoutRestoreFocus = useCallback(() => {
    setState((prev) => ({
      ...prev,
      shouldRestoreFocus: false,
      visible: false,
    }));
  }, []);

  return { ...state, setVisible, closeWithoutRestoreFocus };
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
  const workbench = useServiceOptional(WorkbenchService)?.workbench;

  const allowDocumentUpdate = useGuard("Doc_Update", props.docId);
  const allowWorkspaceDefaults = useGuard("Workspace_Settings_Update");
  const isServerAdmin = Boolean(useLiveData(userFeatures.userFeature.isAdmin$));
  const {
    activeDoc,
    setVisible,
    closeWithoutRestoreFocus,
    shouldRestoreFocus,
    visible,
  } = useDocumentDialogLifecycle(props.docId);
  const reactiveTitle = useLiveData(activeDoc?.record.title$);
  const [returnTab, setReturnTab] = useState(props.initialTab);
  const [reviewRequestPrefill, setReviewRequestPrefill] = useState<
    DocumentReviewRequestPrefill | null | undefined
  >(undefined);
  const reviewRequestOpen = reviewRequestPrefill !== undefined;
  const closedRef = useRef(false);
  const closeOnce = useCallback(() => {
    if (closedRef.current) return;
    closedRef.current = true;
    props.close();
  }, [props]);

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

  const openHistory = useCallback(
    (
      selection: { snapshotId: string; versionId?: string | null },
      mode: HistoryMode,
    ) => {
      if (!workbench || !props.docId) return;
      const search = historySearch("", {
        selection: {
          snapshotId: selection.snapshotId,
          ...(selection.versionId ? { versionId: selection.versionId } : {}),
        },
        mode,
      });
      closeWithoutRestoreFocus();
      workbench.open(`/${props.docId}${search}`, { at: "active" });
    },
    [workbench, props.docId, closeWithoutRestoreFocus],
  );

  const handleReviewCreated = useCallback(() => {
    if (!props.docId) return;
    void metadataCacheService
      .hydrateModel(props.docId, { refresh: true })
      .catch(() => undefined);
    metadataCacheService.invalidateIndex();
  }, [metadataCacheService, props.docId]);

  if (!activeDoc || !props.docId) {
    return null;
  }

  const docTitle = reactiveTitle || i18n["Untitled"]();
  const readOnlyMode = Boolean(props.readonly) || !allowDocumentUpdate;
  const allowEditingPolicy = !props.readonly;

  return (
    <FrameworkScope scope={activeDoc.scope}>
      <Modal
        contentOptions={{
          "aria-label": i18n["com.myoxus.document-metadata.title"](),
          "data-testid": "document-metadata-dialog",
        }}
        onExitTransitionEnd={() => {
          if (!visible) closeOnce();
        }}
        onOpenChange={setVisible}
        open={visible && !reviewRequestOpen}
        returnFocus={shouldRestoreFocus && !reviewRequestOpen}
        returnFocusRef={reviewRequestOpen ? undefined : props.returnFocusRef}
        title={<DocumentTitleHeader />}
        width="xl"
      >
        <DocumentMetadataEditorView
          canConfigureWorkspaceDefaults={
            allowEditingPolicy && allowWorkspaceDefaults
          }
          canOpenGlobalPolicy={allowEditingPolicy && isServerAdmin}
          detailsLayout="dialog"
          docId={props.docId}
          editTabFooter={
            <DocumentPropertiesPanel
              docId={props.docId}
              readonly={readOnlyMode}
            />
          }
          graphqlService={graphql}
          initialTab={returnTab}
          metadataCache={metadataCacheService}
          onConfigureWorkspaceDefaults={openWorkspaceDefaults}
          onOpenGlobalPolicy={openAdminPolicy}
          onOpenHistory={openHistory}
          onRequestReview={(prefill) => {
            setReturnTab("review");
            setReviewRequestPrefill(prefill ?? null);
          }}
          readonly={readOnlyMode}
          showSummary={false}
        />
      </Modal>
      <DocumentReviewRequestModal
        open={visible && reviewRequestOpen}
        onOpenChange={(open) => {
          if (!open) setReviewRequestPrefill(undefined);
        }}
        onExitTransitionEnd={() => {
          if (!visible) closeOnce();
        }}
        initialDocument={{
          id: reviewRequestPrefill?.sourceDocumentId ?? null,
          externalId: props.docId,
          title: docTitle,
        }}
        lockDocument
        initialReviewerId={reviewRequestPrefill?.reviewerId ?? null}
        initialDestinationDatabaseId={
          reviewRequestPrefill?.destinationDatabaseId ?? null
        }
        initialNote={reviewRequestPrefill?.note ?? null}
        initialAutoTransitionStatus={reviewRequestPrefill?.autoTransitionStatus}
        initialAutoVersionOnApproval={
          reviewRequestPrefill?.autoVersionOnApproval
        }
        initialCreateHandoverTask={reviewRequestPrefill?.createHandoverTask}
        previousReviewRunId={reviewRequestPrefill?.previousReviewRunId ?? null}
        onCreated={handleReviewCreated}
        returnFocus={false}
      />
    </FrameworkScope>
  );
}
