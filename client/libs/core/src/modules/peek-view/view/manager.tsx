// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { AIChatBlockModel } from "@myoxus/core/editor/ai/blocks/ai-chat-block/model/ai-chat-model";
import { useLiveData, useService } from "@myoxus/infra";
import type { SurfaceRefBlockComponent } from "@virgultum/editor/blocks/surface-ref";
import type { MyoxusReference } from "@virgultum/editor/inlines/reference";
import type {
  AttachmentBlockModel,
  DocMode,
  EmbedLinkedDocModel,
  EmbedSyncedDocModel,
  ImageBlockModel,
  SurfaceRefBlockModel,
} from "@virgultum/editor/model";
import {
  type BlockComponent,
  type EditorHost,
  isBlockComponent as isVirgultumBlockComponent,
} from "@virgultum/editor/std";
import type { BlockModel } from "@virgultum/editor/store";
import { type ReactNode, useCallback, useEffect } from "react";

import { resolveLinkToDoc } from "../../navigation";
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
import {
  GenericImagePreviewModal,
  ImagePreviewPeekView,
} from "./image-preview/lightbox";
import { PeekViewModalContainer } from "./modal-shell";

interface ResolvedPeekPresentation {
  readonly mode: PeekViewModalMode;
  readonly dialogFrame: boolean;
  readonly focusCloseOnOpen: boolean;
  readonly content: ReactNode;
  readonly controls?: ReactNode;
}

function isBlockComponentLike(value: unknown): value is BlockComponent {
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
  if (isBlockComponentLike(element)) {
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

export function extractDocRefFromElement(element: unknown): DocPeekRef | null {
  if (
    element instanceof HTMLElement &&
    element.localName === "myoxus-reference"
  ) {
    const referenceInfo = (element as MyoxusReference).referenceInfo;
    if (referenceInfo?.pageId) {
      const { pageId: docId, workspaceId, params } = referenceInfo;
      return { docId, workspaceId, ...params };
    }
  }

  const { model } = extractBlockInfo(element);
  if (model) {
    if (
      model.flavour === "myoxus:embed-linked-doc" ||
      model.flavour === "myoxus:embed-synced-doc"
    ) {
      const {
        pageId: docId,
        workspaceId,
        params,
      } = (model as EmbedLinkedDocModel | EmbedSyncedDocModel).props;
      if (docId) {
        return { docId, workspaceId, ...params };
      }
    }

    if (model.flavour === "myoxus:surface-ref") {
      const refModel = (element as SurfaceRefBlockComponent)?.referenceModel;
      if (refModel) {
        const docId =
          "store" in refModel ? refModel.store.id : refModel.surface.store.id;
        return {
          docId,
          workspaceId: (model as SurfaceRefBlockModel).props.workspaceId,
          mode: "edgeless",
          xywh: refModel.xywh,
        };
      }
    }

    if ("props" in model && model.props && typeof model.props === "object") {
      const props = model.props as {
        pageId?: unknown;
        workspaceId?: unknown;
        params?: Partial<DocPeekRef>;
      };
      if (typeof props.pageId === "string" && props.pageId) {
        return {
          docId: props.pageId,
          workspaceId:
            typeof props.workspaceId === "string"
              ? props.workspaceId
              : undefined,
          ...props.params,
        };
      }
    }
  }

  if (element instanceof HTMLAnchorElement) {
    const resolved = resolveLinkToDoc(element.href);
    if (resolved) {
      return resolved;
    }
  }

  if (element instanceof HTMLElement) {
    const anchor = element.closest("a");
    if (anchor instanceof HTMLAnchorElement) {
      const resolved = resolveLinkToDoc(anchor.href);
      if (resolved) {
        return resolved;
      }
    }
    const docHolder = element.closest<HTMLElement>("[data-doc-id]");
    const docId =
      element.dataset.docId ??
      element.getAttribute("data-doc-id") ??
      docHolder?.dataset.docId;
    if (docId) {
      const workspaceId =
        element.dataset.workspaceId ??
        element.getAttribute("data-workspace-id") ??
        docHolder?.dataset.workspaceId;
      return workspaceId ? { docId, workspaceId } : { docId };
    }
  }

  return null;
}

export function resolvePeekPresentation(
  active: ActivePeekView,
  close: () => void,
): ResolvedPeekPresentation | null {
  const { info } = active;

  if ("type" in info && info.type === "custom") {
    return {
      mode: info.mode ?? "fit",
      dialogFrame: true,
      focusCloseOnOpen: false,
      content: info.template,
      controls: info.controls ?? <DefaultPeekViewControls onClose={close} />,
    };
  }

  if ("type" in info && info.type === "image-list") {
    return {
      mode: "full",
      dialogFrame: false,
      focusCloseOnOpen: false,
      content: (
        <GenericImagePreviewModal
          image={info.data.image}
          total={info.data.total}
          onClose={close}
        />
      ),
    };
  }

  // Explicit reading peeks win over anchor/element resolution so reading a
  // focused card always opens the read-only snapshot reader.
  const purpose = "purpose" in info ? info.purpose : "default";
  if (purpose === "reading" && "docRef" in info && info.docRef) {
    const readingRef = info.docRef;
    const mode: DocMode | undefined =
      ("mode" in info ? info.mode : undefined) ?? readingRef.mode;
    const blockIds =
      ("blockIds" in info ? info.blockIds : undefined) ?? readingRef.blockIds;
    const elementIds =
      ("elementIds" in info ? info.elementIds : undefined) ??
      readingRef.elementIds;
    return {
      mode: "fit",
      dialogFrame: true,
      focusCloseOnOpen: true,
      content: (
        <DocPeekView
          docRef={readingRef}
          mode={mode}
          blockIds={blockIds}
          elementIds={elementIds}
          reading
          attempt={active.id}
        />
      ),
      controls: (
        <DocPeekViewControls
          docId={readingRef.docId}
          docRef={readingRef}
          mode={mode}
          blockIds={blockIds}
          elementIds={elementIds}
          reading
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
      dialogFrame: false,
      focusCloseOnOpen: false,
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
      focusCloseOnOpen: false,
      content: (
        <AttachmentPeekView key={attachmentModel.id} model={attachmentModel} />
      ),
      controls: (
        <AttachmentPeekViewControls
          docId={attachmentModel.store.id}
          blockId={attachmentModel.id}
          filetype={attachmentModel.props.type}
          onClose={close}
        />
      ),
    };
  }

  if (model?.flavour === "myoxus:embed-ai-chat" && host) {
    return {
      mode: "fit",
      dialogFrame: true,
      focusCloseOnOpen: false,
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
  const xywh = ("xywh" in info ? info.xywh : undefined) ?? docRef.xywh;

  return {
    mode: "fit",
    dialogFrame: true,
    focusCloseOnOpen: false,
    content: (
      <DocPeekView
        docRef={docRef}
        mode={mode}
        blockIds={blockIds}
        elementIds={elementIds}
        xywh={xywh}
      />
    ),
    controls: (
      <DocPeekViewControls
        docId={docRef.docId}
        docRef={docRef}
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
 * image lightbox, attachment viewer, or AI chat block inside a single Mantine
 * modal frame.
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

  useEffect(() => {
    const subscription = peekView.show$.subscribe(() => {
      const source =
        active && "element" in active.info ? active.info.element : undefined;
      if (
        source &&
        (isVirgultumBlockComponent(source) ||
          (isBlockComponentLike(source) &&
            typeof (source as { requestUpdate?: unknown }).requestUpdate ===
              "function"))
      ) {
        (source as BlockComponent).requestUpdate();
      }
    });
    return () => {
      subscription.unsubscribe();
    };
  }, [active, peekView]);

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
      focusCloseOnOpen={presentation.focusCloseOnOpen}
      controls={presentation.controls}
      targetElement={active.targetElement}
    >
      {presentation.content}
    </PeekViewModalContainer>
  );
}
