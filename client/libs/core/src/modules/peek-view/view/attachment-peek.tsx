// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { AttachmentViewer } from "@myoxus/core/editor/attachment-viewer";
import type { AttachmentBlockModel } from "@virgultum/editor/model";

export interface AttachmentPeekViewProps {
  readonly model: AttachmentBlockModel;
}

export function AttachmentPeekView({ model }: AttachmentPeekViewProps) {
  return <AttachmentViewer model={model} />;
}
