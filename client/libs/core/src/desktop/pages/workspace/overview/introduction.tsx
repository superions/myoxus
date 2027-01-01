// SPDX-License-Identifier: AGPL-3.0-or-later

import { ErrorBoundary } from "@sentry/react";
import { useGuard } from "@myoxus/core/components/guard";
import { VirgultumEditor } from "@myoxus/core/editor/virgultum/doc-editor";
import { type Doc, DocsService } from "@myoxus/core/modules/doc";
import { type Editor, EditorsService } from "@myoxus/core/modules/editor";
import type { MyoxusDNDData } from "@myoxus/core/types/dnd";
import { useI18n } from "@myoxus/i18n";
import { FrameworkScope, useLiveData, useService } from "@myoxus/infra";
import {
  Box,
  Button,
  Group,
  Loading,
  MyoxusText,
  SettingsNotice,
  useDropTarget,
} from "@myoxus/ui-facade";
import { DisposableGroup } from "@virgultum/editor/global/disposable";
import type { Store } from "@virgultum/editor/store";
import { useCallback, useEffect, useRef, useState } from "react";

/**
 * Mounted inline view over an exclusive `doc_kind = 'overview'` document.
 *
 * Uses reactive `Doc_Read` / `Doc_Update` guards and keeps the `readonlyPool`
 * (`docs.open(docId, { readonly: true })`) whenever `!canEdit || trash`,
 * switching to a writable handle (`docs.open(docId)`) only when `canEdit === true
 * && !trash`. Disposal releases only this host's editor and doc reference.
 */
export function WorkspaceIntroduction({
  docId,
  autoFocus = false,
  onAutoFocused,
}: {
  docId: string;
  autoFocus?: boolean;
  onAutoFocused?: () => void;
}) {
  const t = useI18n();
  const docs = useService(DocsService);
  const canRead = useGuard("Doc_Read", docId);
  const canUpdate = useGuard("Doc_Update", docId, {
    revalidate: "if-missing",
  });
  const docRecord = useLiveData(docs.list.doc$(docId));
  const isTrash = Boolean(useLiveData(docRecord?.trash$));
  const writable = canUpdate === true && !isTrash;

  const [attempt, setAttempt] = useState(0);
  const key = `${docId}:${writable ? "rw" : "ro"}:${attempt}`;
  const [state, setState] = useState<{
    key: string;
    view?: { page: Store; doc: Doc; editor: Editor; writable: boolean };
    failed?: boolean;
  }>();
  const lifetime = useRef<{ key: string; group: DisposableGroup } | null>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const retry = useCallback(() => setAttempt((value) => value + 1), []);

  useEffect(() => {
    if (canRead !== true || isTrash) {
      return;
    }
    const group = new DisposableGroup();
    const abort = new AbortController();
    const signal = AbortSignal.any([abort.signal, AbortSignal.timeout(30_000)]);
    group.add(() => abort.abort());
    lifetime.current = { key, group };
    const fail = () => {
      if (group.disposed) return;
      group.dispose();
      setState({ key, failed: true });
    };
    void (async () => {
      try {
        const reference = writable
          ? docs.open(docId)
          : docs.open(docId, { readonly: true });
        if (!reference || reference.doc.trash$.value) {
          reference?.release();
          throw new Error("Introduction source is unavailable");
        }
        let editor: Editor | undefined;
        group.add(() => {
          editor?.scope.dispose();
          editor?.dispose();
          reference.release();
        });
        if (!reference.doc.virgultumDoc.root) {
          await reference.doc.waitForSyncReady(signal);
        }
        signal.throwIfAborted();
        if (reference.doc.trash$.value) {
          throw new Error("Introduction source is in trash");
        }
        const page = reference.doc.virgultumDoc;
        if (!page.root) throw new Error("Introduction has no native root");
        // Reuse the native Doc/Editor service chain without binding its
        // workbench commands, mode, or selection to the overview route.
        editor = reference.doc.scope.get(EditorsService).createEditor();
        group.add(
          reference.doc.trash$.subscribe((trashed) => {
            if (trashed) fail();
          }),
        );
        if (!group.disposed) {
          setState({
            key,
            view: { page, doc: reference.doc, editor, writable },
          });
        }
      } catch {
        fail();
      }
    })();
    return () => group.dispose();
  }, [canRead, docs, docId, isTrash, key, writable]);

  const current = state?.key === key ? state : undefined;
  const [containerElement, setContainerElement] =
    useState<HTMLDivElement | null>(null);
  const introWritable = Boolean(
    canRead === true && !isTrash && !current?.failed && current?.view?.writable,
  );
  // Claim nested external-file drops while the inline introduction is editable
  // so `VirgultumEditor`'s native `FileDropExtension` owns drops over the
  // editor body without simultaneously triggering the folder-overview drop zone.
  const { dropTargetRef: editorFileDropBoundaryRef } =
    useDropTarget<MyoxusDNDData>(
      () => ({
        allowExternal: introWritable,
        externalFilesOnly: true,
        canDrop: introWritable
          ? (args) => Boolean(args.source.data.externalFilesPresent)
          : false,
        onDrop: () => {},
      }),
      [containerElement, introWritable],
    );
  const handleContainerRef = useCallback(
    (node: HTMLDivElement | null) => {
      containerRef.current = node;
      editorFileDropBoundaryRef.current = node;
      setContainerElement((current) => (current === node ? current : node));
    },
    [editorFileDropBoundaryRef],
  );

  useEffect(() => {
    if (!autoFocus || !current?.view?.writable) {
      return;
    }
    const frame = window.requestAnimationFrame(() => {
      const host = containerRef.current;
      if (!host) return;
      const body = host.querySelector<HTMLElement>("[data-page-body]");
      const firstLine = host.querySelector<HTMLElement>("[data-page-text]");
      if (body) {
        body.focus({ preventScroll: true });
      }
      if (firstLine) {
        const selection = host.ownerDocument.getSelection();
        if (selection) {
          const range = host.ownerDocument.createRange();
          range.selectNodeContents(firstLine);
          range.collapse(false);
          selection.removeAllRanges();
          selection.addRange(range);
        }
      }
      onAutoFocused?.();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [autoFocus, current?.view?.writable, onAutoFocused]);

  const rendererFailed = useCallback(() => {
    if (lifetime.current?.key !== key || lifetime.current.group.disposed)
      return;
    lifetime.current.group.dispose();
    setState({ key, failed: true });
  }, [key]);

  if (canRead === false || isTrash || current?.failed) {
    return (
      <SettingsNotice>
        <Group align="center" gap="sm" justify="space-between" wrap="wrap">
          <MyoxusText typographySlot="body-small">
            {t["com.myoxus.workspace-overview.introduction.unavailable"]()}
          </MyoxusText>
          <Button variant="secondary" onClick={retry}>
            {t["Retry"]()}
          </Button>
        </Group>
      </SettingsNotice>
    );
  }
  if (canRead !== true || !current?.view) return <Loading />;

  const isReadonly = !current.view.writable;
  return (
    <Box
      ref={handleContainerRef}
      data-testid="workspace-overview-introduction-editor"
      data-readonly={isReadonly ? "true" : "false"}
    >
      <ErrorBoundary key={key} onError={rendererFailed}>
        <FrameworkScope scope={current.view.doc.scope}>
          <FrameworkScope scope={current.view.editor.scope}>
            <VirgultumEditor
              page={current.view.page}
              mode="page"
              readonly={isReadonly}
              shared={isReadonly}
              contentOnly
              onEditorError={rendererFailed}
            />
          </FrameworkScope>
        </FrameworkScope>
      </ErrorBoundary>
    </Box>
  );
}
