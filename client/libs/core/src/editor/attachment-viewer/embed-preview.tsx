// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { useServiceOptional } from "@myoxus/infra";
import { useCallback } from "react";

import { isPageConvertibleOfficeFile } from "../virgultum/doc-editor/office-block-insert";
import { classifyAttachment } from "./attachment-actions";
import { AudioBlockEmbedded } from "./audio/audio-player-block";
import type { AttachmentEmbedPreviewProps } from "./contracts";
import { EmailAttachmentEmbedded } from "./email/email-preview";
import { OfficeAttachmentEmbedded } from "./office/office-preview";
import { WorkbookAttachmentPreview } from "./office/workbook-preview";
import { PresentationAttachmentEmbedded } from "./office/presentation-preview";
import { PDFViewerEmbedded } from "./pdf/viewer";
import { AttachmentPreviewErrorBoundary } from "./unsupported-preview";

/**
 * Dispatches embedded attachment blocks inside page or edgeless views to the
 * matching AGPL inline preview (PDF, Office, Workbook, Presentation, E-Mail,
 * or Audio), isolated inside an error and suspense boundary so attachment
 * failures never crash the document view.
 */
export function AttachmentEmbedPreview({ model }: AttachmentEmbedPreviewProps) {
  const peekView = useServiceOptional(PeekViewService)?.peekView;
  const openInPeek = useCallback(() => {
    if (!peekView) return;
    void peekView.open({ element: model });
  }, [model, peekView]);

  const kind = classifyAttachment(model);
  if (kind === "pdf") {
    return (
      <AttachmentPreviewErrorBoundary>
        <PDFViewerEmbedded
          model={model}
          onOpenPeek={peekView ? openInPeek : undefined}
        />
      </AttachmentPreviewErrorBoundary>
    );
  }
  if (kind === "office") {
    if (
      !isPageConvertibleOfficeFile({
        name: model.props?.name,
        type: model.props?.type,
      })
    ) {
      return null;
    }
    return (
      <AttachmentPreviewErrorBoundary>
        <OfficeAttachmentEmbedded
          model={model}
          onOpenPeek={peekView ? openInPeek : undefined}
        />
      </AttachmentPreviewErrorBoundary>
    );
  }
  if (kind === "workbook") {
    return (
      <AttachmentPreviewErrorBoundary>
        <WorkbookAttachmentPreview
          embedded
          model={model}
          onOpenPeek={peekView ? openInPeek : undefined}
        />
      </AttachmentPreviewErrorBoundary>
    );
  }
  if (kind === "presentation") {
    return (
      <AttachmentPreviewErrorBoundary>
        <PresentationAttachmentEmbedded
          model={model}
          onOpenPeek={peekView ? openInPeek : undefined}
        />
      </AttachmentPreviewErrorBoundary>
    );
  }
  if (kind === "email") {
    return (
      <AttachmentPreviewErrorBoundary>
        <EmailAttachmentEmbedded
          model={model}
          onOpenPeek={peekView ? openInPeek : undefined}
        />
      </AttachmentPreviewErrorBoundary>
    );
  }
  if (kind === "audio") {
    return (
      <AttachmentPreviewErrorBoundary>
        <AudioBlockEmbedded model={model} />
      </AttachmentPreviewErrorBoundary>
    );
  }
  return null;
}
