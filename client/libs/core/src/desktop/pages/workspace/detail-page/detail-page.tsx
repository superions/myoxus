import { useGuard } from "@myoxus/core/components/guard";
import { useRegisterVirgultumEditorCommands } from "@myoxus/core/components/hooks/myoxus/use-register-virgultum-editor-commands";
import { useDocumentViewContext } from "@myoxus/core/components/hooks/use-document-view-context";
import { NavigateContext } from "@myoxus/core/components/hooks/use-navigate-helper";
import { MyoxusErrorBoundary } from "@myoxus/core/components/myoxus/myoxus-error-boundary";
import { PageDetailEditor } from "@myoxus/core/components/page-detail-editor";
import { TrashPageFooter } from "@myoxus/core/components/pure/trash-page-footer";
import { TopTip } from "@myoxus/core/components/top-tip";
import { DocumentReviewBanner } from "@myoxus/core/modules/document-metadata/document-review-banner";
import { DocumentActivePeopleTool } from "@myoxus/core/modules/content-presence/document-active-people-tool";
import {
  DocService,
  DocsService,
  DocumentLifecycleStore,
} from "@myoxus/core/modules/doc";
import {
  HistoryNavigationProvider,
  useHistoryNavigation,
} from "@myoxus/core/modules/doc-versioning/history-navigation";
import { EditorService } from "@myoxus/core/modules/editor";
import { JournalService } from "@myoxus/core/modules/journal";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { RecentWorkspaceItemsService } from "@myoxus/core/modules/quicksearch";
import {
  useIsActiveView,
  useWorkbenchSurfaceScrollViewport,
  ViewBody,
  ViewFooter,
  ViewHeader,
  WorkbenchToolLayoutBinding,
} from "@myoxus/core/modules/workbench";
import { ViewService } from "@myoxus/core/modules/workbench/services/view";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { WorkspaceContentOperationService } from "@myoxus/core/modules/workspace-content-operation";
import { WorkspaceContentResourceKindType } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { LiveData, useLiveData, useService, useServices } from "@myoxus/infra";
import {
  readRootOverviewDocId,
  resolveOverviewRouteForDocId,
} from "../overview/local-resolver";
import {
  DetailPageEditorFrame,
  DetailPageEditorViewport,
  DetailPageMainFrame,
} from "@myoxus/ui-facade";
import {
  lazy,
  Suspense,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { useParams } from "react-router";

import {
  WorkbenchRouteAccessDenied,
  WorkbenchRouteLoading,
  WorkbenchRouteNotFound,
} from "../../404";
import { PresentationAuthoringToolbar } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/presentation-authoring";
import { isDiagramStudioMeta } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/diagram-studio/studio-meta";

const LazyDiagramStudioToolbar = lazy(() =>
  import("@myoxus/core/editor/view-extensions/editor-view/editor-chrome/diagram-studio").then(
    (module) => ({
      default: module.DiagramStudioToolbar,
    }),
  ),
);
import { DetailPageHeader } from "./detail-page-header";
import { DocumentStatusBar } from "./document-status-bar";
import { DetailPageWrapper } from "./detail-page-wrapper";
import { useDocumentEditorLifecycle } from "./document-editor-lifecycle";
import { AiChatSidecard } from "./sidecards/ai-chat/sidecard";
import { AnalyticsSidecard } from "./sidecards/analytics/sidecard";
import { CalendarSidecards } from "./sidecards/calendar-sidecards";
import { CommentsSidecard } from "./sidecards/comments/sidecard";
import { DocumentSidecards } from "./sidecards/document-sidecards";
import { FindReplaceSidecard } from "./sidecards/find-replace/sidecard";
import { FramesSidecard } from "./sidecards/frames/sidecard";
import { JournalConflictBlock } from "./sidecards/journal";

const WorkbookDetail = lazy(() => import("./workbook-detail"));
const TextDocDetail = lazy(() => import("./text-doc-detail"));

const HistoryView = lazy(async () => ({
  default: (await import("./history-view")).HistoryView,
}));

function DocumentRouteFailure({ pageId }: { pageId: string }) {
  const docsService = useService(DocsService);
  const docRecord = useLiveData(docsService.list.doc$(pageId));
  const canAccess = useGuard("Doc_Read", pageId);
  const workspace = useService(WorkspaceService).workspace;
  const operations = useService(WorkspaceContentOperationService);
  const location = useLiveData(useService(ViewService).view.location$);
  const navigate = useContext(NavigateContext);
  const [resolving, setResolving] = useState(
    !docRecord && workspace.flavour !== "local",
  );

  useEffect(() => {
    // Live or denied local records take precedence over moved-document redirects.
    if (docRecord || workspace.flavour === "local" || !navigate) {
      setResolving(false);
      return;
    }
    let cancelled = false;
    setResolving(true);
    void operations
      .resolveRedirect({
        workspaceId: workspace.id,
        resource: {
          kind: WorkspaceContentResourceKindType.Document,
          id: pageId,
        },
      })
      .then(
        (target) => {
          if (cancelled) {
            return;
          }
          if (
            target &&
            (target.workspaceId !== workspace.id || target.id !== pageId)
          ) {
            void navigate(
              `/workspace/${target.workspaceId}/${target.id}${location.search}${location.hash}`,
              { replace: true },
            );
          }
          setResolving(false);
        },
        () => {
          if (!cancelled) {
            setResolving(false);
          }
        },
      );
    return () => {
      cancelled = true;
    };
  }, [
    docRecord,
    location.hash,
    location.search,
    navigate,
    operations,
    pageId,
    workspace,
  ]);

  if (resolving && !docRecord) {
    return <WorkbenchRouteLoading />;
  }
  return docRecord && canAccess === false ? (
    <WorkbenchRouteAccessDenied />
  ) : (
    <WorkbenchRouteNotFound />
  );
}

/**
 * Core document editor component.
 *
 * Reads all necessary services from the DI context (workbench, view, editor,
 * doc, workspace, global context) and renders the full editor UI with all
 * contextual sidecards.
 *
 * This component assumes it is mounted inside a `FrameworkScope` that contains
 * valid `EditorService` and `DocService` instances (set up by
 * `<DetailPageWrapper>`).
 */
function DocumentEditorView() {
  const {
    editorService,
    docService,
    workspaceService,
    recentWorkspaceItemsService,
  } = useServices({
    EditorService,
    DocService,
    WorkspaceService,
    RecentWorkspaceItemsService,
  });
  const journalService = useService(JournalService);
  const lifecycleStore = useService(DocumentLifecycleStore);
  const t = useI18n();

  const editor = editorService.editor;
  const workspace = workspaceService.workspace;
  const doc = docService.doc;

  const mode = useLiveData(editor.mode$);
  const primaryMode = useLiveData(doc.primaryMode$);
  const docMeta = useLiveData(doc.meta$);
  const isDiagramStudio = isDiagramStudioMeta(docMeta);
  const readingMode = useLiveData(editor.readingMode$);
  const isInTrash$ = useMemo(() => doc.meta$.map((meta) => meta.trash), [doc]);
  const isInTrash = useLiveData(isInTrash$);
  const editorContainer = useLiveData(editor.editorContainer$);
  const journalDate = useLiveData(journalService.journalDate$(doc.id));
  const isJournal = Boolean(journalDate);
  const lifecycleState$ = useMemo(
    () => lifecycleStore.state$(doc.id),
    [lifecycleStore, doc.id],
  );
  const lifecycleState = useLiveData(lifecycleState$);
  const isLocalCreate =
    lifecycleState === "creating" &&
    !lifecycleStore.isRemoteMembershipPending(doc.id);

  const scrollViewportRef = useWorkbenchSurfaceScrollViewport();
  const isActiveView = useIsActiveView();
  // DetailPagePermissionGate owns the initial `getDocRolePermissions` fetch;
  // reuse its cached result rather than scheduling a duplicate revalidation.
  const canEdit = useGuard("Doc_Update", doc.id, { revalidate: "if-missing" });
  const canCreateDoc = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });
  const [admittedDocId, setAdmittedDocId] = useState<string | null>(() =>
    isLocalCreate ? doc.id : null,
  );
  useEffect(() => {
    if (isLocalCreate) {
      setAdmittedDocId(doc.id);
    } else if (admittedDocId === doc.id && lifecycleState === "not-found") {
      setAdmittedDocId(null);
    }
  }, [admittedDocId, doc.id, isLocalCreate, lifecycleState]);
  const optimisticCreateEditable =
    canEdit === undefined &&
    (isLocalCreate || admittedDocId === doc.id) &&
    lifecycleState !== "not-found" &&
    canCreateDoc;
  const readonly = (!canEdit && !optimisticCreateEditable) || isInTrash;
  const effectiveReadonly = readonly || (mode === "page" && readingMode);

  useEffect(() => {
    if (!isInTrash) {
      recentWorkspaceItemsService.addRecentDoc(doc.id);
    }
  }, [doc.id, isInTrash, recentWorkspaceItemsService]);

  useDocumentViewContext({
    active: isActiveView,
    docId: doc.id,
    editorContainer,
    isInTrash,
    mode,
  });
  useRegisterVirgultumEditorCommands(editor, isActiveView, Boolean(readonly));

  const onLoad = useDocumentEditorLifecycle({
    editor,
    isJournal,
    scrollViewportRef,
  });

  const [hasScrollTop, setHasScrollTop] = useState(false);
  const [dragging, setDragging] = useState(false);

  useEffect(() => {
    const viewport = scrollViewportRef.current;
    if (!viewport) {
      return;
    }
    const syncScrollTop = () => setHasScrollTop(viewport.scrollTop > 0);
    syncScrollTop();
    viewport.addEventListener("scroll", syncScrollTop, { passive: true });
    return () => viewport.removeEventListener("scroll", syncScrollTop);
  }, [scrollViewportRef]);

  return (
    <>
      <WorkbenchToolLayoutBinding
        workspaceId={workspace.id}
        viewFamily={
          isJournal
            ? "journal"
            : mode === "page"
              ? "document-page"
              : "document-edgeless"
        }
      />
      <ViewHeader>
        <DetailPageHeader
          page={doc.virgultumDoc}
          workspace={workspace}
          permissionReadonly={Boolean(readonly)}
          onDragging={setDragging}
        />
      </ViewHeader>
      <ViewBody>
        <DetailPageMainFrame
          dynamicTopBorder={BUILD_CONFIG.isElectron}
          editorMode={mode}
          hasScrollTop={hasScrollTop}
        >
          {isJournal && journalDate ? (
            <JournalConflictBlock date={journalDate} />
          ) : null}
          <MyoxusErrorBoundary key={doc.id}>
            <TopTip pageId={doc.id} workspace={workspace} />
            <DocumentReviewBanner
              docId={doc.id}
              docTitle={doc.virgultumDoc.meta?.title ?? t["Untitled"]()}
              page={doc.virgultumDoc}
              isInTrash={Boolean(isInTrash)}
            />
            {primaryMode === "presentation" &&
            mode === "edgeless" &&
            !isInTrash ? (
              <PresentationAuthoringToolbar
                editor={editorContainer?.host ?? null}
                doc={doc}
                readonly={Boolean(readonly)}
              />
            ) : isDiagramStudio && mode === "edgeless" && !isInTrash ? (
              <Suspense fallback={null}>
                <LazyDiagramStudioToolbar
                  editor={editorContainer?.host ?? null}
                  doc={doc}
                  readonly={Boolean(readonly)}
                />
              </Suspense>
            ) : null}
            <DetailPageEditorFrame editorMode={mode}>
              <DetailPageEditorViewport
                dragging={dragging}
                editorMode={mode}
                pageModeContentBox={mode === "page"}
              >
                <PageDetailEditor
                  onLoad={onLoad}
                  readonly={effectiveReadonly}
                />
              </DetailPageEditorViewport>
            </DetailPageEditorFrame>
          </MyoxusErrorBoundary>
        </DetailPageMainFrame>
      </ViewBody>
      {isInTrash || mode === "page" ? (
        <ViewFooter>
          {isInTrash ? (
            <TrashPageFooter doc={doc} />
          ) : (
            <DocumentStatusBar permissionReadonly={Boolean(readonly)} />
          )}
        </ViewFooter>
      ) : null}

      <DocumentActivePeopleTool
        key={doc.id}
        awareness={doc.virgultumDoc.awarenessStore.awareness}
      />
      <AiChatSidecard editor={editorContainer} />
      <FindReplaceSidecard readonly={effectiveReadonly} isJournal={isJournal} />
      <DocumentSidecards
        docId={doc.id}
        docTitle={doc.virgultumDoc.meta?.title ?? t["Untitled"]()}
        editor={editorContainer?.host ?? null}
        isJournal={isJournal}
        mode={mode}
        readonly={Boolean(readonly)}
        workspaceId={workspace.id}
      />
      <CalendarSidecards
        includeJournalActivity={isJournal}
        readonly={Boolean(readonly)}
      />
      <FramesSidecard
        editor={editorContainer?.host ?? null}
        isJournal={isJournal}
        mode={mode}
      />
      <CommentsSidecard workspaceFlavour={workspace.flavour} />
      <AnalyticsSidecard
        docId={doc.id}
        workspaceFlavour={workspace.flavour}
        workspaceId={workspace.id}
      />
    </>
  );
}

/**
 * The document route retains its live Doc/Editor scope while switching between
 * the editable document and readonly URL-addressed history. Each subview mounts
 * its own Workbench islands; only document mode binds editing commands and tools.
 */
function DocumentDetailContent() {
  const navigation = useHistoryNavigation();
  return navigation.state.open ? (
    <Suspense fallback={<WorkbenchRouteLoading />}>
      <HistoryView />
    </Suspense>
  ) : (
    <DocumentEditorView />
  );
}

function DocumentDetailView() {
  const doc = useService(DocService).doc;
  const workspace = useService(WorkspaceService).workspace;
  const view = useService(ViewService).view;

  return (
    <HistoryNavigationProvider key={`${workspace.id}:${doc.id}:${view.id}`}>
      <DocumentDetailContent />
    </HistoryNavigationProvider>
  );
}

function OverviewDocumentRedirectGate({
  pageId,
  children,
}: {
  pageId: string;
  children: React.ReactNode;
}) {
  const docsService = useService(DocsService);
  const organizeService = useService(OrganizeService);
  const workspace = useService(WorkspaceService).workspace;
  const view = useService(ViewService).view;
  const docKind$ = useMemo(
    () =>
      LiveData.from(
        docsService.docKind$(pageId),
        docsService.resolveDocKind(pageId),
      ),
    [docsService, pageId],
  );
  const docKind = useLiveData(docKind$);
  const foldersLoading = useLiveData(organizeService.folderTree.isLoading$);
  const folderRows = useLiveData(organizeService.folderTree.allFolderRows$);
  const [rootOverviewDocId, setRootOverviewDocId] = useState<string | null>(
    () => readRootOverviewDocId(workspace.rootYDoc),
  );
  useEffect(() => {
    const sync = () =>
      setRootOverviewDocId(readRootOverviewDocId(workspace.rootYDoc));
    sync();
    workspace.rootYDoc.on("update", sync);
    return () => {
      workspace.rootYDoc.off("update", sync);
    };
  }, [workspace.rootYDoc]);
  const isOverviewDoc =
    docKind === "overview" ||
    rootOverviewDocId === pageId ||
    folderRows.some(
      (row) => row.type === "folder" && row.overviewDocId === pageId,
    );

  useEffect(() => {
    if (!isOverviewDoc || foldersLoading) {
      return;
    }
    const target = resolveOverviewRouteForDocId(pageId, folderRows);
    // Defer to the next macrotask so parent `useBindWorkbenchToBrowserRouter`
    // effects have attached `view.history.listen(...)` on cold direct loads.
    const timer = window.setTimeout(() => {
      view.replace(target);
    }, 0);
    return () => window.clearTimeout(timer);
  }, [folderRows, foldersLoading, isOverviewDoc, pageId, view]);

  if (isOverviewDoc) {
    return <WorkbenchRouteLoading />;
  }
  return children;
}

/**
 * Lazy route entry point for the document detail page.
 *
 * Reads `:pageId` from the URL, checks whether the current user has `Doc_Read`
 * permission, and renders either the document wrapped in `<DetailPageWrapper>`
 * or appropriate fallback UIs (skeleton while loading, 404 when not found / no
 * access).
 */
export function Component() {
  const { pageId } = useParams();
  if (!pageId) {
    return null;
  }
  return (
    <OverviewDocumentRedirectGate pageId={pageId}>
      <DetailPageWrapper
        workbook={
          <HistoryNavigationProvider>
            <Suspense fallback={<WorkbenchRouteLoading />}>
              <WorkbookDetail pageId={pageId} />
            </Suspense>
          </HistoryNavigationProvider>
        }
        textDoc={
          <HistoryNavigationProvider>
            <Suspense fallback={<WorkbenchRouteLoading />}>
              <TextDocDetail pageId={pageId} />
            </Suspense>
          </HistoryNavigationProvider>
        }
        pageId={pageId}
        skeleton={<WorkbenchRouteLoading />}
        notFound={<DocumentRouteFailure pageId={pageId} />}
      >
        <DocumentDetailView />
      </DetailPageWrapper>
    </OverviewDocumentRedirectGate>
  );
}
