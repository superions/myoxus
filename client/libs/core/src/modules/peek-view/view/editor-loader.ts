// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useLiveData, useService } from "@myoxus/infra";
import type { DocMode } from "@virgultum/editor/model";
import { useEffect, useRef, useState } from "react";

import { type Doc, DocsService, primaryModeToEditorMode } from "../../doc";
import { type Editor, type EditorSelector, EditorsService } from "../../editor";
import { WorkspaceService } from "../../workspace";

export interface LoadedPeekEditor {
  readonly doc: Doc | null;
  readonly editor: Editor | null;
  readonly loading: boolean;
}

/**
 * Loads a workspace document and creates a scoped Editor instance for peek
 * surfaces, reacting when server-created metadata arrives after mount and
 * releasing resources cleanly when the target changes or unmounts.
 */
export function useEditor(
  docId: string,
  mode?: DocMode,
  selector?: EditorSelector,
  autoLoad = true,
): LoadedPeekEditor {
  const docsService = useService(DocsService);
  const workspaceService = useService(WorkspaceService);
  const record = useLiveData(docsService.list.doc$(docId));
  const listReady = useLiveData(docsService.list.isReady$);

  const [state, setState] = useState<{
    readonly doc: Doc | null;
    readonly editor: Editor | null;
  }>({ doc: null, editor: null });

  const selectorKey = selector ? JSON.stringify(selector) : "";
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const selectorRef = useRef(selector);
  selectorRef.current = selector;

  useEffect(() => {
    if (!autoLoad || !docId || !record) {
      setState({ doc: null, editor: null });
      return;
    }

    let cancelled = false;
    let releaseDoc: (() => void) | null = null;
    let releasePriority: (() => void) | null = null;
    let createdEditor: Editor | null = null;

    const cleanup = () => {
      createdEditor?.dispose();
      createdEditor = null;
      releasePriority?.();
      releasePriority = null;
      releaseDoc?.();
      releaseDoc = null;
    };

    const bindLoadedDoc = (opened: { doc: Doc; release: () => void }) => {
      releaseDoc = opened.release;
      const engineDoc = workspaceService.workspace.engine?.doc;
      if (engineDoc && typeof engineDoc.addPriority === "function") {
        releasePriority = engineDoc.addPriority(docId, 10);
      }

      const editorsService = opened.doc.scope.get(EditorsService);
      const nextEditor = editorsService.createEditor();
      createdEditor = nextEditor;
      const targetMode = primaryModeToEditorMode(
        modeRef.current ?? opened.doc.primaryMode$.value,
      );
      nextEditor.setMode(targetMode);
      if (selectorRef.current) {
        nextEditor.setSelector(selectorRef.current);
      }

      setState({ doc: opened.doc, editor: nextEditor });
    };

    const attach = () => {
      if (cancelled) return;
      const opened = docsService.open(docId);
      if (!opened) {
        setState({ doc: null, editor: null });
        return;
      }
      bindLoadedDoc(opened);
    };

    let idleHandle: number | null = null;
    const loaded =
      typeof docsService.loaded === "function"
        ? docsService.loaded(docId)
        : null;
    if (loaded) {
      bindLoadedDoc(loaded);
    } else if (typeof requestIdleCallback === "function") {
      idleHandle = requestIdleCallback(() => attach(), { timeout: 1000 });
    } else {
      attach();
    }

    return () => {
      cancelled = true;
      if (idleHandle !== null && typeof cancelIdleCallback === "function") {
        cancelIdleCallback(idleHandle);
      }
      cleanup();
      setState({ doc: null, editor: null });
    };
  }, [autoLoad, docId, docsService, record, workspaceService]);

  useEffect(() => {
    if (state.editor && mode) {
      state.editor.setMode(mode);
    }
  }, [mode, state.editor]);

  useEffect(() => {
    if (state.editor) {
      state.editor.setSelector(selector);
    }
  }, [selector, selectorKey, state.editor]);

  return {
    doc: state.doc,
    editor: state.editor,
    loading: Boolean(autoLoad && (!listReady || (record && !state.doc))),
  };
}
