// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import type { ConversionWarning } from "@myoxus/core/modules/doc/services/docs";
import { ConversionDiagnostics } from "@myoxus/core/modules/file-export/conversion-diagnostics";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { FetchService } from "@myoxus/core/modules/server/services/fetch";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import {
  AttachmentIcon,
  CenterPeekIcon,
  DownloadIcon,
  FileIconPptxIcon,
  ResetIcon,
} from "@myoxus/icons/react";
import { LiveData, useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  AttachmentViewerErrorActions,
  AttachmentViewerErrorMessage,
  AttachmentViewerErrorRoot,
  AttachmentViewerErrorTitle,
  AttachmentViewerRoot,
  Badge,
  Box,
  Button,
  Divider,
  Group,
  IconButton,
  Image,
  Loading,
  MediaPreviewIcon,
  MyoxusText,
  Notice,
  PageContentRail,
  Paper,
  ReferenceCard,
  Scrollable,
  Stack,
  Title,
} from "@myoxus/ui-facade";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import {
  type CSSProperties,
  type MouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  normalizePresentationFilename,
  presentationFileFormatBadge,
} from "../../virgultum/doc-editor/office-block-insert";
import { download } from "../attachment-actions";
import type { AttachmentViewerProps } from "../contracts";
import { useAttachmentTextSelection } from "../text/use-text-selection";
import { safePreviewImageUri } from "./office-preview";

export interface PresentationPreviewSlide {
  readonly index: number;
  readonly title: string;
  readonly hidden: boolean;
  readonly thumbnailDataUri?: string;
  readonly notes?: string;
  readonly textExcerpt: readonly string[];
}

export interface PresentationPreviewDocument {
  readonly title: string;
  readonly format: string;
  readonly slideCount: number;
  readonly slides: readonly PresentationPreviewSlide[];
  readonly warnings: readonly ConversionWarning[];
  readonly truncated: boolean;
  readonly bestEffort: boolean;
}

type PresentationPreviewState =
  | { readonly status: "uploading" }
  | { readonly status: "offline" }
  | { readonly status: "loading" }
  | { readonly status: "encrypted" }
  | { readonly status: "empty" }
  | { readonly status: "unreadable" }
  | {
      readonly status: "ready";
      readonly document: PresentationPreviewDocument;
    };

const SELECTABLE_TEXT_STYLE: CSSProperties = { userSelect: "text" };

function isPresentationPreviewDocument(
  value: unknown,
): value is PresentationPreviewDocument {
  if (!value || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.title === "string" &&
    typeof record.format === "string" &&
    typeof record.slideCount === "number" &&
    Number.isSafeInteger(record.slideCount) &&
    record.slideCount >= 0 &&
    Array.isArray(record.slides) &&
    Array.isArray(record.warnings) &&
    typeof record.truncated === "boolean" &&
    typeof record.bestEffort === "boolean"
  );
}

function usePresentationPreview(model: AttachmentBlockModel) {
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const workspaceServer = useServiceOptional(WorkspaceServerService);
  const server = useLiveData(workspaceServer?.server$);
  const online = useSystemOnline();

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
  const name = liveName ?? model.props?.name ?? "";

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
        if (!active || emitted) return;
        setBlobSync({ model, sourceId, ready: true, uploading: false });
      },
    });
    return () => {
      active = false;
      sub.unsubscribe();
    };
  }, [model, sourceId]);

  const [state, setState] = useState<PresentationPreviewState>(() =>
    !sourceId || blobUploading
      ? { status: "uploading" }
      : !online || !workspace || workspace.flavour === "local" || !server
        ? { status: "offline" }
        : { status: "loading" },
  );

  const activeControllerRef = useRef<AbortController | null>(null);

  const fetchPreview = useCallback(async () => {
    activeControllerRef.current?.abort();
    if (!sourceId || blobUploading) {
      setState({ status: "uploading" });
      return;
    }
    if (!online || !workspace || workspace.flavour === "local" || !server) {
      setState({ status: "offline" });
      return;
    }
    if (!blobStateReady) {
      setState({ status: "loading" });
      return;
    }

    const controller = new AbortController();
    activeControllerRef.current = controller;
    setState({ status: "loading" });

    try {
      const response = await server.scope
        .get(FetchService)
        .fetch(
          `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/pptx-preview`,
          {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify({
              blobKey: sourceId,
              filename: normalizePresentationFilename(name, model.props?.type),
            }),
            credentials: "include",
            timeout: 35_000,
            throwOnHttpError: false,
            signal: controller.signal,
          },
        );
      if (controller.signal.aborted) return;

      const payload: unknown = await response.json().catch(() => ({}));
      if (controller.signal.aborted) return;

      if (!response.ok) {
        const code =
          payload && typeof payload === "object"
            ? (payload as Record<string, unknown>).code
            : undefined;
        if (code === "encrypted_pptx") {
          setState({ status: "encrypted" });
          return;
        }
        if (code === "empty_pptx") {
          setState({ status: "empty" });
          return;
        }
        setState({ status: "unreadable" });
        return;
      }

      if (!isPresentationPreviewDocument(payload)) {
        setState({ status: "unreadable" });
        return;
      }

      setState({ status: "ready", document: payload });
    } catch {
      if (!controller.signal.aborted) {
        setState({ status: "unreadable" });
      }
    }
  }, [
    blobStateReady,
    blobUploading,
    model.props?.type,
    name,
    online,
    server,
    sourceId,
    workspace,
  ]);

  useEffect(() => {
    void fetchPreview();
    return () => {
      activeControllerRef.current?.abort();
      activeControllerRef.current = null;
    };
  }, [fetchPreview]);

  return {
    name,
    sourceId,
    state,
    retry: useCallback(() => {
      void fetchPreview();
    }, [fetchPreview]),
  };
}

function PresentationPreviewBody({
  document,
  compact = false,
}: {
  readonly document: PresentationPreviewDocument;
  readonly compact?: boolean;
}) {
  const t = useI18n();
  const numberFormatter = useMemo(
    () => new Intl.NumberFormat(t.language),
    [t.language],
  );
  const totalSlidesLabel = numberFormatter.format(document.slideCount);

  return (
    <Stack
      gap={compact ? "sm" : "md"}
      data-testid="presentation-preview-content"
    >
      {document.truncated ? (
        <Notice tone="warning" data-testid="presentation-preview-truncated">
          {t["com.myoxus.pptx.preview.truncated"]()}
        </Notice>
      ) : null}
      {document.warnings.length > 0 ? (
        <Notice
          tone="warning"
          title={t["com.myoxus.conversion.limited"]()}
          data-testid="presentation-preview-warnings"
        >
          <ConversionDiagnostics
            warnings={[...document.warnings]}
            bestEffort={document.bestEffort}
          />
        </Notice>
      ) : null}

      {document.slides.map((slide) => {
        const safeThumb = slide.thumbnailDataUri
          ? safePreviewImageUri(slide.thumbnailDataUri)
          : undefined;
        const slideIndexLabel = `${numberFormatter.format(slide.index)} / ${totalSlidesLabel}`;

        return (
          <Paper
            key={slide.index}
            withBorder
            p={compact ? "sm" : "md"}
            data-testid="presentation-preview-slide"
          >
            <Stack gap="xs">
              <Group justify="space-between" wrap="nowrap">
                <Group gap="xs" wrap="nowrap">
                  <Badge>{slideIndexLabel}</Badge>
                  {slide.title ? (
                    <Title order={compact ? 6 : 5}>{slide.title}</Title>
                  ) : null}
                </Group>
                {slide.hidden ? (
                  <Badge tone="warning">
                    {t["com.myoxus.pptx.preview.hidden-slide"]()}
                  </Badge>
                ) : null}
              </Group>

              {safeThumb ? (
                <Box>
                  <Image
                    src={safeThumb}
                    alt={slide.title || slideIndexLabel}
                    fit="contain"
                    w="100%"
                    maw="100%"
                  />
                </Box>
              ) : null}

              {!compact && slide.textExcerpt.length > 0 ? (
                <Stack gap="xs">
                  {slide.textExcerpt.map((line, idx) => (
                    <MyoxusText
                      key={`${slide.index}-line-${idx}`}
                      tone="secondary"
                      typographySlot="body-small"
                    >
                      {line}
                    </MyoxusText>
                  ))}
                </Stack>
              ) : null}

              {!compact && slide.notes ? (
                <>
                  <Divider />
                  <Stack gap="xs">
                    <MyoxusText tone="secondary" typographySlot="caption">
                      {t["com.myoxus.pptx.preview.speaker-notes"]()}
                    </MyoxusText>
                    <MyoxusText typographySlot="body-small">
                      {slide.notes}
                    </MyoxusText>
                  </Stack>
                </>
              ) : null}
            </Stack>
          </Paper>
        );
      })}
    </Stack>
  );
}

/**
 * Full-page and Peek-modal read-only PowerPoint attachment preview rendered
 * purely through `@myoxus/ui-facade` with crisp WebP slide cards, selectable
 * slide text/notes, and Light/Dark theme parity.
 */
export function PresentationAttachmentPreview({
  model,
}: AttachmentViewerProps) {
  const t = useI18n();
  const selectText = useAttachmentTextSelection();
  const { name, state, retry } = usePresentationPreview(model);

  const handleDownload = useCallback(() => {
    void download(model);
  }, [model]);

  if (state.status === "loading" || state.status === "uploading") {
    return (
      <AttachmentViewerErrorRoot data-testid="presentation-preview-loading">
        <Loading />
        {state.status === "uploading" ? (
          <AttachmentViewerErrorMessage>
            {t["com.myoxus.office.preview.uploading"]()}
          </AttachmentViewerErrorMessage>
        ) : null}
      </AttachmentViewerErrorRoot>
    );
  }

  if (state.status === "offline") {
    return (
      <AttachmentViewerErrorRoot data-testid="presentation-preview-offline">
        <MediaPreviewIcon previewSize="file">
          <AttachmentIcon />
        </MediaPreviewIcon>
        <AttachmentViewerErrorTitle>
          {t["com.myoxus.attachment.preview.error.title"]()}
        </AttachmentViewerErrorTitle>
        <AttachmentViewerErrorMessage>
          {t["com.myoxus.office.preview.offline"]()}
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

  if (
    state.status === "encrypted" ||
    state.status === "empty" ||
    state.status === "unreadable"
  ) {
    return (
      <AttachmentViewerErrorRoot data-testid="presentation-preview-error">
        <MediaPreviewIcon previewSize="file">
          <AttachmentIcon />
        </MediaPreviewIcon>
        <AttachmentViewerErrorTitle>
          {t["com.myoxus.attachment.preview.error.title"]()}
        </AttachmentViewerErrorTitle>
        <AttachmentViewerErrorMessage>
          {state.status === "encrypted"
            ? t["com.myoxus.import.pptx.encrypted"]()
            : state.status === "empty"
              ? t["com.myoxus.import.pptx.empty"]()
              : t["com.myoxus.office.preview.unreadable"]()}
        </AttachmentViewerErrorMessage>
        <AttachmentViewerErrorActions>
          <Group>
            {state.status === "unreadable" ? (
              <Button prefix={<ResetIcon />} onClick={retry}>
                {t["Retry"]()}
              </Button>
            ) : null}
            <Button
              variant="primary"
              prefix={<DownloadIcon />}
              onClick={handleDownload}
            >
              {t["com.myoxus.attachment.download"]()}
            </Button>
          </Group>
        </AttachmentViewerErrorActions>
      </AttachmentViewerErrorRoot>
    );
  }

  return (
    <AttachmentViewerRoot data-testid="presentation-attachment-preview">
      <Scrollable.Viewport
        fill
        scrollbars="y"
        aria-label={name}
        contentEditable={false}
        data-range-sync-exclude="true"
        style={SELECTABLE_TEXT_STYLE}
        {...selectText}
      >
        <PageContentRail scroll width="narrow">
          <PresentationPreviewBody document={state.document} />
        </PageContentRail>
      </Scrollable.Viewport>
    </AttachmentViewerRoot>
  );
}

export interface PresentationAttachmentEmbeddedProps extends AttachmentViewerProps {
  readonly onOpenPeek?: () => void;
}

/**
 * Inline embedded PowerPoint preview card for Page and Edgeless views with
 * format badge, slide count badge, scrollable slide thumbnails, and Peek action.
 */
export function PresentationAttachmentEmbedded({
  model,
  onOpenPeek,
}: PresentationAttachmentEmbeddedProps) {
  const t = useI18n();
  const inSurface = model.parent?.flavour === "myoxus:surface";
  const selectText = useAttachmentTextSelection();
  const { name, state, retry } = usePresentationPreview(model);
  const formatBadge = presentationFileFormatBadge(name, model.props?.type);
  const openPreviewLabel = t["com.myoxus.office.preview.open"]();

  const handleDownload = useCallback(
    (event: MouseEvent) => {
      event.stopPropagation();
      void download(model);
    },
    [model],
  );

  const handleOpenPeek = useCallback(
    (event: MouseEvent) => {
      event.stopPropagation();
      onOpenPeek?.();
    },
    [onOpenPeek],
  );

  const slideCountBadge =
    state.status === "ready"
      ? t["com.myoxus.pptx.preview.slides-count"]({
          count: new Intl.NumberFormat(t.language).format(
            state.document.slideCount,
          ),
        })
      : null;

  return (
    <ReferenceCard
      size="preview"
      contained={inSurface}
      fullHeight={inSurface}
      icon={<FileIconPptxIcon />}
      title={name}
      status={
        formatBadge || slideCountBadge ? (
          <Group gap="xs" wrap="nowrap">
            {formatBadge ? <Badge>{formatBadge}</Badge> : null}
            {slideCountBadge ? <Badge>{slideCountBadge}</Badge> : null}
          </Group>
        ) : undefined
      }
      actions={
        onOpenPeek ? (
          <IconButton
            icon={<CenterPeekIcon />}
            aria-label={openPreviewLabel}
            tooltip={openPreviewLabel}
            onClick={handleOpenPeek}
          />
        ) : undefined
      }
      data-testid="presentation-attachment-embedded"
    >
      <Scrollable.Viewport
        autosize={!inSurface}
        fill={inSurface}
        maxHeight={inSurface ? undefined : "24em"}
        scrollbars="y"
        aria-label={name}
        contentEditable={false}
        data-range-sync-exclude="true"
        style={SELECTABLE_TEXT_STYLE}
        {...selectText}
        onDragStartCapture={(event) => event.stopPropagation()}
        onMouseDown={(event) => event.stopPropagation()}
        onClick={(event) => event.stopPropagation()}
        onDoubleClick={(event) => event.stopPropagation()}
        onCopy={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key !== "Escape") event.stopPropagation();
        }}
      >
        {state.status === "loading" || state.status === "uploading" ? (
          <Group>
            <Loading />
            {state.status === "uploading" ? (
              <MyoxusText tone="secondary">
                {t["com.myoxus.office.preview.uploading"]()}
              </MyoxusText>
            ) : null}
          </Group>
        ) : state.status === "offline" ? (
          <Stack>
            <Notice tone="warning">
              {t["com.myoxus.office.preview.offline"]()}
            </Notice>
            <Group>
              <Button prefix={<DownloadIcon />} onClick={handleDownload}>
                {t["com.myoxus.attachment.download"]()}
              </Button>
            </Group>
          </Stack>
        ) : state.status === "encrypted" ||
          state.status === "empty" ||
          state.status === "unreadable" ? (
          <Group>
            <MyoxusText tone="secondary">
              {state.status === "encrypted"
                ? t["com.myoxus.import.pptx.encrypted"]()
                : state.status === "empty"
                  ? t["com.myoxus.import.pptx.empty"]()
                  : t["com.myoxus.office.preview.unreadable"]()}
            </MyoxusText>
            {state.status === "unreadable" ? (
              <IconButton
                icon={<ResetIcon />}
                tooltip={t["Retry"]()}
                aria-label={t["Retry"]()}
                onClick={retry}
              />
            ) : null}
            <Button prefix={<DownloadIcon />} onClick={handleDownload}>
              {t["com.myoxus.attachment.download"]()}
            </Button>
          </Group>
        ) : (
          <PresentationPreviewBody document={state.document} compact />
        )}
      </Scrollable.Viewport>
    </ReferenceCard>
  );
}
