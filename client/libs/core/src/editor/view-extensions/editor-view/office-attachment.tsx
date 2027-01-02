// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { isWorkbookFile } from "@myoxus/core/modules/workbook/preview";
import { AttachmentEmbedPreview } from "@myoxus/core/editor/attachment-viewer";
import { isSupportedEmailFile } from "@myoxus/core/editor/attachment-viewer/attachment-actions";
import type { MountReactPortal } from "@myoxus/core/editor/portal";
import {
  isPageConvertibleOfficeFile,
  isSupportedPresentationFile,
} from "@myoxus/core/editor/virgultum/doc-editor/office-block-insert";
import { AttachmentEmbedConfigIdentifier } from "@virgultum/editor/blocks/attachment";
import { Bound } from "@virgultum/editor/global/gfx";
import {
  EMBED_CARD_HEIGHT,
  EMBED_CARD_WIDTH,
} from "@virgultum/editor/shared/consts";
import type { ExtensionType } from "@virgultum/editor/store";

export function patchOfficeAttachmentPreview(
  mountPortal: MountReactPortal,
): ExtensionType {
  return {
    setup(di) {
      di.addImpl(AttachmentEmbedConfigIdentifier("office"), () => ({
        name: "office",
        shouldShowStatus: true,
        check: (model, maxFileSize) =>
          (isWorkbookFile(model.props) ||
            isSupportedPresentationFile({
              name: model.props.name,
              type: model.props.type,
            }) ||
            isPageConvertibleOfficeFile({
              name: model.props.name,
              type: model.props.type,
            }) ||
            isSupportedEmailFile({
              name: model.props.name,
              type: model.props.type,
            })) &&
          model.props.size <= maxFileSize,
        action: (model) => {
          const bound = Bound.deserialize(model.props.xywh);
          bound.w = EMBED_CARD_WIDTH.pdf;
          bound.h = EMBED_CARD_HEIGHT.pdf;
          model.store.captureSync();
          model.store.updateBlock(model, {
            embed: true,
            style: "pdf",
            xywh: bound.serialize(),
          });
          model.store.captureSync();
        },
        mount: (anchor, model) =>
          mountPortal(anchor, <AttachmentEmbedPreview model={model} />),
      }));
    },
  };
}
