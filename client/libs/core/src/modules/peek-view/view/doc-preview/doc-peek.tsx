// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { NavigateContext } from "@myoxus/core/components/hooks/use-navigate-helper";
import { MyoxusErrorBoundary } from "@myoxus/core/components/myoxus/myoxus-error-boundary";
import { PageDetailEditor } from "@myoxus/core/components/page-detail-editor";
import { PageNotFound } from "@myoxus/core/desktop/pages/404";
import { AIProvider } from "@myoxus/core/editor/ai/engine/runtime";
import type { AIChatParams } from "@myoxus/core/editor/ai/engine/types";
import { EditorOutlineViewer } from "@myoxus/core/editor/outline-viewer/editor-outline-viewer";
import type { MyoxusEditorContainer } from "@myoxus/core/editor/virgultum/doc-editor";
import { TextDocPrintViewer } from "@myoxus/core/editor/virgultum/text-doc/print-viewer";
import { DocsService } from "@myoxus/core/modules/doc";
import { DebugLogger } from "@myoxus/debug";
import { FrameworkScope, useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Box,
  DetailPageEditorViewport,
  PageDetailLoading,
  Scrollable,
  SettingsNotice,
  Stack,
} from "@myoxus/ui-facade";
import { useI18n } from "@myoxus/i18n";
import { SidebarExtensionIdentifier } from "@virgultum/core/services";
import { DisposableGroup } from "@virgultum/editor/global/disposable";
import { Bound } from "@virgultum/editor/global/gfx";
import { RefNodeSlotsProvider } from "@virgultum/editor/inlines/reference";
import type { DocMode } from "@virgultum/editor/model";
import { GfxControllerIdentifier } from "@virgultum/editor/std/gfx";
import { nanoid } from "nanoid";
import { useCallback, useContext, useEffect, useMemo, useState } from "react";
import type { Subscription } from "rxjs";

import type { EditorSelector } from "../../../editor";
import { toDocSearchParams } from "../../../navigation";
import { type DocPermissionActions, GuardService } from "../../../permissions";
import { WorkbenchService } from "../../../workbench";
import { WorkspaceService, WorkspacesService } from "../../../workspace";
import type { DocPeekRef, PeekViewViewportBound } from "../../contracts";
import { type PeekViewEntity, PeekViewService } from "../../service";
import { useEditor } from "../editor-loader";
import { DocReadingPreview } from "./doc-reading-preview";

const logger = new DebugLogger("doc-peek-view");

function fitViewport(
  editor: MyoxusEditorContainer,
  xywh?: PeekViewViewportBound,
) {
  try {
    if (!editor.host) {
      throw new Error("editor host is not ready");
    }

    const gfx = editor.host.std.get(GfxControllerIdentifier);
    const viewport = gfx.viewport;
    viewport.onResize();

    if (xywh) {
      viewport.setViewportByBound(
        Bound.deserialize(xywh),
        [60, 20, 20, 20],
        false,
      );
    } else {
      gfx.fitToScreen({ smooth: false });
    }
  } catch (error) {
    logger.warn("failed to fitViewport", error);
  }
}

function useDocPermission(
  action: DocPermissionActions,
  docId: string,
): boolean | undefined {
  const guard = useServiceOptional(GuardService);

  useEffect(() => {
    if (!guard || !docId) return;
    guard.revalidateCan(action, docId);
  }, [action, docId, guard]);

  const permission$ = useMemo(
    () => (docId ? guard?.can$(action, docId) : undefined),
    [action, docId, guard],
  );
  return useLiveData(permission$);
}

export interface DocPeekPreviewProps {
  readonly docRef: DocPeekRef;
  readonly mode?: DocMode;
  readonly blockIds?: string[];
  readonly elementIds?: string[];
  readonly xywh?: PeekViewViewportBound;
  readonly reading?: boolean;
  readonly attempt?: number;
  readonly onEditorReady?: (
    editor: MyoxusEditorContainer,
  ) => (() => void) | void;
}

function DocPeekPreviewEditor({
  doc,
  editor,
  resolvedMode,
  xywh,
  onEditorReady,
  ownerPeekView,
}: {
  readonly doc: NonNullable<ReturnType<typeof useEditor>["doc"]>;
  readonly editor: NonNullable<ReturnType<typeof useEditor>["editor"]>;
  readonly resolvedMode?: DocMode;
  readonly xywh?: PeekViewViewportBound;
  readonly onEditorReady?: (
    editor: MyoxusEditorContainer,
  ) => (() => void) | void;
  readonly ownerPeekView?: PeekViewEntity;
}) {
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const navigate = useContext(NavigateContext);
  const canUpdate = useDocPermission("Doc_Update", doc.id);
  const isInTrash = useLiveData(doc.record.trash$);
  const editorMode = useLiveData(editor.mode$);
  const [editorContainer, setEditorContainer] =
    useState<MyoxusEditorContainer | null>(null);

  const activeMode = editorMode ?? resolvedMode ?? "page";
  const isPageMode = activeMode === "page";
  // Fail closed: remain readonly until Doc_Update is explicitly granted, and
  // always lock documents that are currently in trash.
  const readonly = canUpdate !== true || Boolean(isInTrash);

  const handleLoad = useCallback(
    (container: MyoxusEditorContainer) => {
      setEditorContainer(container);
      const disposableGroup = new DisposableGroup();
      const refNodeSlots = container.std?.getOptional?.(RefNodeSlotsProvider);
      if (refNodeSlots && ownerPeekView) {
        disposableGroup.add(
          refNodeSlots.docLinkClicked.subscribe((options) => {
            if (options.host !== container.host) {
              return;
            }
            ownerPeekView
              .open({
                docRef: {
                  docId: options.pageId,
                  workspaceId:
                    options.workspaceId ?? container.std.workspace.id,
                  ...options.params,
                },
              })
              .catch(console.error);
          }),
        );
      }

      const unbind = editor.bindEditorContainer(container, null, null);

      if (activeMode === "edgeless") {
        fitViewport(container, xywh);
      }

      const disposeExternal = onEditorReady?.(container);

      return () => {
        disposeExternal?.();
        unbind?.();
        disposableGroup.dispose();
        setEditorContainer((current) =>
          current === container ? null : current,
        );
      };
    },
    [activeMode, editor, onEditorReady, ownerPeekView, xywh],
  );

  useEffect(() => {
    const subscriptions: Subscription[] = [];
    const handleChatRequest = (params: AIChatParams | null) => {
      if (!params || !workbench) {
        return;
      }
      workbench.openDoc(doc.id);
      ownerPeekView?.close();
    };
    subscriptions.push(
      AIProvider.slots.requestOpenWithChat.subscribe(handleChatRequest),
    );
    subscriptions.push(
      AIProvider.slots.requestSendWithChat.subscribe(handleChatRequest),
    );
    return () => {
      for (const subscription of subscriptions) {
        subscription.unsubscribe();
      }
    };
  }, [doc.id, ownerPeekView, workbench]);

  const openOutlineInWorkbench = useCallback(() => {
    if (navigate && doc.workspace?.id) {
      const search = toDocSearchParams({
        mode: activeMode,
        refreshKey: nanoid(),
      });
      const query = search?.size ? `?${search.toString()}` : "";
      void navigate(
        `/workspace/${encodeURIComponent(doc.workspace.id)}/${encodeURIComponent(doc.id)}${query}`,
      );
    } else if (workbench) {
      workbench.openDoc({
        docId: doc.id,
        mode: activeMode,
      });
    }

    const sidebar = editorContainer?.std?.getOptional?.(
      SidebarExtensionIdentifier,
    );
    if (sidebar) {
      sidebar.open("outline");
    } else {
      workbench?.activeView$.value?.showTool("outline");
    }
    ownerPeekView?.close("open-outline");
  }, [
    activeMode,
    doc.id,
    doc.workspace?.id,
    editorContainer,
    navigate,
    ownerPeekView,
    workbench,
  ]);

  return (
    <MyoxusErrorBoundary key={doc.id}>
      <Box
        h="100%"
        pos="relative"
        bg="var(--myoxus-background-primary-color)"
        data-testid="doc-peek-preview"
        data-doc-id={doc.id}
      >
        {isPageMode ? (
          <Scrollable.Root flex="1 1 0" h="100%" minHeight={0}>
            <Scrollable.Viewport fill scrollbars="y">
              <DetailPageEditorViewport editorMode="page" pageModeContentBox>
                <PageDetailEditor onLoad={handleLoad} readonly={readonly} />
              </DetailPageEditorViewport>
            </Scrollable.Viewport>
            <Scrollable.Scrollbar />
          </Scrollable.Root>
        ) : (
          <DetailPageEditorViewport editorMode="edgeless">
            <PageDetailEditor onLoad={handleLoad} readonly={readonly} />
          </DetailPageEditorViewport>
        )}

        {!BUILD_CONFIG.isMobileEdition && !BUILD_CONFIG.isMobileWeb ? (
          <EditorOutlineViewer
            doc={doc.virgultumDoc}
            editor={editorContainer?.host ?? null}
            show={isPageMode}
            openOutlinePanel={
              workbench || navigate ? openOutlineInWorkbench : undefined
            }
          />
        ) : null}
      </Box>
    </MyoxusErrorBoundary>
  );
}

function ScopedDocPeekPreview({
  docRef,
  mode,
  blockIds,
  elementIds,
  xywh,
  onEditorReady,
  ownerPeekView,
  canRead,
}: DocPeekPreviewProps & {
  readonly ownerPeekView?: PeekViewEntity;
  readonly canRead: boolean | undefined;
}) {
  const resolvedMode = mode ?? docRef.mode;
  const resolvedBlockIds = blockIds ?? docRef.blockIds;
  const resolvedElementIds = elementIds ?? docRef.elementIds;
  const resolvedXywh = xywh ?? docRef.xywh;

  const selector = useMemo<EditorSelector | undefined>(() => {
    if (!resolvedBlockIds?.length && !resolvedElementIds?.length) {
      return undefined;
    }
    return {
      blockIds: resolvedBlockIds,
      elementIds: resolvedElementIds,
    };
  }, [resolvedBlockIds, resolvedElementIds]);

  const { doc, editor, loading } = useEditor(
    docRef.docId,
    resolvedMode,
    selector,
    true,
  );

  if (canRead === false) {
    return <PageNotFound noPermission />;
  }

  if (!doc || !editor || canRead !== true) {
    if (!loading && (!doc || !editor)) {
      return <PageNotFound noPermission />;
    }
    return <PageDetailLoading key="current-page-is-null" />;
  }

  return (
    <FrameworkScope scope={doc.scope}>
      <FrameworkScope scope={editor.scope}>
        <DocPeekPreviewEditor
          doc={doc}
          editor={editor}
          resolvedMode={resolvedMode}
          xywh={resolvedXywh}
          onEditorReady={onEditorReady}
          ownerPeekView={ownerPeekView}
        />
      </FrameworkScope>
    </FrameworkScope>
  );
}

function TextDocPeekPreview({
  docId,
  workspaceId,
  canRead,
  isInTrash,
}: {
  readonly docId: string;
  readonly workspaceId: string;
  readonly canRead: boolean | undefined;
  readonly isInTrash: boolean;
}) {
  const t = useI18n();

  if (canRead === false) {
    return <PageNotFound noPermission />;
  }
  if (isInTrash) {
    return (
      <Stack h="100%" align="center" justify="center" p="lg">
        <SettingsNotice>
          {t["com.myoxus.common.preview-unavailable"]()}
        </SettingsNotice>
      </Stack>
    );
  }
  if (canRead !== true || !workspaceId) {
    return <PageDetailLoading key="text-doc-peek-loading" />;
  }

  return (
    <MyoxusErrorBoundary key={docId}>
      <Box
        h="100%"
        bg="var(--myoxus-background-primary-color)"
        data-testid="text-doc-peek-preview"
        data-doc-id={docId}
      >
        <TextDocPrintViewer workspaceId={workspaceId} docId={docId} compact />
      </Box>
    </MyoxusErrorBoundary>
  );
}

/**
 * Target-workspace-scoped dispatcher that resolves `confirmedEditorKind`
 * strictly BEFORE `props.reading` so `TextDocument`s always mount
 * `TextDocPrintViewer` and never fall through to `DocReadingPreview` or
 * `VirgultumEditor` (including across cross-workspace peeks), and `Workbook`s
 * never mount a Virgultum store.
 */
function ScopedDocPeekDispatcher(
  props: DocPeekPreviewProps & { readonly ownerPeekView?: PeekViewEntity },
) {
  const t = useI18n();
  const docs = useServiceOptional(DocsService);
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const canRead = useDocPermission("Doc_Read", props.docRef.docId);
  const docRecord$ = useMemo(
    () => docs?.list?.doc$?.(props.docRef.docId) ?? null,
    [docs, props.docRef.docId],
  );
  const docRecord = useLiveData(docRecord$);
  const isInTrash = Boolean(useLiveData(docRecord?.trash$));
  const hasConfirmedKindStream = Boolean(docRecord?.confirmedEditorKind$);
  const confirmedKind = useLiveData(docRecord?.confirmedEditorKind$ ?? null);
  const docsReady = useLiveData(docs?.list?.isReady$ ?? null);

  if (canRead === false) {
    return <PageNotFound noPermission />;
  }

  if (confirmedKind === "text_document") {
    return (
      <TextDocPeekPreview
        docId={props.docRef.docId}
        workspaceId={workspace?.id ?? props.docRef.workspaceId ?? ""}
        canRead={canRead}
        isInTrash={isInTrash}
      />
    );
  }

  if (confirmedKind === "workbook") {
    return (
      <Stack h="100%" align="center" justify="center" p="lg">
        <SettingsNotice>
          {t["com.myoxus.common.reading-preview-page-only"]()}
        </SettingsNotice>
      </Stack>
    );
  }

  if (hasConfirmedKindStream && confirmedKind === null) {
    return <PageDetailLoading key="peek-editor-kind-pending" />;
  }
  if (!docRecord && docsReady === false) {
    return <PageDetailLoading key="peek-docs-list-pending" />;
  }

  if (props.reading) {
    return (
      <Box h="100%" bg="var(--myoxus-background-primary-color)">
        <DocReadingPreview
          docId={props.docRef.docId}
          attempt={props.attempt ?? 0}
        />
      </Box>
    );
  }

  return <ScopedDocPeekPreview {...props} canRead={canRead} />;
}

/**
 * Interactive (or read-only) document preview used inside Database row content
 * and center-peek overlays, supporting cross-workspace opening, fail-closed
 * permissions, viewport fitting, and Outline handoff.
 */
export function DocPeekPreview(props: DocPeekPreviewProps) {
  const currentWorkspace = useServiceOptional(WorkspaceService)?.workspace;
  const ownerPeekView = useServiceOptional(PeekViewService)?.peekView;
  const workspaces = useServiceOptional(WorkspacesService);
  const targetId = props.docRef.workspaceId;
  const foreign =
    targetId !== undefined &&
    currentWorkspace !== undefined &&
    targetId !== currentWorkspace.id;

  const [openedState, setOpenedState] = useState<{
    targetId: string | undefined;
    ref: ReturnType<WorkspacesService["openByWorkspaceId"]>;
  }>({ targetId: undefined, ref: undefined });

  useEffect(() => {
    if (!foreign || !workspaces || !targetId) {
      setOpenedState({ targetId: undefined, ref: undefined });
      return;
    }
    const reference = workspaces.openByWorkspaceId(targetId);
    setOpenedState({ targetId, ref: reference });
    return () => reference?.dispose();
  }, [foreign, targetId, workspaces]);

  const preview = (
    <ScopedDocPeekDispatcher {...props} ownerPeekView={ownerPeekView} />
  );

  if (!foreign) {
    return preview;
  }
  if (openedState.targetId !== targetId) {
    return null;
  }
  if (!openedState.ref || openedState.ref.workspace.id !== targetId) {
    return <PageNotFound noPermission />;
  }

  return (
    <FrameworkScope scope={openedState.ref.workspace.scope}>
      {preview}
    </FrameworkScope>
  );
}

export const DocPeekView = DocPeekPreview;
