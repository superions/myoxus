import { TrashPageFooter } from "@myoxus/core/components/pure/trash-page-footer";
import { useGuard } from "@myoxus/core/components/guard";
import { PageRegistrationRecovery } from "@myoxus/core/components/page-registration-recovery";
import {
  type Doc,
  DocsService,
  DocumentLifecycleStore,
} from "@myoxus/core/modules/doc";
import { type Editor, EditorsService } from "@myoxus/core/modules/editor";
import { GuardService } from "@myoxus/core/modules/permissions";
import { ViewBody, ViewTitle } from "@myoxus/core/modules/workbench";
import { ViewService } from "@myoxus/core/modules/workbench/services/view";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { DocumentEditorKind } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { FrameworkScope, useLiveData, useService } from "@myoxus/infra";
import type { PageRegistrationState } from "@myoxus/storage";
import { Button, Center, MyoxusText, Stack } from "@myoxus/ui-facade";
import {
  type PropsWithChildren,
  type ReactNode,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
} from "react";

function useLoadDocument(pageId: string) {
  const workspace = useService(WorkspaceService).workspace;
  const docsService = useService(DocsService);
  const viewService = useService(ViewService);

  const docListReady = useLiveData(docsService.list.isReady$);
  const docRecord = useLiveData(docsService.list.doc$(pageId));

  const [doc, setDoc] = useState<Doc | null>(null);
  const [editor, setEditor] = useState<Editor | null>(null);
  const [docContentMissing, setDocContentMissing] = useState(false);
  useLayoutEffect(() => {
    setDocContentMissing(false);
    if (!docRecord) {
      setDoc(null);
      setEditor(null);
      return;
    }
    const opened = docsService.open(pageId);
    if (!opened) {
      return;
    }
    const { doc: loadedDoc, release } = opened;
    setDoc(loadedDoc);
    const createdEditor = loadedDoc.scope.get(EditorsService).createEditor();
    const unbind = createdEditor.bindWorkbenchView(viewService.view);
    setEditor(createdEditor);

    return () => {
      unbind();
      createdEditor.dispose();
      release();
    };
  }, [docRecord, docsService, pageId, viewService.view]);

  const isInTrash$ = useMemo(() => doc?.meta$.map((meta) => meta.trash), [doc]);
  const isInTrash = useLiveData(isInTrash$);
  useEffect(() => {
    if (doc && isInTrash) {
      doc.virgultumDoc.readonly = true;
    }
  }, [doc, isInTrash]);

  useEffect(() => {
    if (!doc || doc.virgultumDoc.root) {
      setDocContentMissing(false);
      return;
    }

    // Classify a rootless document as missing only after DocFrontend has
    // finished loading with no pending apply/save job AND the server reported
    // absence; `state.ready` lags `synced` while local apply jobs settle.
    const subscription = workspace.engine.doc
      .docState$(pageId)
      .subscribe((state) => {
        if (doc.virgultumDoc.root || state.ready) {
          setDocContentMissing(false);
          return;
        }
        if (state.loaded && !state.updating && state.remoteMissing) {
          setDocContentMissing(true);
        }
      });
    return () => subscription.unsubscribe();
  }, [doc, pageId, workspace]);

  return {
    doc,
    editor,
    docListReady,
    docContentMissing,
  };
}

function DetailPagePermissionGate({
  pageId,
  isLocalCreate,
  lifecycleState,
  standardPage,
  children,
  skeleton,
  notFound,
}: PropsWithChildren<{
  pageId: string;
  isLocalCreate: boolean;
  lifecycleState: string;
  standardPage?: boolean;
  skeleton: ReactNode;
  notFound: ReactNode;
}>) {
  const canAccess = useGuard("Doc_Read", pageId);
  const guard = useService(GuardService);
  const docs = useService(DocsService);
  const docRecord = useLiveData(docs.list.doc$(pageId));
  const resolvedEditorKind = useLiveData(docRecord?.editorKind$);
  useEffect(() => {
    if (
      BUILD_CONFIG.isElectron &&
      standardPage &&
      resolvedEditorKind !== "workbook" &&
      resolvedEditorKind !== "text_document" &&
      canAccess &&
      lifecycleState === "available"
    )
      guard.confirmDesktopPage(pageId);
  }, [
    guard,
    standardPage,
    resolvedEditorKind,
    canAccess,
    lifecycleState,
    pageId,
  ]);
  const canCreateDoc = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });
  // Keep a locally created document mounted across the brief window between
  // `creating -> available` and the first authoritative `getDocRolePermissions`
  // response so the editor never unmounts or drops cursor focus.
  const [admittedDocId, setAdmittedDocId] = useState<string | null>(() =>
    isLocalCreate ? pageId : null,
  );
  useEffect(() => {
    if (isLocalCreate) {
      setAdmittedDocId(pageId);
    } else if (admittedDocId === pageId && lifecycleState === "not-found") {
      setAdmittedDocId(null);
    }
  }, [admittedDocId, isLocalCreate, lifecycleState, pageId]);

  const keepOptimisticCreate =
    (isLocalCreate || admittedDocId === pageId) &&
    lifecycleState !== "not-found" &&
    canCreateDoc;

  if (canAccess === undefined) {
    if (keepOptimisticCreate) {
      return children;
    }
    return skeleton;
  }
  if (!canAccess) {
    return notFound;
  }
  return children;
}

type DetailProps = PropsWithChildren<{
  pageId: string;
  skeleton: ReactNode;
  notFound: ReactNode;
  workbook?: ReactNode;
  textDoc?: ReactNode;
}>;

type Resolution = DocumentEditorKind | "unavailable" | "unsupported";

/** Never infer a Page from a failed read or a rootless Yjs signal.
 * Only local documents and a local pending Page have a known kind before registration. */
export function DetailPageWrapper(props: DetailProps) {
  return <ResolveDocument key={props.pageId} {...props} />;
}

function ResolveDocument(props: DetailProps) {
  const { pageId, skeleton, notFound } = props;
  const t = useI18n();
  const docs = useService(DocsService);
  const workspace = useService(WorkspaceService).workspace;
  const guard = useService(GuardService);
  const [offlinePage, setOfflinePage] = useState(false);
  const lifecycleStore = useService(DocumentLifecycleStore);
  const lifecycleState$ = useMemo(
    () => lifecycleStore.state$(pageId),
    [lifecycleStore, pageId],
  );
  const lifecycleState = useLiveData(lifecycleState$);
  const isLocalCreate =
    lifecycleState === "creating" &&
    !lifecycleStore.isRemoteMembershipPending(pageId);

  const docRecord = useLiveData(docs.list.doc$(pageId));
  const trashed = useLiveData(docRecord?.trash$);
  const resolvedEditorKind = useLiveData(docRecord?.editorKind$);
  const [pageRegistration, setPageRegistration] = useState<
    PageRegistrationState | null | undefined
  >();

  useEffect(() => {
    const subscription = workspace.engine.doc
      .docState$(pageId)
      .subscribe((state) => {
        setPageRegistration(state.pageRegistration);
        if (!BUILD_CONFIG.isElectron) return;
        // A cold desktop restart observes local membership before the first
        // remote pull. Restore only a previously authorized standard Page
        // with an applied leaf. Do not mark the remote lifecycle available.
        // A disconnected pull can remain in-flight without emitting a retry.
        setOfflinePage(
          !state.synced &&
            state.loaded &&
            state.ready &&
            !state.remoteMissing &&
            (!state.pageRegistration ||
              state.pageRegistration === "registered"),
        );
      });
    return () => subscription.unsubscribe();
  }, [pageId, workspace]);

  useEffect(() => {
    if (!docRecord || trashed || lifecycleState === "not-found") return;
    // Membership is confirmed by the first leaf pull. Connect the workspace
    // descriptor, without creating a Store, DocScope or Page editor.
    workspace.docCollection.getDoc(pageId)?.load();
    return workspace.engine.doc.addPriority(pageId, 10);
  }, [docRecord, pageId, workspace, trashed, lifecycleState]);

  // Trash permits lifecycle actions but no new document reads. A local
  // workspace can still render the ordinary offline Page as before.
  if (trashed && docRecord && workspace.flavour !== "local") {
    return (
      <ViewBody>
        <Center flex={1}>
          <TrashPageFooter doc={docRecord} />
        </Center>
      </ViewBody>
    );
  }
  if (lifecycleState === "not-found") return notFound;
  if (
    pageRegistration === "unresolved" ||
    (pageRegistration === "legacy" && !docRecord)
  ) {
    return (
      <>
        <ViewTitle title={t["com.myoxus.doc.recovery.title"]()} />
        <ViewBody>
          <Stack>
            <PageRegistrationRecovery docId={pageId} />
          </Stack>
        </ViewBody>
      </>
    );
  }
  if (pageRegistration === "pending" && !isLocalCreate) {
    return skeleton;
  }
  if (pageRegistration === "deleted") {
    return notFound;
  }
  const restorePage =
    offlinePage &&
    !!docRecord &&
    resolvedEditorKind !== "workbook" &&
    resolvedEditorKind !== "text_document" &&
    guard.hasConfirmedDesktopPage(pageId);
  if (lifecycleState === "creating" && !isLocalCreate && !restorePage)
    return skeleton;
  return (
    <EditorRoute
      {...props}
      restorePage={restorePage}
      isLocalCreate={isLocalCreate}
      lifecycleState={lifecycleState}
    />
  );
}

type RouteProps = DetailProps & {
  isLocalCreate: boolean;
  lifecycleState: string;
};

function EditorRoute(props: RouteProps & { restorePage: boolean }) {
  const { pageId, skeleton, workbook, textDoc, isLocalCreate, restorePage } =
    props;
  const docs = useService(DocsService);
  const workspace = useService(WorkspaceService).workspace;
  const t = useI18n();
  const [kind, setKind] = useState<Resolution | undefined>(() =>
    workspace.flavour === "local" || isLocalCreate || restorePage
      ? DocumentEditorKind.STANDARD
      : undefined,
  );
  const supportsWorkbook = !!workbook;
  const supportsTextDoc = !!textDoc;
  useEffect(() => {
    // Keep an already mounted editor across connectivity changes. Only
    // bootstrap an unresolved route, never replace a different editor kind.
    if (kind) return;
    if (isLocalCreate || restorePage) {
      setKind(DocumentEditorKind.STANDARD);
      return;
    }
    const controller = new AbortController();
    void docs.getDocumentEditorKind(pageId, controller.signal).then(
      (result) => {
        if (controller.signal.aborted) return;
        if (result === DocumentEditorKind.STANDARD) {
          setKind(DocumentEditorKind.STANDARD);
        } else if (result === DocumentEditorKind.WORKBOOK) {
          setKind(
            supportsWorkbook ? DocumentEditorKind.WORKBOOK : "unsupported",
          );
        } else if (result === DocumentEditorKind.TEXT_DOCUMENT) {
          setKind(
            supportsTextDoc ? DocumentEditorKind.TEXT_DOCUMENT : "unsupported",
          );
        } else {
          setKind(result ? "unsupported" : "unavailable");
        }
      },
      () => {
        if (!controller.signal.aborted) setKind("unavailable");
      },
    );
    return () => controller.abort();
  }, [
    supportsWorkbook,
    supportsTextDoc,
    docs,
    isLocalCreate,
    restorePage,
    kind,
    pageId,
  ]);

  if (!kind) return skeleton;
  if (kind === DocumentEditorKind.STANDARD) return <PageScopes {...props} />;
  return (
    <DetailPagePermissionGate {...props}>
      {kind === DocumentEditorKind.WORKBOOK ? (
        workbook
      ) : kind === DocumentEditorKind.TEXT_DOCUMENT ? (
        textDoc
      ) : (
        <ViewBody>
          <Center flex={1}>
            <Stack align="center">
              <MyoxusText role="alert">
                {kind === "unsupported"
                  ? t["com.myoxus.editor.unsupported"]()
                  : t["com.myoxus.workbench.route.error.title"]()}
              </MyoxusText>
              {kind === "unavailable" && (
                <Button
                  onClick={() => {
                    setKind(undefined);
                  }}
                >
                  {t["Retry"]()}
                </Button>
              )}
            </Stack>
          </Center>
        </ViewBody>
      )}
    </DetailPagePermissionGate>
  );
}

function PageScopes({
  pageId,
  skeleton,
  notFound,
  children,
  isLocalCreate,
  lifecycleState,
}: RouteProps) {
  const { doc, editor, docListReady, docContentMissing } =
    useLoadDocument(pageId);

  if (docListReady && (!doc || docContentMissing)) {
    return notFound;
  }
  if (!doc || !editor) {
    return skeleton;
  }

  return (
    <DetailPagePermissionGate
      pageId={pageId}
      standardPage
      isLocalCreate={isLocalCreate}
      lifecycleState={lifecycleState}
      skeleton={skeleton}
      notFound={notFound}
    >
      <FrameworkScope scope={doc.scope}>
        <FrameworkScope scope={editor.scope}>{children}</FrameworkScope>
      </FrameworkScope>
    </DetailPagePermissionGate>
  );
}
