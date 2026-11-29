// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { MyoxusErrorBoundary } from "@myoxus/core/components/myoxus/myoxus-error-boundary";
import { PageDetailEditor } from "@myoxus/core/components/page-detail-editor";
import { EditorOutlineViewer } from "@myoxus/core/editor/outline-viewer/editor-outline-viewer";
import type { MyoxusEditorContainer } from "@myoxus/core/editor/virgultum/doc-editor";
import { FrameworkScope, useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Box,
  DetailPageEditorViewport,
  Loading,
  Scrollable,
} from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import { useCallback, useMemo, useState } from "react";

import type { EditorSelector } from "../../../editor";
import { GuardService } from "../../../permissions";
import { WorkbenchService } from "../../../workbench";
import type { DocPeekRef } from "../../contracts";
import { PeekViewService } from "../../service";
import { useEditor } from "../editor-loader";

export interface DocPeekPreviewProps {
  readonly docRef: DocPeekRef;
  readonly mode?: DocMode;
  readonly blockIds?: string[];
  readonly elementIds?: string[];
  readonly onEditorReady?: (editor: MyoxusEditorContainer) => void;
}

/**
 * Interactive document preview used inside Database row content and center-peek
 * overlays. Preserves `EditorOutlineViewer` parity in page mode.
 */
export function DocPeekPreview({
  docRef,
  mode,
  blockIds,
  elementIds,
  onEditorReady,
}: DocPeekPreviewProps) {
  const resolvedMode = mode ?? docRef.mode;
  const resolvedBlockIds = blockIds ?? docRef.blockIds;
  const resolvedElementIds = elementIds ?? docRef.elementIds;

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
  const guard = useServiceOptional(GuardService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const peekView = useServiceOptional(PeekViewService)?.peekView;
  const permission$ = useMemo(
    () => guard?.can$("Doc_Update", docRef.docId),
    [docRef.docId, guard],
  );
  const canUpdate = useLiveData(permission$);
  const editorMode = useLiveData(editor?.mode$);
  const [editorContainer, setEditorContainer] =
    useState<MyoxusEditorContainer | null>(null);

  const handleLoad = useCallback(
    (container: MyoxusEditorContainer) => {
      setEditorContainer(container);
      editor?.bindEditorContainer(container, null, null);
      onEditorReady?.(container);
      return () => {
        setEditorContainer((current) =>
          current === container ? null : current,
        );
      };
    },
    [editor, onEditorReady],
  );

  const openOutlineInWorkbench = useCallback(() => {
    if (!workbench) return;
    workbench.openDoc({
      docId: docRef.docId,
      mode: editorMode ?? resolvedMode,
    });
    peekView?.close("open-outline");
  }, [docRef.docId, editorMode, peekView, resolvedMode, workbench]);

  if (loading || !doc || !editor) {
    return (
      <Box p="xl">
        <Loading />
      </Box>
    );
  }

  const isPageMode = (editorMode ?? resolvedMode ?? "page") === "page";

  return (
    <FrameworkScope scope={doc.scope}>
      <FrameworkScope scope={editor.scope}>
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
                  <DetailPageEditorViewport
                    editorMode="page"
                    pageModeContentBox
                  >
                    <PageDetailEditor
                      onLoad={handleLoad}
                      readonly={canUpdate === false}
                    />
                  </DetailPageEditorViewport>
                </Scrollable.Viewport>
                <Scrollable.Scrollbar />
              </Scrollable.Root>
            ) : (
              <DetailPageEditorViewport editorMode="edgeless">
                <PageDetailEditor
                  onLoad={handleLoad}
                  readonly={canUpdate === false}
                />
              </DetailPageEditorViewport>
            )}

            <EditorOutlineViewer
              doc={doc.virgultumDoc}
              editor={editorContainer?.host ?? null}
              show={isPageMode}
              openOutlinePanel={workbench ? openOutlineInWorkbench : undefined}
            />
          </Box>
        </MyoxusErrorBoundary>
      </FrameworkScope>
    </FrameworkScope>
  );
}

export const DocPeekView = DocPeekPreview;
