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
import { type PropsWithChildren, Suspense, useCallback } from "react";
import { ErrorBoundary, type FallbackProps } from "react-error-boundary";

import { download, splitAttachmentFilename } from "./attachment-actions";
import type { AttachmentViewerProps } from "./contracts";

function AttachmentErrorFallback({ error }: FallbackProps) {
  const t = useI18n();
  const subtitle = error instanceof Error ? error.message : String(error ?? "");

  return (
    <AttachmentViewerErrorRoot data-testid="attachment-viewer-error">
      <MediaPreviewIcon previewSize="file">
        <AttachmentIcon />
      </MediaPreviewIcon>
      <AttachmentViewerErrorTitle>
        {t["com.myoxus.attachment.preview.error.title"]()}
      </AttachmentViewerErrorTitle>
      <AttachmentViewerErrorMessage>{subtitle}</AttachmentViewerErrorMessage>
    </AttachmentViewerErrorRoot>
  );
}

/**
 * Isolates attachment preview errors (PDF workers, audio decoders, or missing
 * blobs) inside a dedicated `ErrorBoundary` + `Suspense` boundary so they never
 * crash the host document or workbench view.
 */
export function AttachmentPreviewErrorBoundary({
  children,
}: PropsWithChildren) {
  return (
    <ErrorBoundary FallbackComponent={AttachmentErrorFallback}>
      <Suspense>{children}</Suspense>
    </ErrorBoundary>
  );
}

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
