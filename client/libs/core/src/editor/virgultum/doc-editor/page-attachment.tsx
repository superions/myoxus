// SPDX-License-Identifier: AGPL-3.0-or-later
import { isWorkbookFile } from "@myoxus/core/modules/workbook/preview";
import { useI18n } from "@myoxus/i18n";
import {
  LiveData,
  useFramework,
  useLiveData,
  useServiceOptional,
} from "@myoxus/infra";
import { NavigateContext } from "../../../components/hooks/use-navigate-helper";
import { useSystemOnline } from "../../../components/hooks/use-system-online";
import { showDocxImportNotification } from "../../../desktop/dialogs/import/docx-result";
import { showPptxImportNotification } from "../../../desktop/dialogs/import/pptx-result";
import { DocsService } from "../../../modules/doc/services/docs";
import { PeekViewService } from "../../../modules/peek-view";
import { GuardService } from "../../../modules/permissions";
import { WorkspaceServerService } from "../../../modules/server";
import { WorkbenchService } from "../../../modules/workbench/services/workbench";
import { WorkspaceService } from "../../../modules/workspace";
import {
  isPageConvertibleOfficeFile,
  isSupportedOfficeFile,
  isSupportedPresentationFile,
  isSupportedSmartDropOfficeFile,
  normalizeOfficeFilename,
  normalizePresentationFilename,
} from "./office-block-insert";
import {
  defaultAttachmentProps,
  type AttachmentBlockModel,
  type ImageBlockModel,
} from "@virgultum/core/models";
import { Bound } from "@virgultum/core/primitives/gfx";
import { EMBED_CARD_HEIGHT, EMBED_CARD_WIDTH } from "@virgultum/core/consts";
import { ResourceController } from "@virgultum/core/resource";
import type { EditorSelectionState } from "@virgultum/core/services";
import { formatSize, openSingleFileWith } from "@virgultum/core/utils";
import {
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  lazy,
  Suspense,
  useRef,
  useState,
  type ClipboardEvent,
} from "react";
import { isSupportedEmailFile } from "../../attachment-viewer/attachment-actions";
import {
  TextAttachmentPreview,
  textAttachmentFormat,
} from "../../attachment-viewer/text/text-preview";
import { EditorAttachmentCard } from "../../view-extensions/editor-view/editor-chrome/attachment-card";
import { EditorAttachmentRename } from "../../view-extensions/editor-view/editor-chrome/attachment-rename";
import {
  EditorSelectionToolbar,
  useSelectionToolbarControls,
} from "../../view-extensions/editor-view/editor-chrome/selection-toolbar";
import { attachmentFileLimit } from "../../view-extensions/editor-view/file-size-limit";
import { usePageCaption } from "./page-caption";
import {
  copyOrCutPageBlock,
  deletePageBlock,
  downloadBlobUrl,
  duplicatePageBlock,
  leaveAtomicPageBlock,
  notifyCopied,
  pasteAfterPageBlock,
} from "./page-block-actions";
import { usePageFloatingAnchor } from "./page-floating-anchor";
import { PageCitationBadge } from "./page-block-chrome";
const MediaPreview = lazy(async () => ({
  default: (await import("../../attachment-viewer")).AttachmentEmbedPreview,
}));

export function officeAttachmentConvertState({
  name,
  type,
  readonly,
  storeReadonly,
  workspaceFlavour,
  hasServer,
  online,
  canCreateDoc,
  hasDocsService,
  sourceId,
  needUpload,
  loading,
}: {
  name: string;
  type: string;
  readonly: boolean;
  storeReadonly: boolean;
  workspaceFlavour?: string;
  hasServer: boolean;
  online: boolean;
  canCreateDoc: boolean | undefined;
  hasDocsService: boolean;
  sourceId?: string;
  needUpload: boolean;
  loading: boolean;
}): {
  visible: boolean;
  uploading: boolean;
  enabled: boolean;
} {
  const isConvertible = isSupportedSmartDropOfficeFile({ name, type });
  if (!isConvertible || readonly) {
    return { visible: false, uploading: false, enabled: false };
  }
  const uploading = !sourceId || needUpload || loading;
  const enabled =
    !storeReadonly &&
    workspaceFlavour !== "local" &&
    hasServer &&
    online &&
    canCreateDoc === true &&
    hasDocsService &&
    !uploading;
  return { visible: true, uploading, enabled };
}

export function usePageResource(
  model: AttachmentBlockModel | ImageBlockModel,
  type?: string,
) {
  const [reloadEpoch, setReloadEpoch] = useState(0);
  const resource = useMemo(
    () =>
      new ResourceController(
        model.props.sourceId$,
        model.flavour === "myoxus:image" ? "Image" : "File",
      ).setEngine(model.store.blobSync),
    [model],
  );
  const state = useLiveData(
    useMemo(() => LiveData.fromSignal(resource.resolvedState$), [resource]),
  );
  const source = model.props.sourceId;
  useLayoutEffect(() => {
    // Run `refreshUrlWith` before `subscribe()` so its synchronous state reset
    // does not wipe the immediate `ReplaySubject(1)` upload state emitted on subscribe.
    void resource.refreshUrlWith(type);
    const stop = resource.subscribe();
    return () => {
      stop();
      resource.dispose();
    };
  }, [resource, source, type, reloadEpoch]);
  const refresh = useCallback(() => {
    setReloadEpoch((epoch) => epoch + 1);
  }, []);
  return { resource, state, refresh };
}
export default function PageAttachment({
  model,
  readonly,
  onSingleOfficeFile,
}: {
  model: AttachmentBlockModel;
  readonly: boolean;
  onSingleOfficeFile?: (
    file: File,
    anchorModel: AttachmentBlockModel,
  ) => boolean;
}) {
  const t = useI18n();
  const framework = useFramework();
  const captionEditor = usePageCaption(model, readonly);
  const peekView = useServiceOptional(PeekViewService)?.peekView;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const workspaceServer = useServiceOptional(WorkspaceServerService);
  const server = useLiveData(workspaceServer?.server$);
  const docsService = useServiceOptional(DocsService);
  const guardService = useServiceOptional(GuardService);
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const navigate = useContext(NavigateContext);
  const online = useSystemOnline();
  const canCreateDoc$ = useMemo(
    () => (guardService ? guardService.can$("Workspace_CreateDoc") : undefined),
    [guardService],
  );
  const canCreateDoc = useLiveData(canCreateDoc$);
  useEffect(() => {
    if (
      online &&
      guardService &&
      isSupportedSmartDropOfficeFile({
        name: model.props.name,
        type: model.props.type,
      })
    ) {
      guardService.revalidateWorkspacePermissionIfMissing?.(
        "Workspace_CreateDoc",
      );
    }
  }, [guardService, model.props.name, model.props.type, online]);
  const block = useRef<HTMLDivElement>(null);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const [selected, select] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const [floating, setFloating] = useState<HTMLElement | null>(null);
  const { sourceId, type, embed, name, size, style, footnoteIdentifier } =
    model.props;
  const isPresentation = isSupportedPresentationFile({ name, type });
  const media = isWorkbookFile({ name, type })
    ? "workbook"
    : type === "application/pdf"
      ? "pdf"
      : isSupportedOfficeFile({ name, type })
        ? "office"
        : isPresentation
          ? "presentation"
          : isSupportedEmailFile({ name, type })
            ? "email"
            : type.startsWith("video/")
              ? "video"
              : type.startsWith("audio/")
                ? "audio"
                : type.startsWith("image/")
                  ? "image"
                  : textAttachmentFormat(name, type)
                    ? "text"
                    : undefined;
  const serverPreview =
    media === "office" ||
    media === "presentation" ||
    media === "workbook" ||
    media === "email";
  const { state, resource, refresh } = usePageResource(model, type);
  usePageFloatingAnchor({
    active: selected || renaming,
    reference: block.current,
    anchor,
    floating,
    onDismiss: () => {
      select(false);
      setRenaming(false);
    },
  });
  const focus = () => block.current?.focus({ preventScroll: true });
  const current = () =>
    !readonly &&
    !model.store.readonly &&
    model.store.getModelById(model.id) === model;
  const peek = () => {
    if (
      model.store.getModelById(model.id) !== model ||
      (media !== "pdf" && !serverPreview) ||
      !peekView
    ) {
      return;
    }
    const element = model.store.getBlock(model.id);
    if (element) void peekView.open({ element }).catch(console.error);
  };
  const replaceFile = () => {
    void (async () => {
      const file = await openSingleFileWith();
      if (!file || !current()) return;
      if (file.size > attachmentFileLimit.maxFileSize) {
        attachmentFileLimit.onOverFileSize();
        return;
      }
      const nextSourceId = await model.store.blobSync.set(file);
      if (!current()) return;
      const nextType = file.type || "application/octet-stream";
      const sameResource =
        nextSourceId === model.props.sourceId && nextType === model.props.type;
      const currentStyle = model.props.style as string | undefined;
      const resetCardStyle =
        Boolean(model.props.embed) ||
        currentStyle === "pdf" ||
        currentStyle === "video";
      model.store.captureSync();
      if (resetCardStyle) {
        const style = defaultAttachmentProps.style!;
        const bounds = Bound.deserialize(model.xywh);
        bounds.w = EMBED_CARD_WIDTH[style];
        bounds.h = EMBED_CARD_HEIGHT[style];
        model.store.updateBlock(model, {
          name: file.name,
          size: file.size,
          type: nextType,
          sourceId: nextSourceId,
          embed: false,
          style,
          xywh: bounds.serialize(),
        });
      } else {
        model.store.updateBlock(model, {
          name: file.name,
          size: file.size,
          type: nextType,
          sourceId: nextSourceId,
          embed: false,
        });
      }
      model.store.captureSync();
      if (sameResource) {
        refresh();
      }
    })().catch(console.error);
  };
  const dotIndex = name.lastIndexOf(".");
  const baseName = dotIndex > 0 ? name.slice(0, dotIndex) : name;
  const extension = dotIndex > 0 ? name.slice(dotIndex) : "";
  const convertState = officeAttachmentConvertState({
    name,
    type,
    readonly,
    storeReadonly: model.store.readonly,
    workspaceFlavour: workspace?.flavour,
    hasServer: Boolean(server),
    online,
    canCreateDoc,
    hasDocsService: Boolean(docsService),
    sourceId,
    needUpload: state.needUpload,
    loading: state.loading,
  });
  const isOfficeAttachment = convertState.visible;
  const convertUploading = convertState.uploading;
  const convertAllowed = convertState.enabled;
  const canConvertOfficeToPage =
    isOfficeAttachment &&
    !isPresentation &&
    isPageConvertibleOfficeFile({ name, type });
  const canEmbedServerPreview =
    media !== "office" || isPageConvertibleOfficeFile({ name, type });
  const declaredOfficeMime =
    model.props.type && model.props.type !== "application/octet-stream"
      ? model.props.type
      : undefined;
  const rawStoreId =
    typeof model.store?.id === "string" ? model.store.id.trim() : "";
  const storeWorkspaceId = (
    model.store as { workspace?: { id?: string } } | undefined
  )?.workspace?.id;
  const sourceDocId =
    rawStoreId.length > 0 &&
    !rawStoreId.startsWith("db$") &&
    Boolean(workspace?.id) &&
    storeWorkspaceId === workspace?.id &&
    (!docsService?.list?.doc$ ||
      Boolean(docsService.list.doc$(rawStoreId).value))
      ? rawStoreId
      : undefined;
  const triggerOfficeConvert = (mode: "text_doc" | "page") => {
    if (!convertAllowed || !docsService || !sourceId) return;
    const origin = workbench?.location$?.value?.pathname ?? "/";
    const originView = workbench?.activeView$?.value;
    const jump = (workspaceId: string, docId: string) => {
      if (navigate) {
        void navigate(`/workspace/${workspaceId}/${docId}`);
      } else {
        workbench?.open(`/${docId}`);
      }
    };
    const existingAttempt = docsService.docxImport$?.value ?? null;
    if (
      existingAttempt?.status === "selecting" ||
      existingAttempt?.status === "importing" ||
      (existingAttempt?.status === "error" &&
        existingAttempt.reason === "unknown")
    ) {
      if (docsService.docxImport$) {
        showDocxImportNotification(docsService, jump);
      }
      select(false);
      return;
    }
    const priorAttemptId = existingAttempt?.attemptId;
    const request = docsService.convertBlobToDoc({
      blobKey: sourceId,
      filename: normalizeOfficeFilename(name, model.props.type),
      origin,
      mode,
      ...(mode === "text_doc" && declaredOfficeMime
        ? { declaredMime: declaredOfficeMime }
        : {}),
      ...(mode === "text_doc" && sourceDocId ? { sourceDocId } : {}),
    });
    if (docsService.docxImport$) {
      showDocxImportNotification(docsService, jump);
    }
    select(false);
    void request.then((result) => {
      if (
        mountedRef.current &&
        result &&
        result.attemptId !== priorAttemptId &&
        result.status === "complete" &&
        result.ready &&
        !result.detached &&
        workbench?.activeView$?.value === originView &&
        (workbench?.location$?.value?.pathname ?? "/") === origin
      ) {
        jump(result.workspaceId, result.id);
      }
    });
  };
  const snapshot: EditorSelectionState = {
    open: selected && !renaming && !readonly,
    key: model.id,
    placement: "top",
    more: [
      ...(canConvertOfficeToPage && !readonly
        ? [
            {
              id: "convert-to-page",
              label: convertUploading
                ? t["com.myoxus.office.convert-to-page.uploading"]()
                : t["com.myoxus.office.preview.edit-as-page"](),
              icon: "FileTextIcon" as const,
              disabled: !convertAllowed,
              run: () => triggerOfficeConvert("page"),
            },
          ]
        : []),
      {
        id: "copy",
        label: t["Copy"](),
        icon: "CopyIcon",
        disabled: false,
        run: () => {
          const abort = new AbortController();
          void copyOrCutPageBlock(model, "copy", framework, abort.signal)
            .then(() => notifyCopied(t["Copied to clipboard"]()))
            .catch(console.error);
          select(false);
        },
      },
      {
        id: "duplicate",
        label: t["com.myoxus.editor.keyboard.duplicate"](),
        icon: "DuplicateIcon",
        disabled: false,
        run: () => {
          duplicatePageBlock(model);
          select(false);
        },
      },
      {
        id: "delete",
        label: t["Delete"](),
        icon: "DeleteIcon",
        variant: "destructive",
        disabled: false,
        run: () => {
          deletePageBlock(model);
          select(false);
        },
      },
    ],
    primary: [
      {
        id: "a.rename",
        label: t.Rename(),
        icon: "EditIcon",
        disabled: false,
        run: () => setRenaming(true),
      },
      {
        id: "b.conversions",
        label: t["com.myoxus.keyboardShortcuts.switch"](),
        disabled: false,
        control: {
          type: "choice",
          value: embed ? "embed" : "card",
          options: [
            {
              value: "card",
              label: t["com.myoxus.editor.toolbar.card-view"](),
              disabled: !embed,
            },
            {
              value: "embed",
              label: t["com.myoxus.editor.toolbar.embed-view"](),
              disabled:
                !!embed ||
                !media ||
                !canEmbedServerPreview ||
                (serverPreview
                  ? !sourceId ||
                    state.needUpload ||
                    state.loading ||
                    Boolean(state.error)
                  : !state.url || state.state !== "none") ||
                size > attachmentFileLimit.maxFileSize,
            },
          ],
          change(value) {
            if (!current() || (value !== "card" && value !== "embed")) return;
            if (
              value === "embed" &&
              (!media ||
                !canEmbedServerPreview ||
                (serverPreview
                  ? !model.props.sourceId ||
                    state.needUpload ||
                    state.loading ||
                    Boolean(state.error)
                  : !resource.blobUrl$.peek()) ||
                model.props.size > attachmentFileLimit.maxFileSize)
            )
              return;
            model.store.captureSync();
            if (
              value === "embed" &&
              (media === "pdf" || media === "video" || serverPreview)
            ) {
              const style = serverPreview ? "pdf" : media;
              const bounds = Bound.deserialize(model.xywh);
              bounds.w = EMBED_CARD_WIDTH[style];
              bounds.h = EMBED_CARD_HEIGHT[style];
              model.store.updateBlock(model, {
                embed: true,
                style,
                xywh: bounds.serialize(),
              });
            } else if (value === "embed")
              model.store.updateBlock(model, { embed: true });
            else {
              const style = defaultAttachmentProps.style!;
              const bounds = Bound.deserialize(model.xywh);
              bounds.w = EMBED_CARD_WIDTH[style];
              bounds.h = EMBED_CARD_HEIGHT[style];
              model.store.updateBlock(model, {
                style,
                embed: false,
                xywh: bounds.serialize(),
              });
            }
            model.store.captureSync();
            queueMicrotask(focus);
          },
        },
      },
      ...((media === "workbook" || media === "email") && peekView && !embed
        ? [
            {
              id: "b.preview",
              label: t["com.myoxus.office.preview.open"](),
              icon: "CenterPeekIcon" as const,
              disabled:
                !sourceId ||
                state.needUpload ||
                state.loading ||
                Boolean(state.error),
              run: peek,
            },
          ]
        : []),
      ...(isOfficeAttachment && !readonly
        ? [
            {
              id: "b.convert",
              label: convertUploading
                ? t["com.myoxus.office.convert-to-page.uploading"]()
                : isPresentation
                  ? t["com.myoxus.pptx.convert-to-presentation"]()
                  : t["com.myoxus.office.convert-to-text-doc"](),
              icon: "FileTextIcon" as const,
              disabled: !convertAllowed,
              run: () => {
                if (!convertAllowed || !docsService || !sourceId) return;
                if (isPresentation) {
                  const origin = workbench?.location$.value.pathname ?? "/";
                  const jump = (workspaceId: string, docId: string) => {
                    if (navigate) {
                      void navigate(`/workspace/${workspaceId}/${docId}`);
                    } else {
                      workbench?.open(`/${docId}`);
                    }
                  };
                  void docsService.convertPptxBlobToDoc({
                    blobKey: sourceId,
                    filename: normalizePresentationFilename(
                      name,
                      model.props.type,
                    ),
                    origin,
                  });
                  showPptxImportNotification(docsService, jump);
                  select(false);
                } else {
                  triggerOfficeConvert("text_doc");
                }
              },
            },
          ]
        : []),
      {
        id: "c.replace",
        label: t["com.myoxus.editor.toolbar.replace-attachment"](),
        icon: "ReplaceIcon",
        disabled: false,
        run: replaceFile,
      },
      {
        id: "d.download",
        label: t["com.myoxus.attachment.download"](),
        icon: "DownloadIcon",
        disabled: !state.url,
        run: () => {
          const url = resource.blobUrl$.peek();
          if (!url || model.props.sourceId !== sourceId) return;
          downloadBlobUrl(url, model.props.name);
        },
      },
      {
        id: "e.caption",
        label: t["com.myoxus.editor.toolbar.caption"](),
        icon: "CaptionIcon",
        disabled: false,
        run: captionEditor.show,
      },
    ],
  };
  const clipboard = (e: ClipboardEvent, action: "copy" | "cut" | "paste") => {
    if (
      document.activeElement !== block.current ||
      !document.getSelection()?.isCollapsed
    )
      return;
    e.preventDefault();
    if (action === "paste") {
      if (current()) {
        const files = e.clipboardData?.files;
        if (
          files?.length === 1 &&
          isSupportedSmartDropOfficeFile(files[0]) &&
          onSingleOfficeFile?.(files[0], model)
        ) {
          return;
        }
        void pasteAfterPageBlock(model, e.clipboardData).catch(console.error);
      }
      return;
    }
    if (action === "copy" || current()) {
      const abort = new AbortController();
      void copyOrCutPageBlock(model, action, framework, abort.signal).catch(
        console.error,
      );
    }
  };
  const toolbarControls = useSelectionToolbarControls(snapshot, {
    setAnchor,
    setFloating,
    dismiss: () => select(false),
    activate: focus,
  });
  return (
    <div
      data-page-attachment={model.id}
      data-block-id={model.id}
      contentEditable={false}
      ref={block}
      tabIndex={-1}
      onClick={(e) => {
        const isReadonly = readonly || model.store.readonly;
        if (!isReadonly) select(true);
        if (!(
          e.target instanceof Element &&
          e.target.closest("button,input,select,a,video,audio")
        )) {
          if (e.shiftKey) peek();
          else if (!isReadonly) focus();
        }
      }}
      onDoubleClick={(e) => {
        if (!(
          e.target instanceof Element &&
          e.target.closest("button,input,select,a,video,audio")
        ))
          peek();
      }}
      onKeyDown={(e) => {
        if (e.target !== block.current || !current()) return;
        if (
          (e.ctrlKey || e.metaKey) &&
          ["z", "y"].includes(e.key.toLowerCase())
        ) {
          e.preventDefault();
          e.key.toLowerCase() === "y" || e.shiftKey
            ? model.store.redo()
            : model.store.undo();
        } else if (
          ["Delete", "Backspace", "Enter", "ArrowDown", "ArrowUp"].includes(
            e.key,
          )
        ) {
          e.preventDefault();
          leaveAtomicPageBlock(
            block.current?.closest<HTMLElement>("[data-page-renderer]") ?? null,
            model,
            e.key === "ArrowUp" || e.key === "Backspace" ? -1 : 1,
            e.key === "Delete" || e.key === "Backspace",
            e.key === "Enter",
          );
        }
      }}
      onCopy={(e) => clipboard(e, "copy")}
      onCut={(e) => clipboard(e, "cut")}
      onPaste={(e) => clipboard(e, "paste")}
    >
      <PageCitationBadge identifier={footnoteIdentifier} />
      {embed &&
      media &&
      canEmbedServerPreview &&
      size <= attachmentFileLimit.maxFileSize &&
      !state.error &&
      (serverPreview
        ? Boolean(sourceId) && !state.needUpload
        : Boolean(state.url)) ? (
        serverPreview ? (
          <Suspense fallback={null}>
            <MediaPreview key={sourceId} model={model} />
          </Suspense>
        ) : media === "text" && state.url ? (
          <TextAttachmentPreview model={model} blobUrl={state.url} />
        ) : media === "video" && state.url ? (
          <video key={sourceId} src={state.url} controls aria-label={name} />
        ) : media === "image" && state.url ? (
          <img key={sourceId} src={state.url} alt={name} />
        ) : (
          <Suspense fallback={null}>
            <MediaPreview key={sourceId} model={model} />
          </Suspense>
        )
      ) : (
        <EditorAttachmentCard
          controls={{
            inSurface: false,
            selected: !readonly && selected,
            title: name,
            description:
              (state.error && resource.state$.peek().errorMessage) ||
              formatSize(size) ||
              "",
            fileType: name.split(".").pop() ?? "",
            loading: state.loading,
            error: state.error,
            vertical: style === "cubeThick",
            action:
              state.state === "error:oversize"
                ? readonly
                  ? undefined
                  : { kind: "limit", run: attachmentFileLimit.onOverFileSize }
                : state.error
                  ? {
                      kind: state.needUpload ? "retry" : "reload",
                      run: () => {
                        if (state.needUpload) {
                          if (current())
                            void resource.upload().catch(console.error);
                        } else refresh();
                      },
                    }
                  : undefined,
          }}
        />
      )}
      {captionEditor.field}
      {selected && !renaming && !readonly && (
        <EditorSelectionToolbar controls={toolbarControls} />
      )}
      {renaming && !readonly && (
        <EditorAttachmentRename
          controls={{
            name: baseName,
            extension,
            setAnchor,
            confirm: (next) => {
              const trimmed = next.trim();
              if (trimmed && current()) {
                model.store.captureSync();
                model.store.updateBlock(model, {
                  name: `${trimmed}${extension}`,
                });
                model.store.captureSync();
              }
              setRenaming(false);
              focus();
            },
            close: () => {
              setRenaming(false);
              focus();
            },
          }}
        />
      )}
    </div>
  );
}
