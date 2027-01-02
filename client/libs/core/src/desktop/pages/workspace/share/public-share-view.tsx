// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type PublicTemplateImportSpec,
  ShareHeaderActions,
} from "@myoxus/core/components/cloud/share-header-actions";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import { useActiveVirgultumEditor } from "@myoxus/core/components/hooks/use-virgultum-editor";
import { MyoxusErrorBoundary } from "@myoxus/core/components/myoxus/myoxus-error-boundary";
import { PageDetailEditor } from "@myoxus/core/components/page-detail-editor";
import { AppContainer } from "@myoxus/core/desktop/components/app-container";
import { PageNotFound } from "@myoxus/core/desktop/pages/404";
import { EditorOutlineViewer } from "@myoxus/core/editor/outline-viewer/editor-outline-viewer";
import type { MyoxusEditorContainer } from "@myoxus/core/editor/virgultum/doc-editor";
import { VirgultumHeaderTitle } from "@myoxus/core/editor/virgultum/doc-header/title";
import { EditorModeSwitch } from "@myoxus/core/editor/virgultum/mode-switch";
import { TextDocPrintViewer } from "@myoxus/core/editor/virgultum/text-doc/print-viewer";
import { type Doc, DocsService } from "@myoxus/core/modules/doc";
import { type Editor, EditorsService } from "@myoxus/core/modules/editor";
import { PeekViewManagerModal } from "@myoxus/core/modules/peek-view";
import {
  AuthService,
  FetchService,
  ServerService,
} from "@myoxus/core/modules/server";
import {
  createPublicTextDocPreviewTransport,
  TextDocPreviewError,
  type TextDocPreviewMeta,
  type TextDocPreviewTransport,
} from "@myoxus/core/modules/text-doc/preview-transport";
import {
  ViewIcon,
  ViewTitle,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import {
  type Workspace,
  WorkspacesService,
} from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { ArrowRightBigIcon, FileTextIcon } from "@myoxus/icons/react";
import {
  FrameworkScope,
  useLiveData,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import type { WorkerInitOptions } from "@myoxus/storage/worker/client";
import * as UI from "@myoxus/ui-facade";
import { RefNodeSlotsProvider } from "@virgultum/editor/inlines/reference";
import { DisposableGroup } from "@virgultum/editor/global/disposable";
import { type DocMode, DocModes } from "@virgultum/editor/model";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ErrorBoundary } from "react-error-boundary";
import { useLocation } from "react-router";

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
  isTemplate?: boolean;
  templateImport?: Omit<PublicTemplateImportSpec, "mode">;
}

type SharedSessionState =
  | { kind: "loading" }
  | { kind: "denied" }
  | {
      kind: "text_doc";
      transport: TextDocPreviewTransport;
      initialTitle: string;
    }
  | {
      kind: "ready";
      workspace: Workspace;
      doc: Doc;
      editor: Editor;
      initialMode: DocMode;
    };

type PrimedTextMetaResult =
  | { readonly kind: "meta"; readonly meta: TextDocPreviewMeta }
  | { readonly kind: "error"; readonly error: TextDocPreviewError };

/**
 * Reuses the already-settled `text-meta` probe result (success or transient
 * 429/504 failure) on the viewer's initial mount while surviving React
 * `<StrictMode>` double-mount / aborted signals and allowing subsequent user
 * retries to hit the live `/public/{ws}/{doc}/text-meta` endpoint.
 */
function createPrimedPublicTextDocTransport(
  base: TextDocPreviewTransport,
  initialResult: PrimedTextMetaResult,
): TextDocPreviewTransport {
  let cached: PrimedTextMetaResult | null = initialResult;
  return {
    isPublic: true,
    async fetchMeta(options) {
      if (options.signal?.aborted) {
        throw (
          options.signal.reason ?? new DOMException("Aborted", "AbortError")
        );
      }
      if (cached) {
        const hit = cached;
        await Promise.resolve();
        if (options.signal?.aborted) {
          throw (
            options.signal.reason ?? new DOMException("Aborted", "AbortError")
          );
        }
        if (cached === hit) {
          cached = null;
        }
        if (hit.kind === "error") {
          throw hit.error;
        }
        return hit.meta;
      }
      return base.fetchMeta(options);
    },
    fetchPagePng: (options) => base.fetchPagePng(options),
    downloadPdf: (options) => base.downloadPdf(options),
  };
}

function PublicTextDocBrandingFooter() {
  const t = useI18n();
  const authService = useServiceOptional(AuthService);
  const loginStatus = useLiveData(authService?.session.status$ ?? null);
  if (loginStatus === "authenticated") {
    return null;
  }
  return (
    <UI.PublicShareFloatingBrandLink
      href={BUILD_CONFIG.websiteUrl}
      target="_blank"
      rel="noreferrer"
    >
      <UI.PublicShareFloatingBrandText>
        {t["com.myoxus.share-page.footer.built-with"]()}
      </UI.PublicShareFloatingBrandText>
      <UI.PublicShareFloatingBrandIcon>
        <UI.BrandAssetImage
          slot="productMark"
          alt="Myoxus Product Mark"
          style={{
            display: "block",
            height: "100%",
            objectFit: "contain",
            width: "100%",
          }}
        />
      </UI.PublicShareFloatingBrandIcon>
    </UI.PublicShareFloatingBrandLink>
  );
}

function resolveHeaderMode(rawHeader: string | null | undefined): DocMode {
  return rawHeader === "edgeless" ? "edgeless" : "page";
}

function splitIdParams(params: URLSearchParams, key: string): string[] {
  return params
    .getAll(key)
    .flatMap((entry) => entry.split(","))
    .map((entry) => entry.trim())
    .filter(Boolean);
}

function useSyncWorkbenchBasename(workspace: Workspace | null) {
  const location = useLocation();
  const basename = location.pathname.match(/\/workspace\/[^/]+/g)?.[0] ?? "/";

  useEffect(() => {
    if (!workspace) return;
    workspace.scope.get(WorkbenchService).workbench.updateBasename(basename);
  }, [basename, workspace]);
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
  isTemplate,
  requestedMode,
  selection,
  templateImport,
  workspaceId,
}: PublicShareViewProps) {
  const copy = useI18n();
  const httpFetch = useService(FetchService);
  const serverRecord = useService(ServerService).server;
  const workspacesService = useService(WorkspacesService);
  const { jumpToPageBlock, openPage } = useNavigateHelper();

  const [session, setSession] = useState<SharedSessionState>({
    kind: "loading",
  });
  const [textDocTitle, setTextDocTitle] = useState("");
  const [mountedEditor, setActiveEditor] = useActiveVirgultumEditor();
  const viewportScrollRef = useRef<HTMLDivElement | null>(null);

  const activeWorkspace = session.kind === "ready" ? session.workspace : null;
  const activeDoc = session.kind === "ready" ? session.doc : null;
  const activeEditor = session.kind === "ready" ? session.editor : null;
  useSyncWorkbenchBasename(activeWorkspace);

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
    setTextDocTitle("");
    setActiveEditor(null);

    const bootstrapSharedSession = async () => {
      try {
        // Probe with HEAD and throwOnHttpError=false so we resolve editor-kind
        // and publish-mode before downloading any Yjs snapshot.
        const probe = await httpFetch.fetch(
          `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}`,
          {
            method: "HEAD",
            signal: controller.signal,
            throwOnHttpError: false,
          },
        );
        if (cancelled) return;

        const rawEditorKind = probe.ok
          ? probe.headers.get("editor-kind")?.trim().toLowerCase()
          : null;
        const shouldProbePublicTextDoc =
          rawEditorKind === "text_document" ||
          probe.status === 401 ||
          probe.status === 403;

        if (shouldProbePublicTextDoc) {
          const publicTransport = createPublicTextDocPreviewTransport(
            workspaceId,
            docId,
            { fetchImpl: httpFetch.fetch.bind(httpFetch) },
          );
          try {
            const initialMeta = await publicTransport.fetchMeta({
              markupMode: "no_markup",
              showComments: false,
              signal: controller.signal,
            });
            if (cancelled) return;
            setTextDocTitle(initialMeta.title);
            setSession({
              kind: "text_doc",
              transport: createPrimedPublicTextDocTransport(publicTransport, {
                kind: "meta",
                meta: initialMeta,
              }),
              initialTitle: initialMeta.title,
            });
            return;
          } catch (error) {
            if (cancelled || controller.signal.aborted) return;
            // 429/504 on `/public/{ws}/{doc}/text-meta` occurs strictly after
            // `authorize_public_text_doc` succeeded; prime the transient error
            // so the viewer immediately shows its busy/Retry state without a
            // duplicate back-to-back request.
            if (
              error instanceof TextDocPreviewError &&
              (error.status === 429 || error.status === 504)
            ) {
              setSession({
                kind: "text_doc",
                transport: createPrimedPublicTextDocTransport(publicTransport, {
                  kind: "error",
                  error,
                }),
                initialTitle: "",
              });
              return;
            }
            // Never fall through to StaticCloudDocStorage for a TextDocument or
            // an unauthorized HEAD probe.
            setSession({ kind: "denied" });
            return;
          }
        }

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

        await opened.workspace.engine.doc.waitForDocLoaded(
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

        // Hydrate and lock the Virgultum store read-only before awaiting sync
        // or creating the editor so no mutable transactions can occur.
        docHandle.doc.virgultumDoc.load();
        docHandle.doc.virgultumDoc.readonly = true;

        await opened.workspace.engine.doc.waitForDocLoaded(
          docId,
          controller.signal,
        );
        if (cancelled) {
          docHandle.release();
          releaseDocument = null;
          opened.dispose();
          disposeWorkspace = null;
          return;
        }

        if (!docHandle.doc.virgultumDoc.root) {
          docHandle.release();
          releaseDocument = null;
          opened.dispose();
          disposeWorkspace = null;
          setSession({ kind: "denied" });
          return;
        }

        // EditorsService lives on DocScope, not WorkspaceScope.
        const editor = docHandle.doc.scope.get(EditorsService).createEditor();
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
        releaseDocument?.();
        releaseDocument = null;
        disposeWorkspace?.();
        disposeWorkspace = null;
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
    setActiveEditor,
    workspaceId,
    workspacesService,
  ]);

  const observedMode = useLiveData(activeEditor?.mode$);
  const pageTitle = useLiveData(activeDoc?.title$);

  const bindMountedEditor = useCallback(
    (container: MyoxusEditorContainer) => {
      setActiveEditor(container);
      if (!activeEditor) return () => {};

      const unbind = activeEditor.bindEditorContainer(
        container,
        null,
        viewportScrollRef.current,
      );
      const disposables = new DisposableGroup();
      const refNodeSlots =
        container.host?.std.getOptional(RefNodeSlotsProvider);
      if (refNodeSlots) {
        disposables.add(
          refNodeSlots.docLinkClicked.subscribe(
            ({ pageId, params, workspaceId: targetWorkspaceId }) => {
              const targetSpace = targetWorkspaceId ?? workspaceId;
              if (params) {
                jumpToPageBlock(
                  targetSpace,
                  pageId,
                  params.mode,
                  params.blockIds,
                  params.elementIds,
                );
                return;
              }
              if (activeEditor.doc.id === pageId) return;
              openPage(targetSpace, pageId);
            },
          ),
        );
      }

      return () => {
        disposables.dispose();
        unbind();
      };
    },
    [activeEditor, jumpToPageBlock, openPage, setActiveEditor, workspaceId],
  );

  const handleTextDocMetaLoaded = useCallback((meta: TextDocPreviewMeta) => {
    setTextDocTitle(meta.title);
  }, []);

  useEffect(() => {
    if (session.kind !== "text_doc" || typeof document === "undefined") return;
    const prevTitle = document.title;
    const nextTitle =
      textDocTitle.trim() || session.initialTitle.trim() || copy["unnamed"]();
    document.title = nextTitle;
    return () => {
      document.title = prevTitle;
    };
  }, [copy, session, textDocTitle]);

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

  if (session.kind === "text_doc") {
    const resolvedTitle =
      textDocTitle.trim() || session.initialTitle.trim() || copy["unnamed"]();
    return (
      <UI.PublicSharePageRoot>
        <UI.PublicSharePageMain>
          <UI.PublicShareHeaderBar>
            <UI.Group align="center" gap="xs" wrap="nowrap" miw={0}>
              <FileTextIcon aria-hidden="true" style={{ flexShrink: 0 }} />
              <UI.MyoxusText
                typographySlot="card-title"
                truncate="end"
                data-testid="public-text-doc-title"
              >
                {resolvedTitle}
              </UI.MyoxusText>
            </UI.Group>
            <UI.PublicShareHeaderSpacer />
          </UI.PublicShareHeaderBar>
          <ErrorBoundary
            fallbackRender={({ resetErrorBoundary }) => (
              <SharedEditorCrashFallback
                resetErrorBoundary={resetErrorBoundary}
              />
            )}
          >
            <TextDocPrintViewer
              workspaceId={workspaceId}
              docId={docId}
              publicTransport={session.transport}
              onMetaLoaded={handleTextDocMetaLoaded}
            />
          </ErrorBoundary>
          {!BUILD_CONFIG.isElectron ? <PublicTextDocBrandingFooter /> : null}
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
          <ViewIcon icon={resolvedMode === "page" ? "doc" : "edgeless"} />
          <ViewTitle title={pageTitle ?? copy["unnamed"]()} />
          <UI.PublicSharePageRoot>
            {/* PublicSharePageMain establishes the position:relative containing block
                for both EditorOutlineViewer and SharePageBrandingFooter. */}
            <UI.PublicSharePageMain>
              <UI.PublicShareHeaderBar>
                <EditorModeSwitch />
                <VirgultumHeaderTitle />
                <UI.PublicShareHeaderSpacer />
                <ShareHeaderActions
                  isTemplate={isTemplate}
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
              <EditorOutlineViewer
                doc={session.doc.virgultumDoc}
                editor={mountedEditor?.host ?? null}
                show={resolvedMode === "page"}
              />
              {!BUILD_CONFIG.isElectron ? <SharePageBrandingFooter /> : null}
            </UI.PublicSharePageMain>
          </UI.PublicSharePageRoot>
          <PeekViewManagerModal />
        </FrameworkScope>
      </FrameworkScope>
    </FrameworkScope>
  );
}

/** Route entry for public shared workspace documents with memoized URL query parsing. */
export function SharePage({
  docId,
  workspaceId,
}: {
  workspaceId: string;
  docId: string;
}) {
  const { search } = useLocation();

  const parsedQuery = useMemo(() => {
    const params = new URLSearchParams(search);
    const modeParam = params.get("mode");
    const requestedMode: DocMode | undefined =
      modeParam && DocModes.includes(modeParam as DocMode)
        ? (modeParam as DocMode)
        : undefined;
    const blockIds = splitIdParams(params, "blockIds");
    const elementIds = splitIdParams(params, "elementIds");
    const refreshKey = params.get("refreshKey") ?? undefined;
    const isTemplate =
      params.has("isTemplate") && params.get("isTemplate") !== "false";
    const templateLabel = params.get("templateName") ?? "";
    const templateSnapshot = params.get("snapshotUrl") ?? "";

    const selection =
      blockIds.length || elementIds.length
        ? {
            blockIds: blockIds.length ? blockIds : undefined,
            elementIds: elementIds.length ? elementIds : undefined,
            refreshKey,
          }
        : undefined;

    const templateImport = isTemplate
      ? { name: templateLabel, snapshotUrl: templateSnapshot }
      : undefined;

    return { isTemplate, requestedMode, selection, templateImport };
  }, [search]);

  return (
    <AppContainer>
      <MyoxusErrorBoundary height="100vh">
        <PublicShareView
          key={`${workspaceId}:${docId}`}
          docId={docId}
          isTemplate={parsedQuery.isTemplate}
          requestedMode={parsedQuery.requestedMode}
          selection={parsedQuery.selection}
          templateImport={parsedQuery.templateImport}
          workspaceId={workspaceId}
        />
      </MyoxusErrorBoundary>
    </AppContainer>
  );
}
