// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { AIChatBlockModel } from "@myoxus/core/editor/ai/blocks/ai-chat-block/model/ai-chat-model";
import { useLiveData, useService } from "@myoxus/infra";
import { Box } from "@myoxus/ui-facade";
import type {
  AttachmentBlockModel,
  DocMode,
  ImageBlockModel,
} from "@virgultum/editor/model";
import type { BlockComponent, EditorHost } from "@virgultum/editor/std";
import type { BlockModel } from "@virgultum/editor/store";
import { type ReactNode, useCallback } from "react";

import type {
  ActivePeekView,
  DocPeekRef,
  PeekViewModalMode,
} from "../contracts";
import { PeekViewService } from "../service";
import { AIChatBlockPeekView } from "./ai-chat-peek";
import { AttachmentPeekView } from "./attachment-peek";
import {
  AttachmentPeekViewControls,
  DefaultPeekViewControls,
  DocPeekViewControls,
} from "./controls";
import { DocPeekView } from "./doc-preview/doc-peek";
import { DocReadingPreview } from "./doc-preview/doc-reading-preview";
import {
  GenericImagePreviewModal,
  ImagePreviewPeekView,
} from "./image-preview/lightbox";
import { PeekViewModalContainer } from "./modal-shell";

interface ResolvedPeekPresentation {
  readonly mode: PeekViewModalMode;
  readonly dialogFrame: boolean;
  readonly content: ReactNode;
  readonly controls?: ReactNode;
}

function isBlockComponent(value: unknown): value is BlockComponent {
  return (
    typeof value === "object" &&
    value !== null &&
    "model" in value &&
    "host" in value
  );
}

function isBlockModel(value: unknown): value is BlockModel {
  return (
    typeof value === "object" &&
    value !== null &&
    "flavour" in value &&
    "store" in value &&
    "id" in value
  );
}

function extractBlockInfo(element: unknown): {
  readonly model: BlockModel | null;
  readonly host: EditorHost | null;
} {
  if (isBlockComponent(element)) {
    return { model: element.model, host: element.host };
  }
  if (
    typeof element === "object" &&
    element !== null &&
    "model" in element &&
    isBlockModel((element as { model?: unknown }).model)
  ) {
    return { model: (element as { model: BlockModel }).model, host: null };
  }
  if (isBlockModel(element)) {
    return { model: element, host: null };
  }
  return { model: null, host: null };
}

function extractDocRefFromElement(element: unknown): DocPeekRef | null {
  if (element instanceof HTMLElement) {
    const docId =
      element.dataset.docId ??
      element.getAttribute("data-doc-id") ??
      element.closest<HTMLElement>("[data-doc-id]")?.dataset.docId;
    if (docId) return { docId };
  }
  const { model } = extractBlockInfo(element);
  if (
    model &&
    "props" in model &&
    model.props &&
    typeof model.props === "object"
  ) {
    const pageId = (model.props as { pageId?: unknown }).pageId;
    if (typeof pageId === "string" && pageId) {
      return { docId: pageId };
    }
  }
  return null;
}

function resolvePeekPresentation(
  active: ActivePeekView,
  close: () => void,
): ResolvedPeekPresentation | null {
  const { info } = active;

  if ("type" in info && info.type === "custom") {
    return {
      mode: info.mode ?? "fit",
      dialogFrame: true,
      content: info.template,
      controls: info.controls ?? <DefaultPeekViewControls onClose={close} />,
    };
  }

  if ("type" in info && info.type === "image-list") {
    return {
      mode: "full",
      dialogFrame: true,
      content: (
        <GenericImagePreviewModal
          image={info.data.image}
          total={info.data.total}
          onClose={close}
        />
      ),
    };
  }

  const element = "element" in info ? info.element : undefined;
  const { model, host } = extractBlockInfo(element);

  if (model?.flavour === "myoxus:image") {
    const imageModel = model as ImageBlockModel;
    return {
      mode: "full",
      dialogFrame: true,
      content: (
        <ImagePreviewPeekView
          doc={imageModel.store}
          blockId={imageModel.id}
          onClose={close}
        />
      ),
    };
  }

  if (model?.flavour === "myoxus:attachment") {
    const attachmentModel = model as AttachmentBlockModel;
    return {
      mode: "fit",
      dialogFrame: true,
      content: <AttachmentPeekView model={attachmentModel} />,
      controls: (
        <AttachmentPeekViewControls
          docId={attachmentModel.store.id}
          blockId={attachmentModel.id}
          onClose={close}
        />
      ),
    };
  }

  if (model?.flavour === "myoxus:ai-chat" && host) {
    return {
      mode: "fit",
      dialogFrame: true,
      content: (
        <AIChatBlockPeekView model={model as AIChatBlockModel} host={host} />
      ),
      controls: <DefaultPeekViewControls onClose={close} />,
    };
  }

  const docRef: DocPeekRef | null =
    ("docRef" in info ? info.docRef : undefined) ??
    extractDocRefFromElement(element);

  if (!docRef) return null;

  const mode: DocMode | undefined =
    ("mode" in info ? info.mode : undefined) ?? docRef.mode;
  const blockIds =
    ("blockIds" in info ? info.blockIds : undefined) ?? docRef.blockIds;
  const elementIds =
    ("elementIds" in info ? info.elementIds : undefined) ?? docRef.elementIds;
  const purpose = "purpose" in info ? info.purpose : "default";

  if (purpose === "reading") {
    return {
      mode: "fit",
      dialogFrame: true,
      content: (
        <Box h="100%" bg="var(--myoxus-background-primary-color)">
          <DocReadingPreview docId={docRef.docId} attempt={active.id} />
        </Box>
      ),
      controls: (
        <DocPeekViewControls
          docId={docRef.docId}
          mode={mode}
          blockIds={blockIds}
          elementIds={elementIds}
          onClose={close}
        />
      ),
    };
  }

  return {
    mode: "fit",
    dialogFrame: true,
    content: (
      <DocPeekView
        docRef={docRef}
        mode={mode}
        blockIds={blockIds}
        elementIds={elementIds}
      />
    ),
    controls: (
      <DocPeekViewControls
        docId={docRef.docId}
        mode={mode}
        blockIds={blockIds}
        elementIds={elementIds}
        onClose={close}
      />
    ),
  };
}

/**
 * Workspace peek-view host rendering the active document, reading preview,
 * image lightbox, attachment viewer, or AI chat block inside a single portal.
 */
export function PeekViewManagerModal() {
  const peekView = useService(PeekViewService).peekView;
  const active = useLiveData(peekView.active$);
  const visibility = useLiveData(peekView.show$);

  const handleClose = useCallback(() => {
    peekView.close("dismiss");
  }, [peekView]);

  const handleOpenChange = useCallback(
    (nextOpen: boolean) => {
      if (!nextOpen) {
        peekView.close("dismiss");
      }
    },
    [peekView],
  );

  const handleExited = useCallback(() => {
    peekView.clearActive(active?.id);
  }, [active?.id, peekView]);

  if (!active) return null;

  const presentation = resolvePeekPresentation(active, handleClose);
  if (!presentation) return null;

  return (
    <PeekViewModalContainer
      open={Boolean(visibility.value)}
      onOpenChange={handleOpenChange}
      onExited={handleExited}
      mode={presentation.mode}
      dialogFrame={presentation.dialogFrame}
      controls={presentation.controls}
      targetElement={active.targetElement}
    >
      {presentation.content}
    </PeekViewModalContainer>
  );
}
