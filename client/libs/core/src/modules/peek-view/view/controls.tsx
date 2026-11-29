// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  CloseIcon,
  ExpandFullIcon,
  OpenInNewIcon,
  SplitViewIcon,
} from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import { IconButton, PeekViewControls } from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import { useCallback } from "react";

import { WorkbenchService } from "../../workbench";
import { PeekViewService } from "../service";

interface PeekCloseControlProps {
  readonly onClose?: () => void;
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
        data-action-name="close"
        onClick={close}
      />
    </PeekViewControls>
  );
}

export interface DocPeekViewControlsProps {
  readonly docId: string;
  readonly mode?: DocMode;
  readonly blockIds?: string[];
  readonly elementIds?: string[];
  readonly onClose?: () => void;
}

export function DocPeekViewControls({
  docId,
  mode,
  blockIds,
  elementIds,
  onClose,
}: DocPeekViewControlsProps) {
  const t = useI18n();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const peekView = useServiceOptional(PeekViewService)?.peekView;

  const close = useCallback(() => {
    if (onClose) onClose();
    else peekView?.close("control");
  }, [onClose, peekView]);

  const openInWorkbench = useCallback(
    (at: "active" | "new-tab" | "beside") => {
      if (!workbench) return;
      workbench.openDoc({ docId, mode, blockIds, elementIds }, { at });
      close();
    },
    [blockIds, close, docId, elementIds, mode, workbench],
  );

  return (
    <PeekViewControls>
      <IconButton
        variant="default"
        size="md"
        icon={<CloseIcon />}
        aria-label={t["com.myoxus.peek-view-controls.close"]()}
        tooltip={t["com.myoxus.peek-view-controls.close"]()}
        data-action-name="close"
        onClick={close}
      />
      {workbench ? (
        <>
          <IconButton
            variant="default"
            size="md"
            icon={<ExpandFullIcon />}
            aria-label={t["com.myoxus.peek-view-controls.open-doc"]()}
            tooltip={t["com.myoxus.peek-view-controls.open-doc"]()}
            data-action-name="open-doc"
            onClick={() => openInWorkbench("active")}
          />
          {!BUILD_CONFIG.isMobileEdition ? (
            <>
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
                data-action-name="open-doc-in-split-view"
                onClick={() => openInWorkbench("beside")}
              />
              {BUILD_CONFIG.isElectron ? (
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
                  data-action-name="open-doc-in-new-tab"
                  onClick={() => openInWorkbench("new-tab")}
                />
              ) : null}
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
  readonly onClose?: () => void;
}

export function AttachmentPeekViewControls({
  docId,
  blockId,
  onClose,
}: AttachmentPeekViewControlsProps) {
  const t = useI18n();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const peekView = useServiceOptional(PeekViewService)?.peekView;

  const close = useCallback(() => {
    if (onClose) onClose();
    else peekView?.close("control");
  }, [onClose, peekView]);

  const openAttachment = useCallback(
    (at: "active" | "beside") => {
      if (!workbench) return;
      workbench.openAttachment(docId, blockId, { at });
      close();
    },
    [blockId, close, docId, workbench],
  );

  return (
    <PeekViewControls>
      <IconButton
        variant="default"
        size="md"
        icon={<CloseIcon />}
        aria-label={t["com.myoxus.peek-view-controls.close"]()}
        tooltip={t["com.myoxus.peek-view-controls.close"]()}
        data-action-name="close"
        onClick={close}
      />
      {workbench ? (
        <>
          <IconButton
            variant="default"
            size="md"
            icon={<ExpandFullIcon />}
            aria-label={t["com.myoxus.peek-view-controls.open-attachment"]()}
            tooltip={t["com.myoxus.peek-view-controls.open-attachment"]()}
            data-action-name="open-attachment"
            onClick={() => openAttachment("active")}
          />
          {!BUILD_CONFIG.isMobileEdition ? (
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
              data-action-name="open-attachment-in-split-view"
              onClick={() => openAttachment("beside")}
            />
          ) : null}
        </>
      ) : null}
    </PeekViewControls>
  );
}
