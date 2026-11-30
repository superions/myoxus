// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  CommentPageSurface,
  type CommentPageSurfaceHandle,
} from "@myoxus/core/editor/virgultum/doc-editor/comment-page-surface";
import { SnapshotHelper } from "@myoxus/core/modules/comment/services/snapshot-helper";
import type { CommentAttachment } from "@myoxus/core/modules/comment/types";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { downloadResourceWithUrl } from "@myoxus/core/utils/resource";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowUpBigIcon,
  AtSignIcon,
  AttachmentIcon,
  BoldIcon,
  CloseIcon,
  CodeIcon,
  ItalicIcon,
  LinkIcon,
  ResetIcon,
  StrikeThroughIcon,
  UnderLineIcon,
} from "@myoxus/icons/react";
import { useService } from "@myoxus/infra";
import {
  Box,
  Dropzone,
  Group,
  IconButton,
  MediaPreviewFrame,
  MediaPreviewIcon,
  MediaPreviewImage,
  MyoxusText,
  notify,
  Stack,
  SurfaceListAction,
} from "@myoxus/ui-facade";
import { formatByteSize } from "@virgultum/core/primitives/utils";
import { getAttachmentFileIconRC } from "@virgultum/editor/components/icons";
import { type DocSnapshot, nanoid, type Store } from "@virgultum/editor/store";
import { isValidUrl, openFilesWith } from "@virgultum/editor/shared/utils";
import {
  type ClipboardEvent,
  forwardRef,
  type KeyboardEvent,
  type MouseEvent,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";

import { bindFloatingAnchor } from "@myoxus/core/editor/virgultum/doc-editor/page-floating-anchor";
import { EditorLinkEditor } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/link-editor";

const MAX_ATTACHMENT_COUNT = 10;

const INTERACTIVE_OR_CONTENT_SELECTOR =
  '[data-page-body], [data-page-code], [data-page-equation], button, a, input, textarea, [role="button"], [role="toolbar"], [role="dialog"]';

interface AttachmentUploadEntry {
  readonly id: string;
  readonly file: File;
  readonly localUrl?: string;
  readonly status: "uploading" | "failed";
}

export interface CommentEditorProps {
  readonly doc?: Store;
  readonly defaultSnapshot?: DocSnapshot;
  readonly readonly?: boolean;
  readonly autoFocus?: boolean;
  readonly attachments?: CommentAttachment[];
  readonly onAttachmentsChange?: (attachments: CommentAttachment[]) => void;
  readonly uploadCommentAttachment?: (
    attachmentId: string,
    file: File,
  ) => Promise<string>;
  readonly onChange?: (snapshot: DocSnapshot) => void;
  readonly onCommit?: () => void;
  readonly onCancel?: () => void;
}

export interface CommentEditorRef {
  readonly getSnapshot: () => DocSnapshot | undefined;
  readonly focus: () => void;
}

function isImageAttachment(attachment: CommentAttachment): boolean {
  if (attachment.mimeType?.startsWith("image/")) return true;
  const name = (attachment.filename ?? "").toLowerCase();
  return /\.(png|jpe?g|gif|webp|svg|avif|bmp)$/.test(name);
}

function useResolvedCommentStore(
  snapshotHelper: SnapshotHelper,
  providedDoc: Store | undefined,
  defaultSnapshot: DocSnapshot | undefined,
  readonly: boolean,
): Store | null {
  const [resolved, setResolved] = useState<Store | null>(providedDoc ?? null);
  const readonlyRef = useRef(readonly);
  readonlyRef.current = readonly;

  useEffect(() => {
    if (providedDoc) {
      setResolved(providedDoc);
      return;
    }
    if (!defaultSnapshot) {
      setResolved(null);
      return;
    }

    let cancelled = false;
    void snapshotHelper
      .createStore(defaultSnapshot)
      .then((store) => {
        if (!cancelled) {
          if (store) {
            store.readonly = readonlyRef.current;
          }
          setResolved(store ?? null);
        }
      })
      .catch((error) => {
        console.error("Failed to hydrate comment snapshot", error);
        if (!cancelled) {
          setResolved(null);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [defaultSnapshot, providedDoc, snapshotHelper]);

  useEffect(() => {
    if (!providedDoc && resolved) {
      resolved.readonly = readonly;
    }
  }, [providedDoc, readonly, resolved]);

  return resolved;
}

/**
 * Cleanroom AGPL comment composer and read-only renderer built on
 * `CommentPageSurface` (direct Virgultum `Store` editing without Lit
 * `<editor-host>`), Mantine formatting actions, and `Dropzone` attachment
 * uploads.
 */
export const CommentEditor = forwardRef<CommentEditorRef, CommentEditorProps>(
  function CommentEditor(
    {
      doc: providedDoc,
      defaultSnapshot,
      readonly = false,
      autoFocus = false,
      attachments = [],
      onAttachmentsChange,
      uploadCommentAttachment,
      onChange,
      onCommit,
      onCancel,
    },
    ref,
  ) {
    const t = useI18n();
    const snapshotHelper = useService(SnapshotHelper);
    const peekView = useService(PeekViewService)?.peekView;
    const activeDoc = useResolvedCommentStore(
      snapshotHelper,
      providedDoc,
      defaultSnapshot,
      readonly,
    );

    const composerRootRef = useRef<HTMLDivElement | null>(null);
    const surfaceRef = useRef<CommentPageSurfaceHandle | null>(null);
    const [empty, setEmpty] = useState<boolean>(() =>
      activeDoc ? snapshotHelper.isDocEmpty(activeDoc) : true,
    );
    const [mentionPickerOpen, setMentionPickerOpen] = useState(false);
    const [linkPopoverOpen, setLinkPopoverOpen] = useState(false);
    const [linkInitialText, setLinkInitialText] = useState("");
    const [uploadEntries, setUploadEntries] = useState<
      Record<string, AttachmentUploadEntry>
    >({});

    const attachmentsRef = useRef(attachments);
    attachmentsRef.current = attachments;
    const onAttachmentsChangeRef = useRef(onAttachmentsChange);
    onAttachmentsChangeRef.current = onAttachmentsChange;
    const onChangeRef = useRef(onChange);
    onChangeRef.current = onChange;
    const pendingBlobUrlsRef = useRef<Map<string, string>>(new Map());
    const mountedRef = useRef(true);

    useEffect(() => {
      mountedRef.current = true;
      const pendingUrls = pendingBlobUrlsRef.current;
      return () => {
        mountedRef.current = false;
        for (const blobUrl of pendingUrls.values()) {
          URL.revokeObjectURL(blobUrl);
        }
        pendingUrls.clear();
      };
    }, []);

    useEffect(() => {
      setEmpty(activeDoc ? snapshotHelper.isDocEmpty(activeDoc) : true);
    }, [activeDoc, snapshotHelper]);

    useEffect(() => {
      if (!autoFocus || readonly || !activeDoc) return;
      const raf = requestAnimationFrame(() => {
        composerRootRef.current?.scrollIntoView?.({ block: "nearest" });
        surfaceRef.current?.focusLastTextEnd();
      });
      return () => cancelAnimationFrame(raf);
    }, [activeDoc, autoFocus, readonly]);

    const handleContentChange = useCallback(() => {
      if (!activeDoc) {
        setEmpty(true);
        return;
      }
      setEmpty(snapshotHelper.isDocEmpty(activeDoc));
      if (onChangeRef.current) {
        const snapshot = snapshotHelper.getSnapshot(activeDoc);
        if (snapshot) {
          onChangeRef.current(snapshot);
        }
      }
    }, [activeDoc, snapshotHelper]);

    useImperativeHandle(
      ref,
      () => ({
        getSnapshot: () =>
          activeDoc ? snapshotHelper.getSnapshot(activeDoc) : undefined,
        focus: () => {
          surfaceRef.current?.focusLastTextEnd();
        },
      }),
      [activeDoc, snapshotHelper],
    );

    const revokeAttachmentPreview = useCallback((id: string) => {
      const existingUrl = pendingBlobUrlsRef.current.get(id);
      if (existingUrl) {
        URL.revokeObjectURL(existingUrl);
        pendingBlobUrlsRef.current.delete(id);
      }
    }, []);

    const startFileUpload = useCallback(
      (attachmentId: string, file: File) => {
        if (!uploadCommentAttachment) return;
        setUploadEntries((prev) => ({
          ...prev,
          [attachmentId]: {
            id: attachmentId,
            file,
            localUrl: pendingBlobUrlsRef.current.get(attachmentId),
            status: "uploading",
          },
        }));

        void uploadCommentAttachment(attachmentId, file)
          .then((remoteUrl) => {
            if (!mountedRef.current) return;
            revokeAttachmentPreview(attachmentId);
            setUploadEntries((prev) => {
              const next = { ...prev };
              delete next[attachmentId];
              return next;
            });
            const updated = attachmentsRef.current.map((item) =>
              item.id === attachmentId ? { ...item, url: remoteUrl } : item,
            );
            attachmentsRef.current = updated;
            onAttachmentsChangeRef.current?.(updated);
          })
          .catch(() => {
            if (!mountedRef.current) return;
            setUploadEntries((prev) => ({
              ...prev,
              [attachmentId]: {
                id: attachmentId,
                file,
                localUrl: pendingBlobUrlsRef.current.get(attachmentId),
                status: "failed",
              },
            }));
            notify.error({
              title: t["com.myoxus.comment.attachment.upload-failed"](),
              message:
                t["com.myoxus.comment.attachment.upload-failed-description"](),
            });
          });
      },
      [revokeAttachmentPreview, t, uploadCommentAttachment],
    );

    const enqueueFiles = useCallback(
      (files: File[]) => {
        if (readonly || !uploadCommentAttachment || files.length === 0) return;
        const current = attachmentsRef.current;
        const remainingSlots = MAX_ATTACHMENT_COUNT - current.length;
        if (remainingSlots <= 0) return;

        const accepted = files.slice(0, remainingSlots);
        const createdAttachments: CommentAttachment[] = [];
        const queuedUploads: Array<{ id: string; file: File }> = [];

        for (const file of accepted) {
          const id = nanoid();
          if (file.type.startsWith("image/")) {
            const localUrl = URL.createObjectURL(file);
            pendingBlobUrlsRef.current.set(id, localUrl);
          }
          createdAttachments.push({
            id,
            filename: file.name,
            mimeType: file.type,
            size: file.size,
          });
          queuedUploads.push({ id, file });
        }

        const merged = [...current, ...createdAttachments];
        attachmentsRef.current = merged;
        onAttachmentsChangeRef.current?.(merged);

        for (const entry of queuedUploads) {
          startFileUpload(entry.id, entry.file);
        }
      },
      [readonly, startFileUpload, uploadCommentAttachment],
    );

    const removeAttachment = useCallback(
      (id: string) => {
        revokeAttachmentPreview(id);
        setUploadEntries((prev) => {
          const next = { ...prev };
          delete next[id];
          return next;
        });
        const nextList = attachmentsRef.current.filter(
          (item) => item.id !== id,
        );
        attachmentsRef.current = nextList;
        onAttachmentsChangeRef.current?.(nextList);
      },
      [revokeAttachmentPreview],
    );

    const pickAttachmentFiles = useCallback(async () => {
      if (readonly || attachmentsRef.current.length >= MAX_ATTACHMENT_COUNT) {
        return;
      }
      const selected = await openFilesWith();
      if (selected?.length) {
        enqueueFiles(selected);
      }
    }, [enqueueFiles, readonly]);

    const handlePaste = useCallback(
      (event: ClipboardEvent<HTMLDivElement>) => {
        if (readonly) return;
        const files = Array.from(event.clipboardData?.files ?? []);
        if (files.length === 0) return;
        event.preventDefault();
        event.stopPropagation();
        enqueueFiles(files);
      },
      [enqueueFiles, readonly],
    );

    const uploadingCount = Object.values(uploadEntries).filter(
      (entry) => entry.status === "uploading",
    ).length;
    const failedCount = Object.values(uploadEntries).filter(
      (entry) => entry.status === "failed",
    ).length;
    const hasUploadedAttachments = attachments.some((item) =>
      Boolean(item.url),
    );
    const submitDisabled =
      uploadingCount > 0 ||
      failedCount > 0 ||
      (empty && !hasUploadedAttachments);

    const handleCommit = useCallback(() => {
      if (submitDisabled) return;
      onCommit?.();
    }, [onCommit, submitDisabled]);

    const handleKeyDown = useCallback(
      (event: KeyboardEvent<HTMLDivElement>) => {
        if (readonly) return;
        if (event.key === "Escape") {
          if (
            mentionPickerOpen ||
            linkPopoverOpen ||
            surfaceRef.current?.isMentionPickerOpen()
          ) {
            return;
          }
          event.preventDefault();
          event.stopPropagation();
          event.nativeEvent.stopPropagation();
          onCancel?.();
          return;
        }
        if (event.key !== "Enter") return;

        const target = event.target as HTMLElement | null;
        // Scope bare Enter-to-submit strictly to the editable comment body so
        // toolbar and attachment buttons retain native keyboard activation.
        if (
          !target?.closest("[data-page-body]") ||
          target.closest(
            "[data-page-code], textarea, input, button, a, [role='button']",
          )
        ) {
          return;
        }

        const isBareEnter =
          !event.shiftKey &&
          !event.metaKey &&
          !event.ctrlKey &&
          !event.altKey &&
          !event.nativeEvent.isComposing &&
          !surfaceRef.current?.isComposing() &&
          !mentionPickerOpen &&
          !surfaceRef.current?.isMentionPickerOpen();

        if (isBareEnter) {
          event.preventDefault();
          event.stopPropagation();
          handleCommit();
        }
      },
      [handleCommit, linkPopoverOpen, mentionPickerOpen, onCancel, readonly],
    );

    const handleSurfaceClick = useCallback(
      (event: MouseEvent<HTMLDivElement>) => {
        event.stopPropagation();
        if (readonly) return;
        const target = event.target;
        if (
          target instanceof Element &&
          target.closest(INTERACTIVE_OR_CONTENT_SELECTOR)
        ) {
          return;
        }
        surfaceRef.current?.focusLastTextEnd();
      },
      [readonly],
    );

    const linkButtonRef = useRef<HTMLButtonElement | null>(null);
    const linkAnchorDisposeRef = useRef<(() => void) | null>(null);

    const openLinkDialog = useCallback(() => {
      setLinkInitialText(surfaceRef.current?.selectedText() ?? "");
      setLinkPopoverOpen(true);
    }, []);

    useEffect(
      () => () => {
        linkAnchorDisposeRef.current?.();
        linkAnchorDisposeRef.current = null;
      },
      [],
    );

    const linkEditorControls = useMemo(
      () => ({
        url: "",
        text: linkInitialText,
        editing: Boolean(linkInitialText),
        isValidUrl: (value: string) => isValidUrl(value.trim()),
        confirm: (url: string, text?: string) => {
          surfaceRef.current?.applyLink(url, text);
          setLinkPopoverOpen(false);
        },
        close: () => {
          setLinkPopoverOpen(false);
        },
        setAnchor: (el: HTMLElement | null) => {
          linkAnchorDisposeRef.current?.();
          linkAnchorDisposeRef.current = null;
          if (el && linkButtonRef.current) {
            linkAnchorDisposeRef.current = bindFloatingAnchor(
              linkButtonRef.current,
              el,
              { minWidth: 1 },
            );
          }
        },
      }),
      [linkInitialText],
    );

    const imageAttachments = useMemo(
      () =>
        attachments.filter(
          (item) =>
            isImageAttachment(item) &&
            Boolean(item.url || uploadEntries[item.id]?.localUrl),
        ),
      [attachments, uploadEntries],
    );

    const openImageLightbox = useCallback(
      (clickedId: string) => {
        if (!peekView || imageAttachments.length === 0) return;
        const slides = imageAttachments
          .map((item, idx) => ({
            id: item.id,
            url: item.url ?? pendingBlobUrlsRef.current.get(item.id) ?? "",
            caption:
              item.filename ||
              t["com.myoxus.comment.attachment.image-numbered"]({
                index: String(idx + 1),
              }),
          }))
          .filter((slide) => Boolean(slide.url));

        const initialIndex = slides.findIndex(
          (slide) => slide.id === clickedId,
        );
        if (initialIndex < 0) return;

        const openAt = (index: number) => {
          const current = slides[index];
          if (!current) return;
          void peekView.open({
            type: "image-list",
            data: {
              total: slides.length,
              image: {
                index,
                url: current.url,
                caption: current.caption,
                previous: index > 0 ? () => openAt(index - 1) : undefined,
                next:
                  index < slides.length - 1
                    ? () => openAt(index + 1)
                    : undefined,
              },
            },
          });
        };
        openAt(initialIndex);
      },
      [imageAttachments, peekView, t],
    );

    const downloadAttachmentFile = useCallback(
      (attachment: CommentAttachment) => {
        if (!attachment.url) return;
        notify({
          title: t["com.myoxus.comment.attachment.downloading"](),
        });
        void Promise.resolve(
          downloadResourceWithUrl(
            attachment.url,
            attachment.filename ||
              t["com.myoxus.comment.attachment.fallback-name"](),
          ),
        ).catch(() => {
          notify.error({
            title: t["com.myoxus.comment.attachment.download-failed"](),
          });
        });
      },
      [t],
    );

    const keepSelection = (event: MouseEvent) => {
      event.preventDefault();
    };

    const attachmentStrip =
      attachments.length > 0 ? (
        <Group gap="xs" wrap="wrap" data-myoxus-ui-role="comment-attachments">
          {attachments.map((attachment, index) => {
            const uploadState = uploadEntries[attachment.id];
            const previewSrc =
              attachment.url ?? uploadState?.localUrl ?? undefined;
            const isImg = isImageAttachment(attachment);
            const displayName =
              attachment.filename ||
              (isImg
                ? t["com.myoxus.comment.attachment.image-numbered"]({
                    index: String(index + 1),
                  })
                : t["com.myoxus.comment.attachment.file-fallback"]());
            const FileIcon = !isImg
              ? getAttachmentFileIconRC(
                  attachment.mimeType ||
                    attachment.filename?.split(".").pop() ||
                    "none",
                )
              : undefined;

            const overlayAction = !readonly ? (
              <Group gap="2xs" wrap="nowrap">
                {uploadState?.status === "failed" ? (
                  <IconButton
                    size="xs"
                    variant="plain"
                    icon={<ResetIcon />}
                    aria-label={t["com.myoxus.comment.attachment.retry-upload"](
                      { name: displayName },
                    )}
                    onClick={(event) => {
                      event.stopPropagation();
                      startFileUpload(attachment.id, uploadState.file);
                    }}
                  />
                ) : null}
                <IconButton
                  size="xs"
                  loading={uploadState?.status === "uploading"}
                  variant="danger"
                  icon={<CloseIcon />}
                  aria-label={t["com.myoxus.comment.attachment.remove"]({
                    name: displayName,
                  })}
                  onClick={(event) => {
                    event.stopPropagation();
                    removeAttachment(attachment.id);
                  }}
                />
              </Group>
            ) : undefined;

            return (
              <SurfaceListAction
                key={attachment.id}
                aria-label={displayName}
                component="div"
                mediaPreview={isImg ? "image" : "file"}
                overlayAction={overlayAction}
                role="button"
                surface
                tabIndex={0}
                data-myoxus-ui-role="comment-attachment-item"
                onClick={(event) => {
                  event.stopPropagation();
                  if (isImg) {
                    if (previewSrc) openImageLightbox(attachment.id);
                  } else {
                    downloadAttachmentFile(attachment);
                  }
                }}
                onKeyDown={(event) => {
                  if (event.key !== "Enter" && event.key !== " ") return;
                  event.preventDefault();
                  event.stopPropagation();
                  event.currentTarget.click();
                }}
              >
                {isImg ? (
                  <MediaPreviewFrame fit="cover">
                    {previewSrc ? (
                      <MediaPreviewImage
                        alt={displayName}
                        fit="cover"
                        src={previewSrc}
                      />
                    ) : (
                      <MediaPreviewIcon
                        aria-label={t[
                          "com.myoxus.comment.attachment.image-preview-unavailable"
                        ]()}
                      >
                        <AttachmentIcon />
                      </MediaPreviewIcon>
                    )}
                  </MediaPreviewFrame>
                ) : (
                  <Group align="center" gap="xs" miw={0} w="100%" wrap="nowrap">
                    {FileIcon ? (
                      <MediaPreviewIcon previewSize="file">
                        <FileIcon />
                      </MediaPreviewIcon>
                    ) : null}
                    <Stack gap={0} miw={0}>
                      <MyoxusText truncate typographySlot="body-small">
                        {displayName}
                      </MyoxusText>
                      <MyoxusText
                        tone={
                          uploadState?.status === "failed"
                            ? "danger"
                            : "secondary"
                        }
                        truncate
                        typographySlot="caption"
                      >
                        {uploadState?.status === "failed"
                          ? t["com.myoxus.comment.attachment.upload-failed"]()
                          : attachment.size
                            ? formatByteSize(attachment.size)
                            : ""}
                      </MyoxusText>
                    </Stack>
                  </Group>
                )}
              </SurfaceListAction>
            );
          })}
        </Group>
      ) : null;

    if (readonly) {
      return (
        <Stack
          gap="xs"
          w="100%"
          data-readonly="true"
          data-myoxus-ui-role="comment-editor"
        >
          {activeDoc ? <CommentPageSurface doc={activeDoc} readonly /> : null}
          {attachmentStrip}
        </Stack>
      );
    }

    const uploadLimitReached = attachments.length >= MAX_ATTACHMENT_COUNT;

    return (
      <Dropzone
        enablePointerEvents
        activateOnClick={false}
        activateOnKeyboard={false}
        onDrop={(files) => {
          if (uploadLimitReached) return;
          enqueueFiles(files);
        }}
        styles={{
          root: {
            border: 0,
            padding: 0,
            background: "transparent",
          },
        }}
      >
        <Box
          ref={composerRootRef}
          pt="2xs"
          data-readonly="false"
          data-myoxus-ui-role="comment-editor"
          onClick={handleSurfaceClick}
          onKeyDown={handleKeyDown}
          onPaste={handlePaste}
        >
          <Stack gap="xs">
            {activeDoc ? (
              <CommentPageSurface
                ref={surfaceRef}
                doc={activeDoc}
                readonly={false}
                onOpenInlineLink={openLinkDialog}
                onContentChange={handleContentChange}
                onMentionOpenChange={setMentionPickerOpen}
              />
            ) : null}

            {attachmentStrip}

            <Group
              justify="space-between"
              align="center"
              wrap="nowrap"
              gap="xs"
            >
              <Group gap="xs" wrap="wrap">
                <IconButton
                  size="xs"
                  variant="plain"
                  icon={<BoldIcon />}
                  aria-label={t["com.myoxus.keyboardShortcuts.bold"]()}
                  tooltip={t["com.myoxus.keyboardShortcuts.bold"]()}
                  onMouseDown={keepSelection}
                  onClick={() => surfaceRef.current?.format("bold")}
                />
                <IconButton
                  size="xs"
                  variant="plain"
                  icon={<ItalicIcon />}
                  aria-label={t["com.myoxus.keyboardShortcuts.italic"]()}
                  tooltip={t["com.myoxus.keyboardShortcuts.italic"]()}
                  onMouseDown={keepSelection}
                  onClick={() => surfaceRef.current?.format("italic")}
                />
                <IconButton
                  size="xs"
                  variant="plain"
                  icon={<UnderLineIcon />}
                  aria-label={t["com.myoxus.keyboardShortcuts.underline"]()}
                  tooltip={t["com.myoxus.keyboardShortcuts.underline"]()}
                  onMouseDown={keepSelection}
                  onClick={() => surfaceRef.current?.format("underline")}
                />
                <IconButton
                  size="xs"
                  variant="plain"
                  icon={<StrikeThroughIcon />}
                  aria-label={t["com.myoxus.keyboardShortcuts.strikethrough"]()}
                  tooltip={t["com.myoxus.keyboardShortcuts.strikethrough"]()}
                  onMouseDown={keepSelection}
                  onClick={() => surfaceRef.current?.format("strike")}
                />
                <IconButton
                  size="xs"
                  variant="plain"
                  icon={<CodeIcon />}
                  aria-label={t["com.myoxus.keyboardShortcuts.inlineCode"]()}
                  tooltip={t["com.myoxus.keyboardShortcuts.inlineCode"]()}
                  onMouseDown={keepSelection}
                  onClick={() => surfaceRef.current?.format("code")}
                />
                <IconButton
                  ref={linkButtonRef}
                  size="xs"
                  variant="plain"
                  icon={<LinkIcon />}
                  aria-label={t["com.myoxus.editor.keyboard.link"]()}
                  tooltip={t["com.myoxus.editor.keyboard.link"]()}
                  onMouseDown={keepSelection}
                  onClick={openLinkDialog}
                />
                {linkPopoverOpen ? (
                  <EditorLinkEditor controls={linkEditorControls} />
                ) : null}
                <IconButton
                  size="xs"
                  variant="plain"
                  icon={<AtSignIcon />}
                  aria-label={t["com.myoxus.editor.at-menu.mention-members"]()}
                  tooltip={t["com.myoxus.editor.at-menu.mention-members"]()}
                  onMouseDown={keepSelection}
                  onClick={() => surfaceRef.current?.openMentionPicker()}
                />
              </Group>

              <Group gap="xs" wrap="nowrap">
                {uploadCommentAttachment ? (
                  <IconButton
                    size="xs"
                    variant="plain"
                    disabled={uploadLimitReached}
                    icon={<AttachmentIcon />}
                    aria-label={t["com.myoxus.comment.attachment.add"]()}
                    tooltip={t["com.myoxus.comment.attachment.add"]()}
                    onClick={() => void pickAttachmentFiles()}
                  />
                ) : null}
                <IconButton
                  size="xs"
                  variant="primary"
                  disabled={submitDisabled}
                  icon={<ArrowUpBigIcon />}
                  aria-label={t["com.myoxus.comment.composer.submit"]()}
                  tooltip={t["com.myoxus.comment.composer.submit"]()}
                  onClick={handleCommit}
                />
              </Group>
            </Group>
          </Stack>
        </Box>
      </Dropzone>
    );
  },
);
