// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { NavigateContext } from "@myoxus/core/components/hooks/use-navigate-helper";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import {
  DocsService,
  type EmailAddress,
  type EmailPreviewDocument,
} from "@myoxus/core/modules/doc/services/docs";
import { ConversionDiagnostics } from "@myoxus/core/modules/file-export/conversion-diagnostics";
import {
  formatRegionalDateTime,
  normalizeDateFormatPreference,
  normalizeTimeFormatPreference,
  type RegionalFormatPreferences,
} from "@myoxus/core/modules/i18n";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { DefaultServerService } from "@myoxus/core/modules/server/services/default-server";
import { UserPreferencesService } from "@myoxus/core/modules/server/services/user-preferences";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import {
  AttachmentIcon,
  CenterPeekIcon,
  DownloadIcon,
  EditIcon,
  MailIcon,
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
  Tooltip,
  Typography,
  notify,
} from "@myoxus/ui-facade";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import {
  type MouseEvent,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { download, formatAttachmentSize } from "../attachment-actions";
import type { AttachmentViewerProps } from "../contracts";
import {
  renderStructuredPreviewBlocks,
  SELECTABLE_TEXT_STYLE,
} from "../shared/structured-preview-blocks";
import { useAttachmentTextSelection } from "../text/use-text-selection";

type EmailPreviewState =
  | { readonly status: "uploading" }
  | { readonly status: "offline" }
  | { readonly status: "loading" }
  | { readonly status: "empty" }
  | { readonly status: "unreadable" }
  | { readonly status: "ready"; readonly document: EmailPreviewDocument };

/**
 * Resolve a normalized `.eml` or `.msg` filename for server preview/import
 * requests when the attachment metadata only carries a MIME type.
 */
export function normalizeEmailFilename(
  name?: string | null,
  mime?: string | null,
): string {
  const leaf = ((name ?? "").trim().split(/[\\/]/).pop() ?? "").trim();
  const lower = leaf.toLowerCase();
  if (lower.endsWith(".eml") || lower.endsWith(".msg")) {
    const ext = lower.slice(-4);
    const stem = leaf.slice(0, -4).trim();
    if (stem.length > 0 && !/^\.+$/.test(stem)) {
      return leaf;
    }
    return `message${ext}`;
  }
  const normalizedMime = (mime ?? "")
    .trim()
    .toLowerCase()
    .split(";")[0]
    ?.trim();
  const ext = normalizedMime === "application/vnd.ms-outlook" ? ".msg" : ".eml";
  const cleanedStem = leaf.replace(/\.+$/, "").trim();
  return cleanedStem.length > 0 && !/^\.+$/.test(cleanedStem)
    ? `${cleanedStem}${ext}`
    : `message${ext}`;
}

/**
 * Short uppercase format badge (`EML` or `MSG`) for header and embedded card chrome.
 */
export function emailFileFormatBadge(
  name?: string | null,
  mime?: string | null,
): "EML" | "MSG" | null {
  const leaf = ((name ?? "").trim().split(/[\\/]/).pop() ?? "").trim();
  const lower = leaf.toLowerCase();
  if (lower.endsWith(".msg")) return "MSG";
  if (lower.endsWith(".eml")) return "EML";
  const normalizedMime = (mime ?? "")
    .trim()
    .toLowerCase()
    .split(";")[0]
    ?.trim();
  if (normalizedMime === "application/vnd.ms-outlook") return "MSG";
  if (normalizedMime === "message/rfc822") return "EML";
  return null;
}

/**
 * Format an array of parsed e-mail mailbox descriptors for display.
 */
export function formatEmailAddressList(
  addresses: readonly EmailAddress[],
): string {
  return addresses
    .map((entry) => {
      const name = entry.name?.trim();
      const address = entry.address.trim();
      if (name && address && name.toLowerCase() !== address.toLowerCase()) {
        return `${name} <${address}>`;
      }
      return name || address;
    })
    .filter(Boolean)
    .join(", ");
}

function useSafeRegionalFormatPreferences(): RegionalFormatPreferences {
  const t = useI18n();
  const workspaceServer = useServiceOptional(WorkspaceServerService);
  const defaultServerService = useServiceOptional(DefaultServerService);
  const wsServer = useLiveData(workspaceServer?.server$);
  const defaultServer = useLiveData(defaultServerService?.server$);
  const activeServer = wsServer ?? defaultServer;
  const userPrefsService = useMemo(() => {
    try {
      return activeServer?.scope.get(UserPreferencesService);
    } catch {
      return undefined;
    }
  }, [activeServer]);
  const prefs = useLiveData(userPrefsService?.userPreferences$);
  const effective = prefs?.effectiveValues;

  return useMemo(() => {
    const browserTimezone =
      Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
    return {
      locale: effective?.locale ?? t.language ?? "en",
      timezone: effective?.timezone ?? browserTimezone,
      dateFormat: normalizeDateFormatPreference(effective?.dateFormat),
      timeFormat: normalizeTimeFormatPreference(effective?.timeFormat),
    };
  }, [
    effective?.dateFormat,
    effective?.locale,
    effective?.timeFormat,
    effective?.timezone,
    t.language,
  ]);
}

/**
 * Resolves the owning document ID for an attachment block when it belongs to
 * an active non-database workspace document so the server can enforce
 * document-level read ACLs on blob preview and conversion requests.
 */
export function resolveOptionalSourceDocId(
  model: AttachmentBlockModel,
  workspaceId: string | undefined,
  docsService: DocsService | undefined,
): string | undefined {
  const rawStoreId =
    typeof model.store?.id === "string" ? model.store.id.trim() : "";
  const storeWorkspaceId = (
    model.store as { workspace?: { id?: string } } | undefined
  )?.workspace?.id;
  if (
    rawStoreId.length > 0 &&
    !rawStoreId.startsWith("db$") &&
    Boolean(workspaceId) &&
    storeWorkspaceId === workspaceId &&
    (!docsService?.list?.doc$ ||
      Boolean(docsService.list.doc$(rawStoreId).value))
  ) {
    return rawStoreId;
  }
  return undefined;
}

function useEmailPreview(model: AttachmentBlockModel) {
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const workspaceServer = useServiceOptional(WorkspaceServerService);
  const server = useLiveData(workspaceServer?.server$);
  const docsService = useServiceOptional(DocsService);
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

  const [state, setState] = useState<EmailPreviewState>(() =>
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

    const normalizedFilename = normalizeEmailFilename(name, model.props?.type);
    const sourceDocId = resolveOptionalSourceDocId(
      model,
      workspace.id,
      docsService,
    );

    try {
      if (!docsService) {
        setState({ status: "offline" });
        return;
      }
      const outcome = await docsService.previewEmailAttachment({
        blobKey: sourceId,
        filename: normalizedFilename,
        ...(sourceDocId ? { docId: sourceDocId } : {}),
        signal: controller.signal,
      });
      if (controller.signal.aborted) return;
      setState(outcome);
    } catch {
      if (!controller.signal.aborted) {
        setState({ status: "unreadable" });
      }
    }
  }, [
    blobStateReady,
    blobUploading,
    docsService,
    model,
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
    blobStateReady,
    blobUploading,
    state,
    retry: useCallback(() => {
      void fetchPreview();
    }, [fetchPreview]),
  };
}

function useEmailEmbeddedConvertAction(
  model: AttachmentBlockModel,
  sourceId: string | undefined,
  name: string,
  blobStateReady: boolean,
  blobUploading: boolean,
) {
  const t = useI18n();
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
  const latestTargetRef = useRef({ modelId: model.id, sourceId });
  latestTargetRef.current = { modelId: model.id, sourceId };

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
    if (online && guardService) {
      guardService.revalidateWorkspacePermissionIfMissing?.(
        "Workspace_CreateDoc",
      );
    }
  }, [guardService, online]);

  const disabledReason = useMemo(() => {
    if (!sourceId || !blobStateReady || blobUploading) {
      return t["com.myoxus.office.convert-to-page.uploading"]();
    }
    if (!online || !workspace || workspace.flavour === "local" || !server) {
      return t["com.myoxus.email.preview.convert-unavailable"]();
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
    online,
    server,
    sourceId,
    t,
    workspace,
  ]);

  const handleConvert = useCallback(
    (event?: MouseEvent) => {
      event?.stopPropagation();
      if (disabledReason || !docsService || !sourceId || converting) {
        return;
      }
      setConverting(true);
      const origin = workbench?.location$?.value?.pathname ?? "/";
      const originView = workbench?.activeView$?.value;
      const requestModelId = model.id;
      const requestSourceId = sourceId;
      const jump = (workspaceId: string, docId: string) => {
        peekView?.close();
        if (navigate) {
          void navigate(`/workspace/${workspaceId}/${docId}`);
        } else {
          workbench?.open(`/${docId}`);
        }
      };
      const sourceDocId = resolveOptionalSourceDocId(
        model,
        workspace?.id,
        docsService,
      );
      void docsService
        .importEmailFromBlob({
          blobKey: sourceId,
          filename: normalizeEmailFilename(name, model.props?.type),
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
              latestTargetRef.current.modelId === requestModelId &&
              latestTargetRef.current.sourceId === requestSourceId;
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
                  result.title || t["com.myoxus.import.status.success.title"](),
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
                  result.title || t["com.myoxus.import.status.success.title"](),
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
    },
    [
      converting,
      disabledReason,
      docsService,
      model,
      name,
      navigate,
      peekView,
      sourceId,
      t,
      workbench,
      workspace?.id,
    ],
  );

  return {
    converting,
    disabled: Boolean(disabledReason) || converting,
    disabledReason,
    label: t["com.myoxus.office.convert-to-page"](),
    handleConvert,
  };
}

function EmailHeaderRow({
  label,
  value,
}: {
  readonly label: string;
  readonly value: string;
}) {
  return (
    <Group gap="xs" align="baseline" wrap="nowrap" miw={0}>
      <MyoxusText tone="secondary" typographySlot="dense-label" flexShrink={0}>
        {label}:
      </MyoxusText>
      <MyoxusText
        typographySlot="body-small"
        minWidth={0}
        style={{
          ...SELECTABLE_TEXT_STYLE,
          flex: 1,
          overflowWrap: "anywhere",
        }}
      >
        {value}
      </MyoxusText>
    </Group>
  );
}

function EmailPreviewDocumentBody({
  document,
  compact = false,
}: {
  readonly document: EmailPreviewDocument;
  readonly compact?: boolean;
}) {
  const t = useI18n();
  const regionalPrefs = useSafeRegionalFormatPreferences();
  const fromLine = formatEmailAddressList(document.from);
  const toLine = formatEmailAddressList(document.to);
  const ccLine = formatEmailAddressList(document.cc);
  const formattedDate = useMemo(() => {
    if (!document.date) return null;
    return formatRegionalDateTime(document.date, regionalPrefs);
  }, [document.date, regionalPrefs]);
  const formatBadge = document.format ? document.format.toUpperCase() : null;
  const displaySubject =
    document.subject.trim() || t["com.myoxus.email.header.no-subject"]();
  const hasMetadataRows = Boolean(
    fromLine || toLine || ccLine || formattedDate,
  );

  const metadataRows = (
    <>
      {fromLine ? (
        <EmailHeaderRow
          label={t["com.myoxus.email.header.from"]()}
          value={fromLine}
        />
      ) : null}
      {toLine ? (
        <EmailHeaderRow
          label={t["com.myoxus.email.header.to"]()}
          value={toLine}
        />
      ) : null}
      {ccLine ? (
        <EmailHeaderRow
          label={t["com.myoxus.email.header.cc"]()}
          value={ccLine}
        />
      ) : null}
      {formattedDate ? (
        <EmailHeaderRow label={t["Date"]()} value={formattedDate} />
      ) : null}
    </>
  );

  return (
    <Stack gap="md" data-testid="email-preview-content" miw={0}>
      {compact ? (
        hasMetadataRows ? (
          <>
            <Stack gap="xs" data-testid="email-preview-header" miw={0}>
              {metadataRows}
            </Stack>
            <Divider />
          </>
        ) : null
      ) : (
        <Paper withBorder p="md" data-testid="email-preview-header">
          <Stack gap="xs" miw={0}>
            <Group
              justify="space-between"
              align="flex-start"
              wrap="nowrap"
              gap="sm"
              miw={0}
            >
              <Group
                gap="xs"
                align="center"
                wrap="nowrap"
                miw={0}
                style={{ flex: 1 }}
              >
                <Box
                  component="span"
                  style={{ flexShrink: 0, display: "inline-flex" }}
                >
                  <MailIcon />
                </Box>
                <Title
                  order={3}
                  style={{ minWidth: 0, overflowWrap: "anywhere" }}
                >
                  {displaySubject}
                </Title>
              </Group>
              {formatBadge ? (
                <Badge fixed data-testid="email-preview-format-badge">
                  {formatBadge}
                </Badge>
              ) : null}
            </Group>
            {metadataRows}
          </Stack>
        </Paper>
      )}

      {document.remoteImagesBlocked ? (
        <Notice tone="info" data-testid="email-preview-remote-images-blocked">
          {t["com.myoxus.email.preview.remote-images-blocked"]()}
        </Notice>
      ) : null}

      {document.truncated ? (
        <Notice tone="warning" data-testid="email-preview-truncated">
          {t["com.myoxus.office.preview.truncated"]()}
        </Notice>
      ) : null}

      {document.warnings.length > 0 ? (
        <Notice
          tone="warning"
          title={t["com.myoxus.conversion.limited"]()}
          data-testid="email-preview-warnings"
        >
          <ConversionDiagnostics warnings={[...document.warnings]} />
        </Notice>
      ) : null}

      <Typography>
        <Stack>{renderStructuredPreviewBlocks(document.blocks, "email")}</Stack>
      </Typography>

      {document.attachments.length > 0 ? (
        <>
          <Divider />
          <Stack gap="xs" data-testid="email-preview-attachments" miw={0}>
            <Title order={5}>{t["com.myoxus.common.attachments"]()}</Title>
            {document.attachments.map((att, index) => {
              const formattedSize = formatAttachmentSize(att.size);
              return (
                <Paper
                  key={`email-att-${index}-${att.filename}`}
                  withBorder
                  p="xs"
                >
                  <Group
                    justify="space-between"
                    align="center"
                    wrap="wrap"
                    gap="xs"
                    miw={0}
                  >
                    <Group
                      gap="xs"
                      wrap="nowrap"
                      miw={0}
                      style={{ flex: "1 1 auto" }}
                    >
                      <Box
                        component="span"
                        style={{ flexShrink: 0, display: "inline-flex" }}
                      >
                        <AttachmentIcon />
                      </Box>
                      <MyoxusText
                        typographySlot="body-small"
                        truncate
                        title={att.filename}
                        minWidth={0}
                        style={SELECTABLE_TEXT_STYLE}
                      >
                        {att.filename}
                      </MyoxusText>
                    </Group>
                    <Group
                      gap="xs"
                      wrap="nowrap"
                      miw={0}
                      style={{ maxWidth: "100%" }}
                    >
                      {formattedSize ? (
                        <MyoxusText
                          tone="secondary"
                          typographySlot="body-small"
                          flexShrink={0}
                        >
                          {formattedSize}
                        </MyoxusText>
                      ) : null}
                      {att.mime ? (
                        <Badge truncate title={att.mime}>
                          {att.mime}
                        </Badge>
                      ) : null}
                    </Group>
                  </Group>
                </Paper>
              );
            })}
          </Stack>
        </>
      ) : null}
    </Stack>
  );
}

/**
 * Full-page and Peek-modal structured `.eml` / `.msg` attachment reader
 * rendered strictly through `@myoxus/ui-facade` with selectable text, Light/Dark
 * theme parity, and blocked remote tracking-pixel notice.
 */
export function EmailAttachmentPreview({ model }: AttachmentViewerProps) {
  const t = useI18n();
  const selectText = useAttachmentTextSelection();
  const { name, state, retry } = useEmailPreview(model);

  const handleDownload = useCallback(() => {
    void download(model);
  }, [model]);

  if (state.status === "loading" || state.status === "uploading") {
    return (
      <AttachmentViewerErrorRoot data-testid="email-preview-loading">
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
      <AttachmentViewerErrorRoot data-testid="email-preview-offline">
        <MediaPreviewIcon previewSize="file">
          <MailIcon />
        </MediaPreviewIcon>
        <AttachmentViewerErrorTitle>
          {t["com.myoxus.attachment.preview.error.title"]()}
        </AttachmentViewerErrorTitle>
        <AttachmentViewerErrorMessage>
          {t["com.myoxus.email.preview.offline"]()}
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
      <AttachmentViewerErrorRoot data-testid="email-preview-error">
        <MediaPreviewIcon previewSize="file">
          <MailIcon />
        </MediaPreviewIcon>
        <AttachmentViewerErrorTitle>
          {t["com.myoxus.attachment.preview.error.title"]()}
        </AttachmentViewerErrorTitle>
        <AttachmentViewerErrorMessage>
          {state.status === "empty"
            ? t["com.myoxus.email.preview.empty"]()
            : t["com.myoxus.email.preview.unreadable"]()}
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
    <AttachmentViewerRoot data-testid="email-attachment-preview">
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
          <Paper withBorder p="xl">
            <EmailPreviewDocumentBody document={state.document} />
          </Paper>
        </PageContentRail>
      </Scrollable.Viewport>
    </AttachmentViewerRoot>
  );
}

export interface EmailAttachmentEmbeddedProps extends AttachmentViewerProps {
  readonly onOpenPeek?: () => void;
}

/**
 * Inline embedded `.eml` / `.msg` preview card for Page and Edgeless views,
 * preserving native text selection and exposing Download, Peek View, and
 * "Convert to editable page" actions.
 */
export function EmailAttachmentEmbedded({
  model,
  onOpenPeek,
}: EmailAttachmentEmbeddedProps) {
  const t = useI18n();
  const inSurface = model.parent?.flavour === "myoxus:surface";
  const selectText = useAttachmentTextSelection();
  const { name, sourceId, blobStateReady, blobUploading, state, retry } =
    useEmailPreview(model);
  const convertAction = useEmailEmbeddedConvertAction(
    model,
    sourceId,
    name,
    blobStateReady,
    blobUploading,
  );
  const formatBadge = emailFileFormatBadge(name, model.props?.type);
  const openPreviewLabel = t["com.myoxus.office.preview.open"]();
  const downloadLabel = t["com.myoxus.attachment.download"]();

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

  const cardTitle =
    state.status === "ready" && state.document.subject.trim()
      ? state.document.subject.trim()
      : name;

  return (
    <ReferenceCard
      size="preview"
      contained={inSurface}
      fullHeight={inSurface}
      icon={<MailIcon />}
      title={cardTitle}
      status={formatBadge ? <Badge fixed>{formatBadge}</Badge> : undefined}
      actions={
        <Group gap="xs" wrap="nowrap">
          <Tooltip
            content={convertAction.disabledReason ?? convertAction.label}
          >
            <span>
              <IconButton
                icon={<EditIcon />}
                aria-label={convertAction.label}
                disabled={convertAction.disabled}
                loading={convertAction.converting}
                data-testid="email-embedded-convert-to-page"
                onClick={convertAction.handleConvert}
              />
            </span>
          </Tooltip>
          <IconButton
            icon={<DownloadIcon />}
            aria-label={downloadLabel}
            tooltip={downloadLabel}
            data-testid="email-embedded-download"
            onClick={handleDownload}
          />
          {onOpenPeek ? (
            <IconButton
              icon={<CenterPeekIcon />}
              aria-label={openPreviewLabel}
              tooltip={openPreviewLabel}
              data-testid="email-embedded-open-peek"
              onClick={handleOpenPeek}
            />
          ) : null}
        </Group>
      }
      data-testid="email-attachment-embedded"
    >
      <Scrollable.Viewport
        autosize={!inSurface}
        fill={inSurface}
        maxHeight={inSurface ? undefined : "24em"}
        scrollbars="y"
        aria-label={cardTitle}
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
              {t["com.myoxus.email.preview.offline"]()}
            </Notice>
            <Group>
              <Button prefix={<DownloadIcon />} onClick={handleDownload}>
                {downloadLabel}
              </Button>
            </Group>
          </Stack>
        ) : state.status === "empty" || state.status === "unreadable" ? (
          <Group>
            <MyoxusText tone="secondary">
              {state.status === "empty"
                ? t["com.myoxus.email.preview.empty"]()
                : t["com.myoxus.email.preview.unreadable"]()}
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
              {downloadLabel}
            </Button>
          </Group>
        ) : (
          <EmailPreviewDocumentBody document={state.document} compact />
        )}
      </Scrollable.Viewport>
    </ReferenceCard>
  );
}
