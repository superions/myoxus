// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type PublicTemplateImportSpec,
  ShareHeaderActions,
} from "@myoxus/core/components/cloud/share-header-actions";
import { MyoxusErrorBoundary } from "@myoxus/core/components/myoxus/myoxus-error-boundary";
import { PageDetailEditor } from "@myoxus/core/components/page-detail-editor";
import { AppContainer } from "@myoxus/core/desktop/components/app-container";
import { PageNotFound } from "@myoxus/core/desktop/pages/404";
import { EditorOutlineViewer } from "@myoxus/core/editor/outline-viewer/editor-outline-viewer";
import type { MyoxusEditorContainer } from "@myoxus/core/editor/virgultum/doc-editor";
import { VirgultumHeaderTitle } from "@myoxus/core/editor/virgultum/doc-header/title";
import { EditorModeSwitch } from "@myoxus/core/editor/virgultum/mode-switch";
import { type Doc, DocsService } from "@myoxus/core/modules/doc";
import { type Editor, EditorsService } from "@myoxus/core/modules/editor";
import { PeekViewManagerModal } from "@myoxus/core/modules/peek-view";
import { FetchService, ServerService } from "@myoxus/core/modules/server";
import {
  type Workspace,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ArrowRightBigIcon } from "@myoxus/icons/react";
import { FrameworkScope, useLiveData, useService } from "@myoxus/infra";
import type { WorkerInitOptions } from "@myoxus/storage/worker/client";
import * as UI from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ErrorBoundary } from "react-error-boundary";
import { useSearchParams } from "react-router";

import { SharePageBrandingFooter } from "./share-page-branding-footer";

export interface PublicShareViewProps {
  workspaceId: string;
  docId: string;
  requestedMode?: DocMode;
  selection?: {
    blockIds?: string[];
    elementIds?: string[];
    refreshKey?: string;
  };
  templateImport?: Omit<PublicTemplateImportSpec, "mode">;
}

type SharedSessionState =
  | { kind: "loading" }
  | { kind: "denied" }
  | {
      kind: "ready";
      workspace: Workspace;
      doc: Doc;
      editor: Editor;
      initialMode: DocMode;
    };

function resolveHeaderMode(rawHeader: string | null | undefined): DocMode {
  return rawHeader === "edgeless" ? "edgeless" : "page";
}

function SharedEditorCrashFallback({
  resetErrorBoundary,
}: {
  resetErrorBoundary: () => void;
}) {
  const copy = useI18n();
  return (
    <UI.ExceptionBoundaryFrame scope="page">
      <UI.ExceptionBoundarySurface>
        <UI.Alert
          color="myoxusError"
          title={copy["com.myoxus.common.operation-failed"]()}
        >
          <UI.ExceptionBoundaryActions>
            <UI.Button onClick={resetErrorBoundary} variant="primary">
              {copy["Retry"]()}
            </UI.Button>
          </UI.ExceptionBoundaryActions>
        </UI.Alert>
      </UI.ExceptionBoundarySurface>
    </UI.ExceptionBoundaryFrame>
  );
}

function PublicShareBottomBanner() {
  const copy = useI18n();
  return (
    <UI.PublicShareFooterRoot>
      <UI.PublicShareFooterPanel>
        <UI.PublicShareFooterDescription>
          {copy["com.myoxus.share-page.footer.description"]()}
        </UI.PublicShareFooterDescription>
        <UI.PublicShareFooterLink
          href={BUILD_CONFIG.websiteUrl}
          rel="noreferrer"
          target="_blank"
        >
          {copy["com.myoxus.share-page.footer.get-started"]()}
          <ArrowRightBigIcon />
        </UI.PublicShareFooterLink>
      </UI.PublicShareFooterPanel>
    </UI.PublicShareFooterRoot>
  );
}

/** Read-only public document viewer with privacy-safe error collapse and scoped error boundaries. */
export function PublicShareView({
  docId,
  requestedMode,
  selection,
  templateImport,
  workspaceId,
}: PublicShareViewProps) {
  const httpFetch = useService(FetchService);
  const serverRecord = useService(ServerService).server;
  const workspacesService = useService(WorkspacesService);

  const [session, setSession] = useState<SharedSessionState>({
    kind: "loading",
  });
  const [mountedEditor, setMountedEditor] =
    useState<MyoxusEditorContainer | null>(null);
  const viewportScrollRef = useRef<HTMLDivElement | null>(null);

  const normalizedSelector = useMemo(
    () =>
      selection?.blockIds?.length || selection?.elementIds?.length
        ? selection
        : undefined,
    [selection],
  );

  useEffect(() => {
    let cancelled = false;
    let disposeWorkspace: (() => void) | null = null;
    let releaseDocument: (() => void) | null = null;
    const controller = new AbortController();

    setSession({ kind: "loading" });
    setMountedEditor(null);

    const bootstrapSharedSession = async () => {
      try {
        // Verify public access and read canonical publish-mode header before
        // opening the read-only storage session. Any missing/unauthorized/unshared
        // document collapses into a single privacy-safe denied state.
        const probe = await httpFetch.fetch(
          `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}`,
          { method: "GET", signal: controller.signal },
        );
        if (cancelled) return;
        if (!probe.ok) {
          setSession({ kind: "denied" });
          return;
        }

        const effectiveMode =
          requestedMode ?? resolveHeaderMode(probe.headers.get("publish-mode"));

        const workerInit: WorkerInitOptions = {
          local: {
            blob: {
              name: "CloudBlobStorage",
              opts: {
                id: workspaceId,
                serverBaseUrl: serverRecord.baseUrl,
                serverId: serverRecord.id,
              },
            },
            doc: {
              name: "StaticCloudDocStorage",
              opts: {
                id: workspaceId,
                readonlyMode: true,
                serverBaseUrl: serverRecord.baseUrl,
                serverId: serverRecord.id,
              },
            },
          },
          remotes: {},
        };

        const opened = workspacesService.open(
          {
            isSharedMode: true,
            metadata: { flavour: serverRecord.id, id: workspaceId },
          },
          workerInit,
        );
        disposeWorkspace = opened.dispose;

        await opened.workspace.engine.doc.waitForDocReady(
          opened.workspace.id,
          controller.signal,
        );
        if (cancelled) {
          opened.dispose();
          disposeWorkspace = null;
          return;
        }

        const docsService = opened.workspace.scope.get(DocsService);
        const docHandle = docsService.open(docId);
        if (!docHandle) {
          opened.dispose();
          disposeWorkspace = null;
          if (!cancelled) setSession({ kind: "denied" });
          return;
        }
        releaseDocument = docHandle.release;
        await docHandle.doc.waitForSyncReady(controller.signal);
        if (cancelled) {
          docHandle.release();
          releaseDocument = null;
          opened.dispose();
          disposeWorkspace = null;
          return;
        }

        const editor = opened.workspace.scope
          .get(EditorsService)
          .createEditor();
        editor.setMode(effectiveMode);
        if (normalizedSelector) {
          editor.setSelector(normalizedSelector);
        }

        setSession({
          doc: docHandle.doc,
          editor,
          initialMode: effectiveMode,
          kind: "ready",
          workspace: opened.workspace,
        });
      } catch {
        if (!cancelled) {
          setSession({ kind: "denied" });
        }
      }
    };

    void bootstrapSharedSession();

    return () => {
      cancelled = true;
      controller.abort();
      releaseDocument?.();
      disposeWorkspace?.();
    };
  }, [
    docId,
    httpFetch,
    normalizedSelector,
    requestedMode,
    serverRecord.baseUrl,
    serverRecord.id,
    workspaceId,
    workspacesService,
  ]);

  const activeEditor = session.kind === "ready" ? session.editor : null;
  const observedMode = useLiveData(activeEditor?.mode$);

  const bindMountedEditor = useCallback(
    (container: MyoxusEditorContainer) => {
      setMountedEditor(container);
      if (!activeEditor || !viewportScrollRef.current) return () => {};
      return activeEditor.bindEditorContainer(
        container,
        null,
        viewportScrollRef.current,
      );
    },
    [activeEditor],
  );

  if (session.kind === "denied") {
    return <PageNotFound noPermission />;
  }

  if (session.kind === "loading") {
    return (
      <UI.PublicSharePageRoot>
        <UI.PublicSharePageMain>
          <UI.Loading />
        </UI.PublicSharePageMain>
      </UI.PublicSharePageRoot>
    );
  }

  const resolvedMode = observedMode ?? session.initialMode;
  const headerTemplateSpec: PublicTemplateImportSpec | undefined =
    templateImport ? { ...templateImport, mode: resolvedMode } : undefined;

  return (
    <FrameworkScope scope={session.workspace.scope}>
      <FrameworkScope scope={session.doc.scope}>
        <FrameworkScope scope={session.editor.scope}>
          <UI.PublicSharePageRoot>
            <UI.PublicSharePageMain>
              <UI.PublicShareHeaderBar>
                <EditorModeSwitch />
                <VirgultumHeaderTitle />
                <UI.PublicShareHeaderSpacer />
                <ShareHeaderActions
                  mode={resolvedMode}
                  templateImport={headerTemplateSpec}
                />
              </UI.PublicShareHeaderBar>
              <UI.Scrollable.Root>
                <UI.PublicShareEditorViewport ref={viewportScrollRef}>
                  <ErrorBoundary
                    fallbackRender={({ resetErrorBoundary }) => (
                      <SharedEditorCrashFallback
                        resetErrorBoundary={resetErrorBoundary}
                      />
                    )}
                  >
                    <PageDetailEditor onLoad={bindMountedEditor} readonly />
                  </ErrorBoundary>
                  {resolvedMode === "page" && !BUILD_CONFIG.isElectron ? (
                    <PublicShareBottomBanner />
                  ) : null}
                </UI.PublicShareEditorViewport>
                <UI.Scrollable.Scrollbar />
              </UI.Scrollable.Root>
            </UI.PublicSharePageMain>
            <EditorOutlineViewer
              doc={session.doc.virgultumDoc}
              editor={mountedEditor?.host ?? null}
              show={resolvedMode === "page"}
            />
            {!BUILD_CONFIG.isElectron ? <SharePageBrandingFooter /> : null}
            <PeekViewManagerModal />
          </UI.PublicSharePageRoot>
        </FrameworkScope>
      </FrameworkScope>
    </FrameworkScope>
  );
}

/** Route entry for public shared workspace documents with URL query parsing and root error boundary. */
export function SharePage({
  docId,
  workspaceId,
}: {
  workspaceId: string;
  docId: string;
}) {
  const [queryParams] = useSearchParams();
  const modeParam = queryParams.get("mode");
  const requestedMode: DocMode | undefined =
    modeParam === "page" || modeParam === "edgeless" ? modeParam : undefined;
  const blockIds = queryParams.getAll("blockIds").filter(Boolean);
  const elementIds = queryParams.getAll("elementIds").filter(Boolean);
  const refreshKey = queryParams.get("refreshKey") ?? undefined;
  const templateEnabled = queryParams.get("isTemplate") === "true";
  const templateLabel = queryParams.get("templateName") ?? undefined;
  const templateSnapshot = queryParams.get("snapshotUrl") ?? undefined;

  const selection = useMemo(
    () =>
      blockIds.length || elementIds.length
        ? {
            blockIds: blockIds.length ? blockIds : undefined,
            elementIds: elementIds.length ? elementIds : undefined,
            refreshKey,
          }
        : undefined,
    [blockIds, elementIds, refreshKey],
  );

  const templateImport = useMemo(
    () =>
      templateEnabled && templateLabel && templateSnapshot
        ? { name: templateLabel, snapshotUrl: templateSnapshot }
        : undefined,
    [templateEnabled, templateLabel, templateSnapshot],
  );

  return (
    <AppContainer>
      <MyoxusErrorBoundary height="100vh">
        <PublicShareView
          docId={docId}
          requestedMode={requestedMode}
          selection={selection}
          templateImport={templateImport}
          workspaceId={workspaceId}
        />
      </MyoxusErrorBoundary>
    </AppContainer>
  );
}
