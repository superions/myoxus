// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { AttachmentBlockModel } from "@virgultum/editor/model";

export interface AttachmentViewerProps {
  readonly model: AttachmentBlockModel;
}

export interface AttachmentEmbedPreviewProps {
  readonly model: AttachmentBlockModel;
}

export interface PdfTextMatch {
  readonly pageNum: number;
  readonly itemIndex: number;
}

export type AttachmentPreviewKind =
  | "pdf"
  | "audio"
  | "office"
  | "presentation"
  | "workbook"
  | "email"
  | "unsupported";
