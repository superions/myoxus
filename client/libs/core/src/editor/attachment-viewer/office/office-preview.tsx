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
  FileTextIcon,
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
  Button,
  Divider,
  Group,
  IconButton,
  Loading,
  MediaPreviewIcon,
  MyoxusText,
  Notice,
  PageContentRail,
  Paper,
  PasswordInput,
  ReferenceCard,
  Scrollable,
  Stack,
  Title,
  Typography,
} from "@myoxus/ui-facade";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import {
  type MouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  normalizeOfficeFilename,
  officeFileFormatBadge,
} from "../../virgultum/doc-editor/office-block-insert";
import { download } from "../attachment-actions";
import type { AttachmentViewerProps } from "../contracts";
import {
  type OfficePreviewBlock,
  type OfficePreviewFootnote,
  type OfficePreviewInline,
  type OfficePreviewListItem,
  renderStructuredPreviewBlocks,
  SELECTABLE_TEXT_STYLE,
  safePreviewHref,
  safePreviewImageUri,
} from "../shared/structured-preview-blocks";
import { useAttachmentTextSelection } from "../text/use-text-selection";

export {
  type OfficePreviewBlock,
  type OfficePreviewFootnote,
  type OfficePreviewInline,
  type OfficePreviewListItem,
  safePreviewHref,
  safePreviewImageUri,
};

export interface OfficePreviewDocument {
  readonly title: string;
  readonly format: string;
  readonly blocks: readonly OfficePreviewBlock[];
  readonly footnotes: readonly OfficePreviewFootnote[];
  readonly warnings: readonly ConversionWarning[];
  readonly truncated: boolean;
  readonly bestEffort: boolean;
}

type OfficePreviewState =
  | { readonly status: "uploading" }
  | { readonly status: "offline" }
  | { readonly status: "loading" }
  | { readonly status: "password_required" }
  | { readonly status: "invalid_password" }
  | { readonly status: "empty" }
  | { readonly status: "unreadable" }
  | { readonly status: "ready"; readonly document: OfficePreviewDocument };

function isOfficePreviewDocument(
  value: unknown,
): value is OfficePreviewDocument {
  if (!value || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.title === "string" &&
    typeof record.format === "string" &&
    Array.isArray(record.blocks) &&
    Array.isArray(record.footnotes) &&
    Array.isArray(record.warnings) &&
    record.warnings.every(
      (warning) =>
        Boolean(warning) &&
        typeof warning === "object" &&
        typeof (warning as { code?: unknown }).code === "string" &&
        Number.isSafeInteger((warning as { count?: unknown }).count) &&
        (warning as { count: number }).count > 0,
    ) &&
    typeof record.truncated === "boolean" &&
    typeof record.bestEffort === "boolean"
  );
}

function useOfficePreview(
  model: AttachmentBlockModel,
  onUnlockedPassword?: (password: string | null) => void,
) {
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

  const onUnlockedRef = useRef(onUnlockedPassword);
  onUnlockedRef.current = onUnlockedPassword;

  const [state, setState] = useState<OfficePreviewState>(() =>
    !sourceId || blobUploading
      ? { status: "uploading" }
      : !online || !workspace || workspace.flavour === "local" || !server
        ? { status: "offline" }
        : { status: "loading" },
  );

  const activeControllerRef = useRef<AbortController | null>(null);

  const fetchPreview = useCallback(
    async (submittedPassword?: string) => {
      activeControllerRef.current?.abort();
      onUnlockedRef.current?.(null);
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
            `/api/workspaces/${encodeURIComponent(workspace.id)}/docs/office-preview`,
            {
              method: "POST",
              headers: { "content-type": "application/json" },
              body: JSON.stringify({
                blobKey: sourceId,
                filename: normalizeOfficeFilename(name, model.props?.type),
                ...(submittedPassword !== undefined
                  ? { password: submittedPassword }
                  : {}),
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
          if (code === "password_required") {
            setState({ status: "password_required" });
            return;
          }
          if (code === "invalid_password") {
            setState({ status: "invalid_password" });
            return;
          }
          if (code === "empty_office") {
            setState({ status: "empty" });
            return;
          }
          setState({ status: "unreadable" });
          return;
        }

        if (!isOfficePreviewDocument(payload)) {
          setState({ status: "unreadable" });
          return;
        }

        if (submittedPassword !== undefined) {
          onUnlockedRef.current?.(submittedPassword);
        }
        setState({ status: "ready", document: payload });
      } catch {
        if (!controller.signal.aborted) {
          setState({ status: "unreadable" });
        }
      }
    },
    [
      blobStateReady,
      blobUploading,
      model.props?.type,
      name,
      online,
      server,
      sourceId,
      workspace,
    ],
  );

  useEffect(() => {
    void fetchPreview();
    return () => {
      activeControllerRef.current?.abort();
      activeControllerRef.current = null;
      onUnlockedRef.current?.(null);
    };
  }, [fetchPreview]);

  return {
    name,
    sourceId,
    state,
    retry: useCallback(() => {
      void fetchPreview();
    }, [fetchPreview]),
    unlock: useCallback(
      (password: string) => {
        if (!password) return;
        void fetchPreview(password);
      },
      [fetchPreview],
    ),
  };
}

function OfficePreviewPasswordPrompt({
  invalid,
  onUnlock,
}: {
  readonly invalid: boolean;
  readonly onUnlock: (password: string) => void;
}) {
  const t = useI18n();
  const [password, setPassword] = useState("");

  useEffect(() => {
    return () => {
      setPassword("");
    };
  }, []);

  const submit = (value: string) => {
    if (!value) return;
    setPassword("");
    onUnlock(value);
  };

  return (
    <Stack data-testid="office-preview-password-form">
      <Notice
        tone={invalid ? "error" : "warning"}
        title={t["com.myoxus.office.password.title"]()}
      >
        {invalid
          ? t["com.myoxus.import.text-doc.invalid-password"]()
          : t["com.myoxus.office.preview.password-required"]()}
      </Notice>
      <PasswordInput
        value={password}
        onChange={setPassword}
        onEnter={submit}
        placeholder={t["com.myoxus.office.password.placeholder"]()}
        aria-label={t["com.myoxus.office.password.placeholder"]()}
        status={invalid ? "error" : "default"}
        autoComplete="off"
        data-testid="office-preview-password-input"
      />
      <Group>
        <Button
          variant="primary"
          disabled={!password}
          data-testid="office-preview-password-submit"
          onClick={() => submit(password)}
        >
          {t["com.myoxus.office.preview.unlock"]()}
        </Button>
      </Group>
    </Stack>
  );
}

function OfficePreviewDocumentBody({
  document,
}: {
  readonly document: OfficePreviewDocument;
}) {
  const t = useI18n();

  return (
    <Stack data-testid="office-preview-content">
      {document.truncated ? (
        <Notice tone="warning" data-testid="office-preview-truncated">
          {t["com.myoxus.office.preview.truncated"]()}
        </Notice>
      ) : null}
      {document.warnings.length > 0 ? (
        <Notice
          tone="warning"
          title={t["com.myoxus.conversion.limited"]()}
          data-testid="office-preview-warnings"
        >
          <ConversionDiagnostics
            warnings={[...document.warnings]}
            bestEffort={document.bestEffort}
          />
        </Notice>
      ) : null}
      <Typography>
        <Stack>
          {document.title ? <Title order={1}>{document.title}</Title> : null}
          {renderStructuredPreviewBlocks(document.blocks, "body")}
          {document.footnotes.length > 0 ? (
            <>
              <Divider />
              <Title order={5}>
                {t["com.myoxus.office.preview.footnotes"]()}
              </Title>
              <Stack>
                {document.footnotes.map((footnote, index) => (
                  <Stack key={`fn-${footnote.label}-${index}`}>
                    <MyoxusText tone="secondary" typographySlot="body-small">
                      [{footnote.label}]
                    </MyoxusText>
                    {renderStructuredPreviewBlocks(
                      footnote.blocks,
                      `fn-${index}`,
                    )}
                  </Stack>
                ))}
              </Stack>
            </>
          ) : null}
        </Stack>
      </Typography>
    </Stack>
  );
}

export interface OfficeAttachmentPreviewProps extends AttachmentViewerProps {
  /** Called ephemerally with the verified password after unlocking a protected
   * preview so sibling one-click conversion can reuse it without re-prompting. */
  readonly onUnlockedPassword?: (password: string | null) => void;
}

/**
 * Full-page and Peek-modal structured Office attachment preview rendered
 * purely through `@myoxus/ui-facade` with selectable text, Light/Dark theme
 * parity, and browser-isolated SVG `<img>` rendering.
 */
export function OfficeAttachmentPreview({
  model,
  onUnlockedPassword,
}: OfficeAttachmentPreviewProps) {
  const t = useI18n();
  const selectText = useAttachmentTextSelection();
  const { name, state, retry, unlock } = useOfficePreview(
    model,
    onUnlockedPassword,
  );

  const handleDownload = useCallback(() => {
    void download(model);
  }, [model]);

  if (state.status === "loading" || state.status === "uploading") {
    return (
      <AttachmentViewerErrorRoot data-testid="office-preview-loading">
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
      <AttachmentViewerErrorRoot data-testid="office-preview-offline">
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

  if (state.status === "empty" || state.status === "unreadable") {
    return (
      <AttachmentViewerErrorRoot data-testid="office-preview-error">
        <MediaPreviewIcon previewSize="file">
          <AttachmentIcon />
        </MediaPreviewIcon>
        <AttachmentViewerErrorTitle>
          {t["com.myoxus.attachment.preview.error.title"]()}
        </AttachmentViewerErrorTitle>
        <AttachmentViewerErrorMessage>
          {state.status === "empty"
            ? t["com.myoxus.office.preview.empty"]()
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

  const isPasswordState =
    state.status === "password_required" || state.status === "invalid_password";

  return (
    <AttachmentViewerRoot data-testid="office-attachment-preview">
      <Scrollable.Viewport
        fill
        scrollbars="y"
        aria-label={name}
        {...(isPasswordState
          ? {}
          : {
              contentEditable: false,
              "data-range-sync-exclude": "true",
              style: SELECTABLE_TEXT_STYLE,
              ...selectText,
            })}
      >
        <PageContentRail scroll width="narrow">
          <Paper withBorder p={isPasswordState ? "lg" : "xl"}>
            {isPasswordState ? (
              <OfficePreviewPasswordPrompt
                invalid={state.status === "invalid_password"}
                onUnlock={unlock}
              />
            ) : (
              <OfficePreviewDocumentBody document={state.document} />
            )}
          </Paper>
        </PageContentRail>
      </Scrollable.Viewport>
    </AttachmentViewerRoot>
  );
}

export interface OfficeAttachmentEmbeddedProps extends AttachmentViewerProps {
  readonly onOpenPeek?: () => void;
}

/**
 * Inline embedded Office document preview card for Page and Edgeless views,
 * preserving native text selection and offering a direct Peek Modal launch.
 */
export function OfficeAttachmentEmbedded({
  model,
  onOpenPeek,
}: OfficeAttachmentEmbeddedProps) {
  const t = useI18n();
  const inSurface = model.parent?.flavour === "myoxus:surface";
  const selectText = useAttachmentTextSelection();
  const { name, state, retry, unlock } = useOfficePreview(model);
  const formatBadge = officeFileFormatBadge(name, model.props?.type);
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

  return (
    <ReferenceCard
      size="preview"
      contained={inSurface}
      fullHeight={inSurface}
      icon={<FileTextIcon />}
      title={name}
      status={formatBadge ? <Badge>{formatBadge}</Badge> : undefined}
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
      data-testid="office-attachment-embedded"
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
        ) : state.status === "password_required" ||
          state.status === "invalid_password" ? (
          <OfficePreviewPasswordPrompt
            invalid={state.status === "invalid_password"}
            onUnlock={unlock}
          />
        ) : state.status === "empty" || state.status === "unreadable" ? (
          <Group>
            <MyoxusText tone="secondary">
              {state.status === "empty"
                ? t["com.myoxus.office.preview.empty"]()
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
          <OfficePreviewDocumentBody document={state.document} />
        )}
      </Scrollable.Viewport>
    </ReferenceCard>
  );
}
