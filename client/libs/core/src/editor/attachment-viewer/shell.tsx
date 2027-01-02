// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { NavigateContext } from "@myoxus/core/components/hooks/use-navigate-helper";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { showDocxImportNotification } from "@myoxus/core/desktop/dialogs/import/docx-result";
import { showPptxImportNotification } from "@myoxus/core/desktop/dialogs/import/pptx-result";
import {
  DocsService,
  type OfficeImportMode,
} from "@myoxus/core/modules/doc/services/docs";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import {
  ViewBody,
  ViewHeader,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import {
  DownloadIcon,
  EditIcon,
  FileTextIcon,
  MoreHorizontalIcon,
} from "@myoxus/icons/react";
import { LiveData, useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  AttachmentViewerContainer,
  AttachmentViewerMeta,
  AttachmentViewerTitle,
  AttachmentViewerTitlebar,
  AttachmentViewerTitlebarGroup,
  Badge,
  Button,
  Group,
  HeaderMenuButton,
  IconButton,
  Menu,
  MenuItem,
  MenuPanel,
  Tooltip,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitleCluster,
  notify,
} from "@myoxus/ui-facade";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import {
  type MutableRefObject,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  isPageConvertibleOfficeFile,
  normalizeOfficeFilename,
  normalizePresentationFilename,
  officeFileFormatBadge,
  presentationFileFormatBadge,
} from "../virgultum/doc-editor/office-block-insert";
import {
  classifyAttachment,
  download,
  formatAttachmentSize,
  splitAttachmentFilename,
} from "./attachment-actions";
import type { AttachmentViewerProps } from "./contracts";
import {
  EmailAttachmentPreview,
  emailFileFormatBadge,
  normalizeEmailFilename,
  resolveOptionalSourceDocId,
} from "./email/email-preview";
import { OfficeAttachmentPreview } from "./office/office-preview";
import {
  WorkbookAttachmentAccess,
  WorkbookAttachmentPreview,
} from "./office/workbook-preview";
import { PresentationAttachmentPreview } from "./office/presentation-preview";
import { PDFViewer } from "./pdf/viewer";
import {
  AttachmentPreviewErrorBoundary,
  UnsupportedAttachmentPreview,
} from "./unsupported-preview";

export interface UnlockedOfficePassword {
  readonly modelId: string;
  readonly sourceId: string;
  readonly password: string;
}

export interface AttachmentHeaderProps {
  readonly model: AttachmentBlockModel;
  readonly name: string;
  readonly ext: string;
  readonly size: string;
  readonly unlockedPasswordRef?: MutableRefObject<UnlockedOfficePassword | null>;
}

/**
 * One-click server conversion CTA for Office documents (`convertBlobToDoc`),
 * PowerPoint decks (`convertPptxBlobToDoc`), and E-Mails
 * (`importEmailFromBlob`). Fails closed while offline,
 * uploading, missing `Workspace_CreateDoc` permission, or lacking a server blob
 * ID, and consumes/clears `unlockedPasswordRef` on conversion dispatch (while
 * `useAttachmentHeaderState` clears it on close, unmount, or attachment change).
 */
function useOfficeConvertAction(
  model: AttachmentBlockModel,
  unlockedPasswordRef?: MutableRefObject<UnlockedOfficePassword | null>,
) {
  const t = useI18n();
  const kind = classifyAttachment(model);
  const isPresentation = kind === "presentation";
  const isEmail = kind === "email";
  const isConvertible = kind === "office" || isPresentation || isEmail;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const workspaceServer = useServiceOptional(WorkspaceServerService);
  const server = useLiveData(workspaceServer?.server$);
  const docsService = useServiceOptional(DocsService);
  const guardService = useServiceOptional(GuardService);
  const peekView = useServiceOptional(PeekViewService)?.peekView;
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const navigate = useContext(NavigateContext);
  const online = useSystemOnline();
  const [converting, setConverting] = useState(false);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const canCreateDoc$ = useMemo(
    () => (guardService ? guardService.can$("Workspace_CreateDoc") : undefined),
    [guardService],
  );
  const canCreateDoc = useLiveData(canCreateDoc$);
  useEffect(() => {
    if (isConvertible && online && guardService) {
      guardService.revalidateWorkspacePermissionIfMissing?.(
        "Workspace_CreateDoc",
      );
    }
  }, [guardService, isConvertible, online]);

  const sourceId$ = useMemo(
    () =>
      model.props?.sourceId$
        ? LiveData.fromSignal(model.props.sourceId$)
        : null,
    [model],
  );
  const name$ = useMemo(
    () => (model.props?.name$ ? LiveData.fromSignal(model.props.name$) : null),
    [model],
  );
  const liveSourceId = useLiveData(sourceId$);
  const liveName = useLiveData(name$);
  const sourceId = liveSourceId ?? model.props?.sourceId;
  const filename = liveName ?? model.props?.name ?? "";
  const latestEmailTargetRef = useRef({ modelId: model.id, sourceId });
  latestEmailTargetRef.current = { modelId: model.id, sourceId };
  const formatBadge = isPresentation
    ? presentationFileFormatBadge(filename, model.props?.type)
    : isEmail
      ? emailFileFormatBadge(filename, model.props?.type)
      : kind === "office"
        ? officeFileFormatBadge(filename, model.props?.type)
        : null;

  const [blobSync, setBlobSync] = useState<{
    readonly model: AttachmentBlockModel;
    readonly sourceId: string | undefined;
    readonly ready: boolean;
    readonly uploading: boolean;
  }>(() => ({
    model,
    sourceId,
    ready: !sourceId || !model.store?.blobSync?.blobState$,
    uploading: false,
  }));
  const hasBlobState$ = Boolean(sourceId && model.store?.blobSync?.blobState$);
  const blobSyncMatches =
    blobSync.model === model && blobSync.sourceId === sourceId;
  const blobStateReady = blobSyncMatches ? blobSync.ready : !hasBlobState$;
  const blobUploading = blobSyncMatches ? blobSync.uploading : false;

  useEffect(() => {
    if (!sourceId || !model.store?.blobSync?.blobState$) {
      setBlobSync({ model, sourceId, ready: true, uploading: false });
      return;
    }
    const obs = model.store.blobSync.blobState$(sourceId);
    if (!obs) {
      setBlobSync({ model, sourceId, ready: true, uploading: false });
      return;
    }
    setBlobSync({ model, sourceId, ready: false, uploading: false });
    let active = true;
    let emitted = false;
    const sub = obs.subscribe({
      next: (blobState) => {
        if (!active) return;
        emitted = true;
        setBlobSync({
          model,
          sourceId,
          ready: true,
          uploading: Boolean(blobState?.needUpload || blobState?.uploading),
        });
      },
      error: () => {
        if (!active) return;
        setBlobSync({ model, sourceId, ready: true, uploading: false });
      },
      complete: () => {
        // Only empty-completing observables (e.g. combineLatest([])) resolve to
        // non-uploading; preserve the last emitted state if `next` already ran.
        if (!active || emitted) return;
        setBlobSync({ model, sourceId, ready: true, uploading: false });
      },
    });
    return () => {
      active = false;
      sub.unsubscribe();
    };
  }, [model, sourceId]);

  const disabledReason = useMemo(() => {
    if (!isConvertible) return null;
    if (!sourceId || !blobStateReady || blobUploading) {
      return t["com.myoxus.office.convert-to-page.uploading"]();
    }
    if (!online || workspace?.flavour === "local" || !server) {
      return isPresentation
        ? t["com.myoxus.import.pptx.unavailable"]()
        : isEmail
          ? t["com.myoxus.email.preview.convert-unavailable"]()
          : t["com.myoxus.import.text-doc.unavailable"]();
    }
    if (!docsService || canCreateDoc === false) {
      return t["com.myoxus.import.text-doc.permission"]();
    }
    if (canCreateDoc === undefined) {
      return t["Loading"]();
    }
    return null;
  }, [
    blobStateReady,
    blobUploading,
    canCreateDoc,
    docsService,
    isConvertible,
    isEmail,
    isPresentation,
    online,
    server,
    sourceId,
    t,
    workspace?.flavour,
  ]);

  const dispatchConvert = useCallback(
    (mode: OfficeImportMode = "text_doc") => {
      if (
        !isConvertible ||
        disabledReason ||
        !docsService ||
        !sourceId ||
        converting
      ) {
        return;
      }
      const origin = workbench?.location$?.value?.pathname ?? "/";
      const originView = workbench?.activeView$?.value;
      const jump = (workspaceId: string, docId: string) => {
        peekView?.close();
        if (navigate) {
          void navigate(`/workspace/${workspaceId}/${docId}`);
        } else {
          workbench?.open(`/${docId}`);
        }
      };

      if (isEmail) {
        setConverting(true);
        const requestModelId = model.id;
        const requestSourceId = sourceId;
        const sourceDocId = resolveOptionalSourceDocId(
          model,
          workspace?.id,
          docsService,
        );
        void docsService
          .importEmailFromBlob({
            blobKey: sourceId,
            filename: normalizeEmailFilename(filename, model.props?.type),
            ...(sourceDocId ? { docId: sourceDocId } : {}),
          })
          .then((result) => {
            if (result.status === "complete") {
              const sameLocation =
                (!workbench?.activeView$ ||
                  workbench.activeView$.value === originView) &&
                (!workbench?.location$ ||
                  (workbench.location$.value?.pathname ?? "/") === origin);
              const sameTarget =
                latestEmailTargetRef.current.modelId === requestModelId &&
                latestEmailTargetRef.current.sourceId === requestSourceId;
              if (
                mountedRef.current &&
                result.ready &&
                sameLocation &&
                sameTarget
              ) {
                jump(result.workspaceId, result.id);
              } else if (result.ready) {
                notify.success({
                  title:
                    result.title ||
                    t["com.myoxus.import.status.success.title"](),
                  actions: [
                    {
                      label: t["com.myoxus.database.document_link.open"](),
                      onClick: () => jump(result.workspaceId, result.id),
                    },
                  ],
                });
              } else {
                notify.success({
                  title:
                    result.title ||
                    t["com.myoxus.import.status.success.title"](),
                  message: t["com.myoxus.import.text-doc.sync"](),
                  actions: [
                    {
                      label: t["All content"](),
                      onClick: () => {
                        peekView?.close();
                        if (navigate) {
                          void navigate(`/workspace/${result.workspaceId}/all`);
                        } else {
                          workbench?.open("/all");
                        }
                      },
                    },
                  ],
                });
              }
            } else {
              notify.error({
                title: t["com.myoxus.email.preview.convert-failed"](),
              });
            }
          })
          .catch(() => {
            notify.error({
              title: t["com.myoxus.email.preview.convert-failed"](),
            });
          })
          .finally(() => {
            if (mountedRef.current) setConverting(false);
          });
        return;
      }

      if (isPresentation) {
        const existingAttempt = docsService.pptxImport$?.value ?? null;
        if (
          existingAttempt?.status === "selecting" ||
          existingAttempt?.status === "importing" ||
          (existingAttempt?.status === "error" &&
            existingAttempt.reason === "unknown")
        ) {
          if (docsService.pptxImport$) {
            showPptxImportNotification(docsService, jump);
          }
          return;
        }
        setConverting(true);
        const priorAttemptId = existingAttempt?.attemptId;
        const request = docsService.convertPptxBlobToDoc({
          blobKey: sourceId,
          filename: normalizePresentationFilename(filename, model.props?.type),
          origin,
        });
        if (docsService.pptxImport$) {
          showPptxImportNotification(docsService, jump);
        }
        void request
          .then((result) => {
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
          })
          .finally(() => {
            if (mountedRef.current) setConverting(false);
          });
        return;
      }

      // If another import is already running or awaiting confirmation, surface
      // its notification without wiping this preview's unlocked password.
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
        return;
      }

      setConverting(true);
      const unlockedEntry = unlockedPasswordRef?.current ?? null;
      const unlockedPassword =
        unlockedEntry &&
        unlockedEntry.modelId === model.id &&
        unlockedEntry.sourceId === sourceId
          ? unlockedEntry.password
          : undefined;
      if (unlockedPasswordRef) {
        unlockedPasswordRef.current = null;
      }
      const declaredMime =
        mode === "text_doc" &&
        model.props?.type &&
        model.props.type !== "application/octet-stream"
          ? model.props.type
          : undefined;
      const rawStoreId =
        typeof model.store?.id === "string" ? model.store.id.trim() : "";
      const storeWorkspaceId = (
        model.store as { workspace?: { id?: string } } | undefined
      )?.workspace?.id;
      const sourceDocId =
        mode === "text_doc" &&
        rawStoreId.length > 0 &&
        !rawStoreId.startsWith("db$") &&
        Boolean(workspace?.id) &&
        storeWorkspaceId === workspace?.id &&
        (!docsService.list?.doc$ ||
          Boolean(docsService.list.doc$(rawStoreId).value))
          ? rawStoreId
          : undefined;
      const priorAttemptId = existingAttempt?.attemptId;
      const request = docsService.convertBlobToDoc({
        blobKey: sourceId,
        filename: normalizeOfficeFilename(filename, model.props?.type),
        origin,
        mode,
        ...(declaredMime ? { declaredMime } : {}),
        ...(sourceDocId ? { sourceDocId } : {}),
        ...(unlockedPassword !== undefined
          ? { password: unlockedPassword }
          : {}),
      });
      if (docsService.docxImport$) {
        showDocxImportNotification(docsService, jump);
      }
      void request
        .then((result) => {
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
        })
        .finally(() => {
          if (mountedRef.current) setConverting(false);
        });
    },
    [
      converting,
      disabledReason,
      docsService,
      filename,
      isConvertible,
      isEmail,
      isPresentation,
      model,
      navigate,
      peekView,
      sourceId,
      t,
      unlockedPasswordRef,
      workbench,
      workspace?.id,
    ],
  );

  const handleConvert = useCallback(
    () => dispatchConvert("text_doc"),
    [dispatchConvert],
  );
  const handleConvertToPage = useCallback(
    () => dispatchConvert("page"),
    [dispatchConvert],
  );
  const canConvertToPage =
    !isPresentation &&
    kind === "office" &&
    isPageConvertibleOfficeFile({ name: filename, type: model.props?.type });

  return {
    isOffice: isConvertible,
    canConvertToPage,
    formatBadge,
    converting,
    disabled: Boolean(disabledReason) || converting,
    disabledReason,
    label: isPresentation
      ? t["com.myoxus.pptx.preview.edit-as-presentation"]()
      : isEmail
        ? t["com.myoxus.office.convert-to-page"]()
        : isConvertible
          ? t["com.myoxus.office.convert-to-text-doc"]()
          : "",
    secondaryLabel: canConvertToPage
      ? t["com.myoxus.office.preview.edit-as-page"]()
      : "",
    handleConvert,
    handleConvertToPage,
  };
}

/**
 * Full-route Workbench header for `/attachments/:attachmentId` using the shared
 * `WorkbenchHeaderFrame` and `HeaderMenuButton` burger menu.
 */
export function AttachmentWorkbenchHeader({
  model,
  name,
  ext,
  size,
  unlockedPasswordRef,
}: AttachmentHeaderProps) {
  const t = useI18n();
  const downloadLabel = t["com.myoxus.attachment.download"]();
  const menuLabel = t["com.myoxus.common.open-menu"]();
  const office = useOfficeConvertAction(model, unlockedPasswordRef);

  const handleDownload = useCallback(() => {
    void download(model);
  }, [model]);

  return (
    <WorkbenchHeaderFrame
      title={
        <WorkbenchHeaderTitleCluster>
          <AttachmentViewerTitle name={name} extension={ext} />
          {office.formatBadge ? (
            <Badge data-testid="office-attachment-format-badge">
              {office.formatBadge}
            </Badge>
          ) : null}
        </WorkbenchHeaderTitleCluster>
      }
      right={
        <Group gap="xs" wrap="nowrap">
          {size ? <AttachmentViewerMeta>{size}</AttachmentViewerMeta> : null}
          {office.isOffice ? (
            <Tooltip content={office.disabledReason ?? undefined}>
              <span>
                <Button
                  variant="primary"
                  prefix={<EditIcon />}
                  disabled={office.disabled}
                  loading={office.converting}
                  data-testid="office-attachment-edit-as-page"
                  onClick={office.handleConvert}
                >
                  {office.label}
                </Button>
              </span>
            </Tooltip>
          ) : null}
          <IconButton
            aria-label={downloadLabel}
            tooltip={downloadLabel}
            icon={<DownloadIcon />}
            variant="plain"
            onClick={handleDownload}
          />
          <HeaderMenuButton
            ariaLabel={menuLabel}
            items={
              <MenuPanel>
                {office.isOffice ? (
                  <MenuItem
                    prefixIcon={<EditIcon />}
                    disabled={office.disabled}
                    onSelect={office.handleConvert}
                  >
                    {office.label}
                  </MenuItem>
                ) : null}
                {office.canConvertToPage ? (
                  <MenuItem
                    data-testid="office-attachment-convert-to-page"
                    prefixIcon={<FileTextIcon />}
                    disabled={office.disabled}
                    onSelect={office.handleConvertToPage}
                  >
                    {office.secondaryLabel}
                  </MenuItem>
                ) : null}
                <MenuItem
                  prefixIcon={<DownloadIcon />}
                  onSelect={handleDownload}
                >
                  {downloadLabel}
                </MenuItem>
              </MenuPanel>
            }
          />
        </Group>
      }
    />
  );
}

/**
 * Contextual titlebar for peek-modal attachment viewing that preserves a local
 * overflow menu distinct from the global Workbench header burger role.
 */
export function Titlebar({
  model,
  name,
  ext,
  size,
  unlockedPasswordRef,
}: AttachmentHeaderProps) {
  const t = useI18n();
  const downloadLabel = t["com.myoxus.attachment.download"]();
  const menuLabel = t["com.myoxus.common.open-menu"]();
  const office = useOfficeConvertAction(model, unlockedPasswordRef);

  const handleDownload = useCallback(() => {
    void download(model);
  }, [model]);

  return (
    <AttachmentViewerTitlebar>
      <AttachmentViewerTitlebarGroup>
        <AttachmentViewerTitle name={name} extension={ext} />
        {office.formatBadge ? (
          <Badge data-testid="office-attachment-format-badge">
            {office.formatBadge}
          </Badge>
        ) : null}
        {size ? <AttachmentViewerMeta>{size}</AttachmentViewerMeta> : null}
      </AttachmentViewerTitlebarGroup>
      <Group gap="xs" wrap="nowrap">
        {office.isOffice ? (
          <Tooltip content={office.disabledReason ?? undefined}>
            <span>
              <Button
                variant="primary"
                prefix={<EditIcon />}
                disabled={office.disabled}
                loading={office.converting}
                data-testid="office-attachment-edit-as-page"
                onClick={office.handleConvert}
              >
                {office.label}
              </Button>
            </span>
          </Tooltip>
        ) : null}
        <IconButton
          aria-label={downloadLabel}
          tooltip={downloadLabel}
          icon={<DownloadIcon />}
          variant="plain"
          onClick={handleDownload}
        />
        <Menu
          items={
            <MenuPanel>
              {office.isOffice ? (
                <MenuItem
                  prefixIcon={<EditIcon />}
                  disabled={office.disabled}
                  onSelect={office.handleConvert}
                >
                  {office.label}
                </MenuItem>
              ) : null}
              {office.canConvertToPage ? (
                <MenuItem
                  data-testid="office-attachment-convert-to-page"
                  prefixIcon={<FileTextIcon />}
                  disabled={office.disabled}
                  onSelect={office.handleConvertToPage}
                >
                  {office.secondaryLabel}
                </MenuItem>
              ) : null}
              <MenuItem prefixIcon={<DownloadIcon />} onSelect={handleDownload}>
                {downloadLabel}
              </MenuItem>
            </MenuPanel>
          }
        >
          <IconButton
            aria-label={menuLabel}
            tooltip={menuLabel}
            icon={<MoreHorizontalIcon />}
            variant="plain"
          />
        </Menu>
      </Group>
    </AttachmentViewerTitlebar>
  );
}

/**
 * Dispatches Peek attachment inspection to the matching inline viewer (`pdf`,
 * `office`, `workbook`, `presentation`, `email`, or fallback card) inside an
 * error boundary.
 */
function AttachmentViewerBody({
  model,
  filename,
  onUnlockedPassword,
}: AttachmentViewerProps & {
  readonly filename?: string;
  readonly onUnlockedPassword?: (password: string | null) => void;
}) {
  const kind = classifyAttachment(model);
  const canPreviewOffice =
    kind === "office" &&
    isPageConvertibleOfficeFile({
      name: filename ?? model.props?.name,
      type: model.props?.type,
    });
  return (
    <AttachmentPreviewErrorBoundary>
      {kind === "pdf" ? (
        <PDFViewer model={model} />
      ) : canPreviewOffice ? (
        <OfficeAttachmentPreview
          model={model}
          onUnlockedPassword={onUnlockedPassword}
        />
      ) : kind === "workbook" ? (
        <WorkbookAttachmentPreview model={model} />
      ) : kind === "presentation" ? (
        <PresentationAttachmentPreview model={model} />
      ) : kind === "email" ? (
        <EmailAttachmentPreview model={model} />
      ) : (
        <UnsupportedAttachmentPreview model={model} />
      )}
    </AttachmentPreviewErrorBoundary>
  );
}

function useAttachmentHeaderState(model: AttachmentBlockModel) {
  const sourceId$ = useMemo(
    () =>
      model.props?.sourceId$
        ? LiveData.fromSignal(model.props.sourceId$)
        : null,
    [model],
  );
  const name$ = useMemo(
    () => (model.props?.name$ ? LiveData.fromSignal(model.props.name$) : null),
    [model],
  );
  const size$ = useMemo(
    () => (model.props?.size$ ? LiveData.fromSignal(model.props.size$) : null),
    [model],
  );
  const liveSourceId = useLiveData(sourceId$);
  const liveName = useLiveData(name$);
  const liveSize = useLiveData(size$);
  const sourceId = liveSourceId ?? model.props?.sourceId;
  const rawFilename = liveName ?? model.props?.name ?? "";
  const { stem, extension } = splitAttachmentFilename(rawFilename);
  const formattedSize = formatAttachmentSize(liveSize ?? model.props?.size);
  const unlockedPasswordRef = useRef<UnlockedOfficePassword | null>(null);

  // Synchronously drop any cached password whenever the model identity or blob
  // source changes, before sibling render/click handlers can observe it.
  if (
    unlockedPasswordRef.current &&
    (unlockedPasswordRef.current.modelId !== model.id ||
      unlockedPasswordRef.current.sourceId !== (sourceId ?? ""))
  ) {
    unlockedPasswordRef.current = null;
  }

  useEffect(() => {
    return () => {
      unlockedPasswordRef.current = null;
    };
  }, [model.id, sourceId]);

  const handleUnlockedPassword = useCallback(
    (password: string | null) => {
      unlockedPasswordRef.current =
        password && sourceId ? { modelId: model.id, sourceId, password } : null;
    },
    [model.id, sourceId],
  );

  return {
    filename: rawFilename,
    stem,
    extension,
    formattedSize,
    unlockedPasswordRef,
    handleUnlockedPassword,
  };
}

/**
 * Peek-modal attachment viewer with contextual titlebar and body dispatch.
 */
export function AttachmentViewer({ model }: AttachmentViewerProps) {
  const {
    filename,
    stem,
    extension,
    formattedSize,
    unlockedPasswordRef,
    handleUnlockedPassword,
  } = useAttachmentHeaderState(model);

  const viewer = (
    <AttachmentViewerContainer>
      <Titlebar
        model={model}
        name={stem}
        ext={extension}
        size={formattedSize}
        unlockedPasswordRef={unlockedPasswordRef}
      />
      <AttachmentViewerBody
        model={model}
        filename={filename}
        onUnlockedPassword={handleUnlockedPassword}
      />
    </AttachmentViewerContainer>
  );
  return classifyAttachment(model) === "workbook" ? (
    <WorkbookAttachmentAccess model={model}>{viewer}</WorkbookAttachmentAccess>
  ) : (
    viewer
  );
}

/**
 * Full-page Workbench attachment route view integrating `ViewHeader` with
 * `AttachmentWorkbenchHeader` (`WorkbenchHeaderFrame`) and `ViewBody`.
 */
export function AttachmentViewerView({ model }: AttachmentViewerProps) {
  const {
    filename,
    stem,
    extension,
    formattedSize,
    unlockedPasswordRef,
    handleUnlockedPassword,
  } = useAttachmentHeaderState(model);

  const viewer = (
    <>
      <ViewHeader>
        <AttachmentWorkbenchHeader
          model={model}
          name={stem}
          ext={extension}
          size={formattedSize}
          unlockedPasswordRef={unlockedPasswordRef}
        />
      </ViewHeader>
      <ViewBody>
        <AttachmentViewerContainer>
          <AttachmentViewerBody
            model={model}
            filename={filename}
            onUnlockedPassword={handleUnlockedPassword}
          />
        </AttachmentViewerContainer>
      </ViewBody>
    </>
  );
  return classifyAttachment(model) === "workbook" ? (
    <WorkbookAttachmentAccess model={model}>{viewer}</WorkbookAttachmentAccess>
  ) : (
    viewer
  );
}
