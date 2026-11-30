// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { NavigateContext } from "@myoxus/core/components/hooks/use-navigate-helper";
import { copyTextToClipboard } from "@myoxus/core/utils/clipboard";
import { useI18n } from "@myoxus/i18n";
import {
  CloseIcon,
  ExpandFullIcon,
  InformationIcon,
  LinkIcon,
  OpenInNewIcon,
  SplitViewIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import track from "@myoxus/track";
import { IconButton, notify, PeekViewControls } from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import { nanoid } from "nanoid";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";

import { WorkspaceDialogService } from "../../dialogs";
import { DocsService } from "../../doc/services/docs";
import { toDocSearchParams } from "../../navigation";
import { GuardService } from "../../permissions";
import { ServerService } from "../../server";
import { WorkbenchService } from "../../workbench";
import { WorkspaceService, WorkspacesService } from "../../workspace";
import type { DocPeekRef } from "../contracts";
import { PeekViewService } from "../service";

interface PeekCloseControlProps {
  readonly onClose?: () => void;
}

function stopAndRun(action: () => void) {
  return (event: ReactMouseEvent) => {
    event.stopPropagation();
    event.preventDefault();
    action();
  };
}

export function DefaultPeekViewControls({ onClose }: PeekCloseControlProps) {
  const t = useI18n();
  const peekView = useServiceOptional(PeekViewService)?.peekView;
  const close = useCallback(() => {
    if (onClose) onClose();
    else peekView?.close("control");
  }, [onClose, peekView]);

  return (
    <PeekViewControls>
      <IconButton
        variant="default"
        size="md"
        icon={<CloseIcon />}
        aria-label={t["com.myoxus.peek-view-controls.close"]()}
        tooltip={t["com.myoxus.peek-view-controls.close"]()}
        data-testid="peek-view-control"
        data-action-name="close"
        data-myoxus-ui-role="peek-view-control-button"
        onClick={stopAndRun(close)}
      />
    </PeekViewControls>
  );
}

export interface DocPeekViewControlsProps {
  readonly docId: string;
  readonly docRef?: DocPeekRef;
  readonly mode?: DocMode;
  readonly blockIds?: string[];
  readonly elementIds?: string[];
  readonly reading?: boolean;
  readonly onClose?: () => void;
}

export function DocPeekViewControls({
  docId,
  docRef,
  mode,
  blockIds,
  elementIds,
  reading = false,
  onClose,
}: DocPeekViewControlsProps) {
  const t = useI18n();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const peekView = useServiceOptional(PeekViewService)?.peekView;
  const serverService = useServiceOptional(ServerService);
  const docsService = useServiceOptional(DocsService);
  const sourceWorkspace = useServiceOptional(WorkspaceService)?.workspace;
  const workspaces = useServiceOptional(WorkspacesService);
  const sourceGuard = useServiceOptional(GuardService);
  const navigate = useContext(NavigateContext);

  const effectiveDocRef = useMemo<DocPeekRef>(
    () => ({
      ...docRef,
      docId: docRef?.docId ?? docId,
      mode: mode ?? docRef?.mode,
      blockIds: blockIds ?? docRef?.blockIds,
      elementIds: elementIds ?? docRef?.elementIds,
    }),
    [blockIds, docId, docRef, elementIds, mode],
  );

  const targetWorkspaceId = effectiveDocRef.workspaceId;
  const foreign =
    targetWorkspaceId !== undefined &&
    sourceWorkspace !== undefined &&
    targetWorkspaceId !== sourceWorkspace.id;

  const [opened, setOpened] =
    useState<ReturnType<WorkspacesService["openByWorkspaceId"]>>();

  useEffect(() => {
    if (!foreign || !workspaces || !targetWorkspaceId) {
      setOpened(undefined);
      return;
    }
    const target = workspaces.openByWorkspaceId(targetWorkspaceId);
    setOpened(target);
    return () => target?.dispose();
  }, [foreign, targetWorkspaceId, workspaces]);

  const actualTarget = foreign
    ? opened?.workspace.id === targetWorkspaceId
      ? opened.workspace
      : undefined
    : sourceWorkspace;

  const guard =
    actualTarget?.scope.get(GuardService) ??
    (foreign ? undefined : sourceGuard);

  const canRead$ = useMemo(
    () => guard?.can$("Doc_Read", effectiveDocRef.docId),
    [effectiveDocRef.docId, guard],
  );
  const canRead = useLiveData(canRead$);

  useEffect(() => {
    if (!guard) return;
    void guard.can("Doc_Read", effectiveDocRef.docId).catch(console.error);
  }, [effectiveDocRef.docId, guard]);

  const scopedDocs =
    actualTarget?.scope.get(DocsService) ?? (foreign ? undefined : docsService);

  const close = useCallback(
    (animate = true) => {
      if (onClose && animate) {
        onClose();
      } else if (peekView) {
        peekView.close(animate);
      } else {
        onClose?.();
      }
    },
    [onClose, peekView],
  );

  const buildDocumentUrl = useCallback(() => {
    const resolvedMode =
      effectiveDocRef.mode ??
      scopedDocs?.list.getPrimaryMode(effectiveDocRef.docId);
    const search = toDocSearchParams({
      ...effectiveDocRef,
      mode: resolvedMode,
    });
    const baseUrl =
      serverService?.server.baseUrl ??
      (typeof window !== "undefined"
        ? window.location.origin
        : "http://localhost");
    const workspaceId = actualTarget?.id ?? targetWorkspaceId ?? "";
    const url = new URL(
      `/workspace/${encodeURIComponent(workspaceId)}/${encodeURIComponent(effectiveDocRef.docId)}`,
      baseUrl,
    );
    if (search?.size) {
      url.search = search.toString();
    }
    return url.toString();
  }, [
    actualTarget?.id,
    effectiveDocRef,
    scopedDocs,
    serverService?.server.baseUrl,
    targetWorkspaceId,
  ]);

  const openDocument = useCallback(
    (at?: "new-tab" | "beside") => {
      if (guard && canRead !== true) return;
      if (!foreign && workbench) {
        workbench.openDoc(effectiveDocRef, at ? { at } : undefined);
      } else if (at === "new-tab") {
        window.open(buildDocumentUrl(), "_blank", "noopener,noreferrer");
      } else if (actualTarget && navigate) {
        const search = toDocSearchParams({
          mode: effectiveDocRef.mode,
          blockIds: effectiveDocRef.blockIds,
          elementIds: effectiveDocRef.elementIds,
          refreshKey: nanoid(),
        });
        const query = search?.size ? `?${search.toString()}` : "";
        void navigate(
          `/workspace/${encodeURIComponent(actualTarget.id)}/${encodeURIComponent(effectiveDocRef.docId)}${query}`,
        );
      } else {
        return;
      }
      close(false);
    },
    [
      actualTarget,
      buildDocumentUrl,
      canRead,
      close,
      effectiveDocRef,
      foreign,
      guard,
      navigate,
      workbench,
    ],
  );

  const copyLink = useCallback(async () => {
    if (guard && canRead !== true) return;
    if (!actualTarget && !targetWorkspaceId) return;
    await copyTextToClipboard(buildDocumentUrl());
    notify.success({ title: t["Copied link to clipboard"]() });
  }, [actualTarget, buildDocumentUrl, canRead, guard, t, targetWorkspaceId]);

  const openDocInfo = useCallback(() => {
    if (guard && canRead !== true) return;
    actualTarget?.scope
      .get(WorkspaceDialogService)
      .open("doc-info", { docId: effectiveDocRef.docId });
  }, [actualTarget, canRead, effectiveDocRef.docId, guard]);

  const canOpenInWorkbench = Boolean(workbench || (foreign && actualTarget));

  return (
    <PeekViewControls>
      <IconButton
        variant="default"
        size="md"
        icon={<CloseIcon />}
        aria-label={t["com.myoxus.peek-view-controls.close"]()}
        tooltip={t["com.myoxus.peek-view-controls.close"]()}
        data-testid="peek-view-control"
        data-action-name="close"
        data-myoxus-ui-role="peek-view-control-button"
        onClick={stopAndRun(() => close(true))}
      />
      {canOpenInWorkbench ? (
        <>
          <IconButton
            variant="default"
            size="md"
            icon={<ExpandFullIcon />}
            aria-label={t["com.myoxus.peek-view-controls.open-doc"]()}
            tooltip={t["com.myoxus.peek-view-controls.open-doc"]()}
            data-testid="peek-view-control"
            data-action-name="open"
            data-myoxus-ui-role="peek-view-control-button"
            onClick={stopAndRun(() => openDocument())}
          />
          {!reading ? (
            <>
              <IconButton
                variant="default"
                size="md"
                icon={<OpenInNewIcon />}
                aria-label={t[
                  "com.myoxus.peek-view-controls.open-doc-in-new-tab"
                ]()}
                tooltip={t[
                  "com.myoxus.peek-view-controls.open-doc-in-new-tab"
                ]()}
                data-testid="peek-view-control"
                data-action-name="new-tab"
                data-myoxus-ui-role="peek-view-control-button"
                onClick={stopAndRun(() => openDocument("new-tab"))}
              />
              {BUILD_CONFIG.isElectron ? (
                <IconButton
                  variant="default"
                  size="md"
                  icon={<SplitViewIcon />}
                  aria-label={t[
                    "com.myoxus.peek-view-controls.open-doc-in-split-view"
                  ]()}
                  tooltip={t[
                    "com.myoxus.peek-view-controls.open-doc-in-split-view"
                  ]()}
                  data-testid="peek-view-control"
                  data-action-name="split-view"
                  data-myoxus-ui-role="peek-view-control-button"
                  onClick={stopAndRun(() => openDocument("beside"))}
                />
              ) : null}
              <IconButton
                variant="default"
                size="md"
                icon={<LinkIcon />}
                aria-label={t["com.myoxus.peek-view-controls.copy-link"]()}
                tooltip={t["com.myoxus.peek-view-controls.copy-link"]()}
                data-testid="peek-view-control"
                data-action-name="copy-link"
                data-myoxus-ui-role="peek-view-control-button"
                onClick={stopAndRun(() => {
                  void copyLink();
                })}
              />
              <IconButton
                variant="default"
                size="md"
                icon={<InformationIcon />}
                aria-label={t["com.myoxus.peek-view-controls.open-info"]()}
                tooltip={t["com.myoxus.peek-view-controls.open-info"]()}
                data-testid="peek-view-control"
                data-action-name="info"
                data-myoxus-ui-role="peek-view-control-button"
                onClick={stopAndRun(openDocInfo)}
              />
            </>
          ) : null}
        </>
      ) : null}
    </PeekViewControls>
  );
}

export interface AttachmentPeekViewControlsProps {
  readonly docId: string;
  readonly blockId: string;
  readonly filetype?: string;
  readonly onClose?: () => void;
}

export function AttachmentPeekViewControls({
  docId,
  blockId,
  filetype,
  onClose,
}: AttachmentPeekViewControlsProps) {
  const t = useI18n();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const peekView = useServiceOptional(PeekViewService)?.peekView;
  const guard = useServiceOptional(GuardService);

  const canRead$ = useMemo(
    () => guard?.can$("Doc_Read", docId),
    [docId, guard],
  );
  const canRead = useLiveData(canRead$);

  useEffect(() => {
    if (!guard) return;
    void guard.can("Doc_Read", docId).catch(console.error);
  }, [docId, guard]);

  useEffect(() => {
    if (filetype === undefined) return;
    track.$.attachment.$.openAttachmentInPeekView({ type: filetype });
  }, [filetype]);

  const close = useCallback(
    (animate = true) => {
      if (onClose && animate) {
        onClose();
      } else if (peekView) {
        peekView.close(animate);
      } else {
        onClose?.();
      }
    },
    [onClose, peekView],
  );

  const openAttachment = useCallback(
    (at?: "new-tab" | "beside") => {
      if (!workbench) return;
      if (guard && canRead !== true) return;
      if (at) {
        workbench.openAttachment(docId, blockId, { at });
      } else {
        workbench.openAttachment(docId, blockId);
      }
      close(false);
      if (filetype) {
        if (at === "new-tab") {
          track.$.attachment.$.openAttachmentInNewTab({ type: filetype });
        } else if (at === "beside") {
          track.$.attachment.$.openAttachmentInSplitView({ type: filetype });
        } else {
          track.$.attachment.$.openAttachmentInFullscreen({ type: filetype });
        }
      }
    },
    [blockId, canRead, close, docId, filetype, guard, workbench],
  );

  return (
    <PeekViewControls>
      <IconButton
        variant="default"
        size="md"
        icon={<CloseIcon />}
        aria-label={t["com.myoxus.peek-view-controls.close"]()}
        tooltip={t["com.myoxus.peek-view-controls.close"]()}
        data-testid="peek-view-control"
        data-action-name="close"
        data-myoxus-ui-role="peek-view-control-button"
        onClick={stopAndRun(() => close(true))}
      />
      {workbench ? (
        <>
          {BUILD_CONFIG.isDesktopEdition ? (
            <IconButton
              variant="default"
              size="md"
              icon={<ExpandFullIcon />}
              aria-label={t["com.myoxus.peek-view-controls.open-attachment"]()}
              tooltip={t["com.myoxus.peek-view-controls.open-attachment"]()}
              data-testid="peek-view-control"
              data-action-name="open"
              data-myoxus-ui-role="peek-view-control-button"
              onClick={stopAndRun(() => openAttachment())}
            />
          ) : null}
          <IconButton
            variant="default"
            size="md"
            icon={<OpenInNewIcon />}
            aria-label={t[
              "com.myoxus.peek-view-controls.open-attachment-in-new-tab"
            ]()}
            tooltip={t[
              "com.myoxus.peek-view-controls.open-attachment-in-new-tab"
            ]()}
            data-testid="peek-view-control"
            data-action-name="new-tab"
            data-myoxus-ui-role="peek-view-control-button"
            onClick={stopAndRun(() => openAttachment("new-tab"))}
          />
          {BUILD_CONFIG.isElectron ? (
            <IconButton
              variant="default"
              size="md"
              icon={<SplitViewIcon />}
              aria-label={t[
                "com.myoxus.peek-view-controls.open-attachment-in-split-view"
              ]()}
              tooltip={t[
                "com.myoxus.peek-view-controls.open-attachment-in-split-view"
              ]()}
              data-testid="peek-view-control"
              data-action-name="split-view"
              data-myoxus-ui-role="peek-view-control-button"
              onClick={stopAndRun(() => openAttachment("beside"))}
            />
          ) : null}
        </>
      ) : null}
    </PeekViewControls>
  );
}
