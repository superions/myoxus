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
  ExternalLinkIcon,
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
  Blockquote,
  Box,
  Button,
  Checkbox,
  Code,
  Divider,
  Group,
  IconButton,
  Image,
  List,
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
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  TableScrollContainer,
  Text,
  Title,
  Typography,
} from "@myoxus/ui-facade";
import type { AttachmentBlockModel } from "@virgultum/editor/model";
import {
  type CSSProperties,
  Fragment,
  type MouseEvent,
  type ReactNode,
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
import { useAttachmentTextSelection } from "../text/use-text-selection";

export interface OfficePreviewInline {
  readonly text: string;
  readonly bold?: boolean;
  readonly italic?: boolean;
  readonly strike?: boolean;
  readonly code?: boolean;
  readonly link?: string;
  readonly footnoteLabel?: string;
}

export interface OfficePreviewListItem {
  readonly text: readonly OfficePreviewInline[];
  readonly checked?: boolean;
  readonly children?: readonly OfficePreviewBlock[];
}

export interface OfficePreviewFootnote {
  readonly label: string;
  readonly blocks: readonly OfficePreviewBlock[];
}

export type OfficePreviewBlock =
  | {
      readonly kind: "heading";
      readonly level: number;
      readonly text: readonly OfficePreviewInline[];
    }
  | {
      readonly kind: "paragraph";
      readonly text: readonly OfficePreviewInline[];
    }
  | {
      readonly kind: "list";
      readonly listKind: "bulleted" | "numbered" | "todo" | string;
      readonly items: readonly OfficePreviewListItem[];
    }
  | {
      readonly kind: "quote";
      readonly text: readonly OfficePreviewInline[];
    }
  | {
      readonly kind: "callout";
      readonly title?: string;
      readonly text: readonly OfficePreviewInline[];
      readonly children?: readonly OfficePreviewBlock[];
    }
  | {
      readonly kind: "code";
      readonly language?: string;
      readonly text: string;
    }
  | {
      readonly kind: "table";
      readonly rows: readonly (readonly (readonly OfficePreviewInline[])[])[];
      readonly headerRows: number;
    }
  | {
      readonly kind: "image";
      readonly dataUri: string;
      readonly mime: string;
      readonly alt: string;
    }
  | {
      readonly kind: "divider";
    }
  | {
      readonly kind: "bookmark";
      readonly url: string;
      readonly title: string;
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

// The attachment host sets `user-select: none`; preview prose must stay selectable.
const SELECTABLE_TEXT_STYLE: CSSProperties = { userSelect: "text" };

const SAFE_PREVIEW_IMAGE_URI =
  /^data:image\/(?:svg\+xml|png|jpeg|webp|gif);base64,[A-Za-z0-9+/=\s]+$/;

/**
 * Defense-in-depth URL allowlist matching the server preview contract: only
 * `http:`, `https:`, and `mailto:` destinations may become clickable links.
 */
export function safePreviewHref(value: string): string | undefined {
  try {
    const url = new URL(value);
    return url.protocol === "https:" ||
      url.protocol === "http:" ||
      url.protocol === "mailto:"
      ? url.href
      : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Validates that an inline preview image URI is a strictly base64-encoded
 * sanitized SVG or safe raster data URI before passing it to `<img>`.
 */
export function safePreviewImageUri(value: string): string | undefined {
  const trimmed = value.trim();
  return SAFE_PREVIEW_IMAGE_URI.test(trimmed) ? trimmed : undefined;
}

function clampHeadingOrder(level: number): 1 | 2 | 3 | 4 | 5 | 6 {
  if (level <= 1) return 1;
  if (level === 2) return 2;
  if (level === 3) return 3;
  if (level === 4) return 4;
  if (level === 5) return 5;
  return 6;
}

function renderInlines(runs: readonly OfficePreviewInline[]): ReactNode {
  return runs.map((run, index) => {
    let content: ReactNode = run.text;
    if (run.code) {
      content = <Code>{content}</Code>;
    }
    if (run.bold) {
      content = (
        <Text component="strong" span fw={600} inherit>
          {content}
        </Text>
      );
    }
    if (run.italic) {
      content = (
        <Text component="em" span fs="italic" inherit>
          {content}
        </Text>
      );
    }
    if (run.strike) {
      content = (
        <Text component="del" span td="line-through" inherit>
          {content}
        </Text>
      );
    }
    if (run.link) {
      const href = safePreviewHref(run.link);
      if (href) {
        content = (
          <a href={href} target="_blank" rel="noopener noreferrer">
            {content}
          </a>
        );
      }
    }
    if (run.footnoteLabel) {
      content = (
        <>
          {content}
          <sup>[{run.footnoteLabel}]</sup>
        </>
      );
    }
    return <Fragment key={index}>{content}</Fragment>;
  });
}

const MAX_PREVIEW_RENDER_DEPTH = 16;

function renderBlocks(
  blocks: readonly OfficePreviewBlock[],
  keyPrefix: string,
  depth = 0,
): ReactNode {
  if (depth >= MAX_PREVIEW_RENDER_DEPTH) return null;
  return blocks.map((block, index) => {
    const key = `${keyPrefix}-${index}`;
    switch (block.kind) {
      case "heading":
        return (
          <Title key={key} order={clampHeadingOrder(block.level)}>
            {renderInlines(block.text)}
          </Title>
        );
      case "paragraph":
        return (
          <MyoxusText key={key} component="p">
            {renderInlines(block.text)}
          </MyoxusText>
        );
      case "list":
        if (block.listKind === "todo") {
          return (
            <Stack key={key}>
              {block.items.map((item, itemIdx) => (
                <Stack key={`${key}-item-${itemIdx}`}>
                  <Checkbox
                    checked={Boolean(item.checked)}
                    disabled
                    label={renderInlines(item.text)}
                  />
                  {item.children && item.children.length > 0 ? (
                    <Box pl="md">
                      {renderBlocks(
                        item.children,
                        `${key}-item-${itemIdx}`,
                        depth + 1,
                      )}
                    </Box>
                  ) : null}
                </Stack>
              ))}
            </Stack>
          );
        }
        if (block.listKind === "numbered") {
          return (
            <List key={key} type="ordered" withPadding listStyleType="decimal">
              {block.items.map((item, itemIdx) => (
                <List.Item key={`${key}-item-${itemIdx}`}>
                  {renderInlines(item.text)}
                  {item.children && item.children.length > 0
                    ? renderBlocks(
                        item.children,
                        `${key}-item-${itemIdx}`,
                        depth + 1,
                      )
                    : null}
                </List.Item>
              ))}
            </List>
          );
        }
        return (
          <List
            key={key}
            type="unordered"
            withPadding
            listStyleType={depth === 0 ? "disc" : "circle"}
          >
            {block.items.map((item, itemIdx) => (
              <List.Item key={`${key}-item-${itemIdx}`}>
                {renderInlines(item.text)}
                {item.children && item.children.length > 0
                  ? renderBlocks(
                      item.children,
                      `${key}-item-${itemIdx}`,
                      depth + 1,
                    )
                  : null}
              </List.Item>
            ))}
          </List>
        );
      case "quote":
        return <Blockquote key={key}>{renderInlines(block.text)}</Blockquote>;
      case "callout":
        return (
          <Notice key={key} title={block.title || undefined}>
            <Stack>
              {block.text.length > 0 ? (
                <MyoxusText component="p">
                  {renderInlines(block.text)}
                </MyoxusText>
              ) : null}
              {block.children && block.children.length > 0
                ? renderBlocks(block.children, `${key}-callout`, depth + 1)
                : null}
            </Stack>
          </Notice>
        );
      case "code":
        return (
          <Code key={key} block>
            {block.text}
          </Code>
        );
      case "table": {
        const headerCount = Math.min(block.headerRows, block.rows.length);
        const headerRows = block.rows.slice(0, headerCount);
        const bodyRows = block.rows.slice(headerCount);
        return (
          <TableScrollContainer key={key}>
            <Table withTableBorder withColumnBorders>
              {headerRows.length > 0 ? (
                <TableHeader>
                  {headerRows.map((row, rowIdx) => (
                    <TableRow key={`${key}-hr-${rowIdx}`}>
                      {row.map((cell, cellIdx) => (
                        <TableHead key={`${key}-hc-${rowIdx}-${cellIdx}`}>
                          {renderInlines(cell)}
                        </TableHead>
                      ))}
                    </TableRow>
                  ))}
                </TableHeader>
              ) : null}
              {bodyRows.length > 0 ? (
                <TableBody>
                  {bodyRows.map((row, rowIdx) => (
                    <TableRow key={`${key}-br-${rowIdx}`}>
                      {row.map((cell, cellIdx) => (
                        <TableCell key={`${key}-bc-${rowIdx}-${cellIdx}`}>
                          {renderInlines(cell)}
                        </TableCell>
                      ))}
                    </TableRow>
                  ))}
                </TableBody>
              ) : null}
            </Table>
          </TableScrollContainer>
        );
      }
      case "image": {
        const safeUri = safePreviewImageUri(block.dataUri);
        if (!safeUri) {
          return block.alt ? (
            <MyoxusText key={key} tone="secondary">
              {block.alt}
            </MyoxusText>
          ) : null;
        }
        return (
          <Box key={key}>
            <Image
              src={safeUri}
              alt={block.alt || ""}
              fit="contain"
              w="auto"
              maw="100%"
            />
          </Box>
        );
      }
      case "divider":
        return <Divider key={key} />;
      case "bookmark": {
        const href = safePreviewHref(block.url);
        return (
          <Paper key={key} withBorder p="xs">
            <Group wrap="nowrap">
              <ExternalLinkIcon />
              {href ? (
                <MyoxusText
                  component="a"
                  href={href}
                  target="_blank"
                  rel="noopener noreferrer"
                  tone="link"
                >
                  {block.title || href}
                </MyoxusText>
              ) : (
                <MyoxusText tone="secondary">{block.title}</MyoxusText>
              )}
            </Group>
          </Paper>
        );
      }
      default:
        return null;
    }
  });
}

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
          ? t["com.myoxus.import.word.invalid-password"]()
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
          {renderBlocks(document.blocks, "body")}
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
                    {renderBlocks(footnote.blocks, `fn-${index}`)}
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
