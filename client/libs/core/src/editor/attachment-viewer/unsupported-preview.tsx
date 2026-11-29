// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { AttachmentIcon, DownloadIcon } from "@myoxus/icons/react";
import {
  AttachmentViewerErrorActions,
  AttachmentViewerErrorMessage,
  AttachmentViewerErrorRoot,
  AttachmentViewerErrorTitle,
  Button,
  MediaPreviewIcon,
} from "@myoxus/ui-facade";
import { useCallback } from "react";

import { download, splitAttachmentFilename } from "./attachment-actions";
import type { AttachmentViewerProps } from "./contracts";

/**
 * Fallback surface displayed when an attachment MIME type cannot be previewed
 * inline, offering a direct download action.
 */
export function UnsupportedAttachmentPreview({ model }: AttachmentViewerProps) {
  const t = useI18n();
  const { extension } = splitAttachmentFilename(model.props.name ?? "");
  const extPrefix = extension ? `.${extension} ` : "";

  const handleDownload = useCallback(() => {
    void download(model);
  }, [model]);

  return (
    <AttachmentViewerErrorRoot data-testid="attachment-viewer-error">
      <MediaPreviewIcon previewSize="file">
        <AttachmentIcon />
      </MediaPreviewIcon>
      <AttachmentViewerErrorTitle>
        {t["com.myoxus.attachment.preview.error.title"]()}
      </AttachmentViewerErrorTitle>
      <AttachmentViewerErrorMessage>
        {`${extPrefix}${t["com.myoxus.attachment.preview.error.subtitle"]()}`}
      </AttachmentViewerErrorMessage>
      <AttachmentViewerErrorActions>
        <Button
          variant="primary"
          prefix={<DownloadIcon />}
          onClick={handleDownload}
        >
          {t["com.myoxus.attachment.download"]()}
        </Button>
      </AttachmentViewerErrorActions>
    </AttachmentViewerErrorRoot>
  );
}
