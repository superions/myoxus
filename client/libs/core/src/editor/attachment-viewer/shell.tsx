// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { ViewBody, ViewHeader } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { DownloadIcon, MoreHorizontalIcon } from "@myoxus/icons/react";
import {
  AttachmentViewerContainer,
  AttachmentViewerMeta,
  AttachmentViewerTitle,
  AttachmentViewerTitlebar,
  AttachmentViewerTitlebarGroup,
  Group,
  HeaderMenuButton,
  IconButton,
  Menu,
  MenuItem,
  MenuPanel,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitleCluster,
} from "@myoxus/ui-facade";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import { useCallback } from "react";

import {
  classifyAttachment,
  download,
  formatAttachmentSize,
  splitAttachmentFilename,
} from "./attachment-actions";
import type { AttachmentViewerProps } from "./contracts";
import { PDFViewer } from "./pdf/viewer";
import {
  AttachmentPreviewErrorBoundary,
  UnsupportedAttachmentPreview,
} from "./unsupported-preview";

export interface AttachmentHeaderProps {
  readonly model: AttachmentBlockModel;
  readonly name: string;
  readonly ext: string;
  readonly size: string;
}

/**
 * Full-route Workbench header for `/attachments/:attachmentId` using the shared
 * `WorkbenchHeaderFrame` and `HeaderMenuButton` burger menu.
 */
export function AttachmentWorkbenchHeader({
  model,
  name,
  ext,
  size,
}: AttachmentHeaderProps) {
  const t = useI18n();
  const downloadLabel = t["com.myoxus.attachment.download"]();
  const menuLabel = t["com.myoxus.common.open-menu"]();

  const handleDownload = useCallback(() => {
    void download(model);
  }, [model]);

  return (
    <WorkbenchHeaderFrame
      title={
        <WorkbenchHeaderTitleCluster>
          <AttachmentViewerTitle name={name} extension={ext} />
        </WorkbenchHeaderTitleCluster>
      }
      right={
        <Group gap="xs" wrap="nowrap">
          {size ? <AttachmentViewerMeta>{size}</AttachmentViewerMeta> : null}
          <IconButton
            aria-label={downloadLabel}
            tooltip={downloadLabel}
            icon={<DownloadIcon />}
            variant="plain"
            onClick={handleDownload}
          />
          <HeaderMenuButton
            ariaLabel={menuLabel}
            items={
              <MenuPanel>
                <MenuItem
                  prefixIcon={<DownloadIcon />}
                  onSelect={handleDownload}
                >
                  {downloadLabel}
                </MenuItem>
              </MenuPanel>
            }
          />
        </Group>
      }
    />
  );
}

/**
 * Contextual titlebar for peek-modal attachment viewing that preserves a local
 * overflow menu distinct from the global Workbench header burger role.
 */
export function Titlebar({ model, name, ext, size }: AttachmentHeaderProps) {
  const t = useI18n();
  const downloadLabel = t["com.myoxus.attachment.download"]();
  const menuLabel = t["com.myoxus.common.open-menu"]();

  const handleDownload = useCallback(() => {
    void download(model);
  }, [model]);

  return (
    <AttachmentViewerTitlebar>
      <AttachmentViewerTitlebarGroup>
        <AttachmentViewerTitle name={name} extension={ext} />
        {size ? <AttachmentViewerMeta>{size}</AttachmentViewerMeta> : null}
      </AttachmentViewerTitlebarGroup>
      <Group gap="xs" wrap="nowrap">
        <IconButton
          aria-label={downloadLabel}
          tooltip={downloadLabel}
          icon={<DownloadIcon />}
          variant="plain"
          onClick={handleDownload}
        />
        <Menu
          items={
            <MenuPanel>
              <MenuItem prefixIcon={<DownloadIcon />} onSelect={handleDownload}>
                {downloadLabel}
              </MenuItem>
            </MenuPanel>
          }
        >
          <IconButton
            aria-label={menuLabel}
            tooltip={menuLabel}
            icon={<MoreHorizontalIcon />}
            variant="plain"
          />
        </Menu>
      </Group>
    </AttachmentViewerTitlebar>
  );
}

function AttachmentViewerBody({ model }: AttachmentViewerProps) {
  const kind = classifyAttachment(model);
  return (
    <AttachmentPreviewErrorBoundary>
      {kind === "pdf" ? (
        <PDFViewer model={model} />
      ) : (
        <UnsupportedAttachmentPreview model={model} />
      )}
    </AttachmentPreviewErrorBoundary>
  );
}

/**
 * Peek-modal attachment viewer with contextual titlebar and body dispatch.
 */
export function AttachmentViewer({ model }: AttachmentViewerProps) {
  const { stem, extension } = splitAttachmentFilename(model.props.name ?? "");
  const formattedSize = formatAttachmentSize(model.props.size);

  return (
    <AttachmentViewerContainer>
      <Titlebar
        model={model}
        name={stem}
        ext={extension}
        size={formattedSize}
      />
      <AttachmentViewerBody model={model} />
    </AttachmentViewerContainer>
  );
}

/**
 * Full-page Workbench attachment route view integrating `ViewHeader` with
 * `AttachmentWorkbenchHeader` (`WorkbenchHeaderFrame`) and `ViewBody`.
 */
export function AttachmentViewerView({ model }: AttachmentViewerProps) {
  const { stem, extension } = splitAttachmentFilename(model.props.name ?? "");
  const formattedSize = formatAttachmentSize(model.props.size);

  return (
    <>
      <ViewHeader>
        <AttachmentWorkbenchHeader
          model={model}
          name={stem}
          ext={extension}
          size={formattedSize}
        />
      </ViewHeader>
      <ViewBody>
        <AttachmentViewerContainer>
          <AttachmentViewerBody model={model} />
        </AttachmentViewerContainer>
      </ViewBody>
    </>
  );
}
