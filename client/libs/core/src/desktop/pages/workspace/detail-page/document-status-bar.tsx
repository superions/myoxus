// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useDocumentLinkCounts } from "@myoxus/core/components/document-links/document-links-content";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import { DocService } from "@myoxus/core/modules/doc";
import { EditorService } from "@myoxus/core/modules/editor";
import { EditorSettingService } from "@myoxus/core/modules/editor-setting";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import {
  EditIcon,
  ExpandFullIcon,
  ExpandWideIcon,
  EyeIcon,
  LinkedPageIcon,
} from "@myoxus/icons/react";
import {
  LiveData,
  useLiveData,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import type {
  DocFrontendDocState,
  TransportConnectionState,
} from "@myoxus/storage";
import {
  Button,
  DocumentStatusBarSurface,
  Group,
  IconButton,
  MyoxusSegmentedControl,
  MyoxusText,
  StatusDot,
} from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

export type DocumentSyncBadgeStatus =
  | "synced"
  | "saving"
  | "connecting"
  | "reconnecting"
  | "offline"
  | "pending_offline"
  | "auth_required"
  | "error";

/**
 * Derive a truthful document synchronization badge status by combining Yjs
 * per-document state with the workspace transport connection and browser
 * online status. Never reports `"synced"` unless the server has durably
 * acknowledged the document AND the transport is live and online.
 */
export function deriveDocumentSyncStatus(
  docState:
    | (Pick<
        DocFrontendDocState,
        "synced" | "syncing" | "updating" | "syncRetrying"
      > & { syncErrorMessage?: string | null })
    | null,
  connectionState: Pick<TransportConnectionState, "phase"> | null,
  online: boolean,
): DocumentSyncBadgeStatus {
  const phase = connectionState?.phase;
  if (phase === "auth_required") {
    return "auth_required";
  }
  const hasPendingWork = Boolean(
    docState &&
    (!docState.synced ||
      docState.updating ||
      docState.syncing ||
      docState.syncRetrying),
  );
  if (phase === "offline" || !online) {
    return hasPendingWork ? "pending_offline" : "offline";
  }
  if (phase === "reconnecting") {
    return "reconnecting";
  }
  if (phase === "error") {
    return "error";
  }
  if (docState?.syncRetrying) {
    return "reconnecting";
  }
  if (!phase || phase === "connecting" || !docState) {
    return "connecting";
  }
  if (
    docState.syncErrorMessage &&
    !docState.syncing &&
    !docState.updating &&
    !docState.syncRetrying
  ) {
    return "error";
  }
  if (hasPendingWork) {
    return "saving";
  }
  if (phase === "connected" && docState.synced && online) {
    return "synced";
  }
  return "saving";
}

const SYNC_STATUS_META = {
  synced: { tone: "success", urgent: false },
  saving: { tone: "info", urgent: false },
  connecting: { tone: "neutral", urgent: false },
  reconnecting: { tone: "warning", urgent: false },
  offline: { tone: "warning", urgent: false },
  pending_offline: { tone: "warning", urgent: false },
  auth_required: { tone: "error", urgent: true },
  error: { tone: "error", urgent: true },
} as const;

function syncStatusLabel(
  t: ReturnType<typeof useI18n>,
  status: DocumentSyncBadgeStatus,
): string {
  switch (status) {
    case "synced":
      return t["com.myoxus.common.synced"]();
    case "saving":
      return t["common.saving"]();
    case "connecting":
      return t["com.myoxus.connection.status.connecting"]();
    case "reconnecting":
      return t["com.myoxus.connection.status.reconnecting"]();
    case "offline":
      return t["com.myoxus.settings.workspace.state.offline"]();
    case "pending_offline":
      return t["com.myoxus.connection.status.pending-offline"]();
    case "auth_required":
      return t["com.myoxus.connection.status.auth-required"]();
    case "error":
      return t["com.myoxus.connection.status.error"]();
  }
}

export interface DocumentTextStats {
  readonly words: number;
  readonly characters: number;
  readonly readingMinutes: number;
}

const STATS_DEBOUNCE_MS = 250;
const WORDS_PER_MINUTE = 200;

function readStringValue(value: unknown): string {
  if (!value) return "";
  if (typeof value === "string") return value;
  if (typeof value === "object" && "toString" in value) {
    const str = String(value);
    return str === "[object Object]" ? "" : str;
  }
  return "";
}

function extractBlockTextSegments(block: {
  role?: string;
  text?: { toString(): string } | null;
  props?: Record<string, unknown>;
}): string[] {
  const segments: string[] = [];
  if (block.role === "content" && block.text) {
    const raw = block.text.toString().trim();
    if (raw) segments.push(raw);
  }
  const props = block.props;
  if (!props) return segments;

  // Table blocks store cell text inside `props.cells[key].text`
  const cells = props.cells;
  if (cells && typeof cells === "object") {
    for (const cell of Object.values(cells as Record<string, unknown>)) {
      if (!cell || typeof cell !== "object") continue;
      const cellText = readStringValue(
        (cell as { text?: unknown }).text,
      ).trim();
      if (cellText) segments.push(cellText);
    }
  }

  // Callout / frame / embed titles and media captions
  for (const field of ["caption", "description"] as const) {
    const value = readStringValue(props[field]).trim();
    if (value) segments.push(value);
  }
  if (block.role === "content" && !block.text && props.title) {
    const titleText = readStringValue(props.title).trim();
    if (titleText) segments.push(titleText);
  }

  return segments;
}

/**
 * Computes word count, character count, and estimated reading time across the
 * textual content blocks (including tables and captions) of a Virgultum page
 * store, excluding canvas surfaces.
 */
export function computeDocumentStats(store: Store): DocumentTextStats {
  const root = store.root;
  if (!root) {
    return { words: 0, characters: 0, readingMinutes: 0 };
  }

  let words = 0;
  let characters = 0;
  const stack = [...root.children];

  while (stack.length > 0) {
    const block = stack.pop();
    if (!block || block.flavour === "myoxus:surface") continue;
    if (block.children?.length) {
      for (let i = block.children.length - 1; i >= 0; i -= 1) {
        stack.push(block.children[i]!);
      }
    }
    const segments = extractBlockTextSegments(
      block as unknown as {
        role?: string;
        text?: { toString(): string } | null;
        props?: Record<string, unknown>;
      },
    );
    for (const raw of segments) {
      characters += raw.length;
      const tokens = raw.split(/\s+/).filter(Boolean);
      words += tokens.length;
    }
  }

  const readingMinutes =
    words > 0 ? Math.max(1, Math.ceil(words / WORDS_PER_MINUTE)) : 0;
  return { words, characters, readingMinutes };
}

function useDocumentTextStats(store: Store): DocumentTextStats {
  const [stats, setStats] = useState<DocumentTextStats>(() =>
    computeDocumentStats(store),
  );

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | null = null;
    const schedule = () => {
      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        setStats(computeDocumentStats(store));
      }, STATS_DEBOUNCE_MS);
    };

    setStats(computeDocumentStats(store));
    const readySub = store.slots.ready.subscribe(schedule);
    const updateSub = store.slots.blockUpdated.subscribe(schedule);
    return () => {
      if (timer !== null) clearTimeout(timer);
      readySub.unsubscribe();
      updateSub.unsubscribe();
    };
  }, [store]);

  return stats;
}

/**
 * Quiet bottom document status bar displaying live word/character counts,
 * reading time, clickable backlinks counter, and quick Reading/Width/Focus toggles.
 */
export function DocumentStatusBar({
  permissionReadonly,
}: {
  permissionReadonly: boolean;
}) {
  const t = useI18n();
  const doc = useService(DocService).doc;
  const editor = useService(EditorService).editor;
  const workbench = useService(WorkbenchService).workbench;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const appSidebar = useServiceOptional(AppSidebarService)?.sidebar;
  const editorSetting = useService(EditorSettingService).editorSetting;
  const online = useSystemOnline();

  const hasCloudEngine = Boolean(
    workspace &&
    workspace.flavour !== "local" &&
    workspace.engine &&
    (workspace.engine.started === undefined ||
      Boolean(workspace.engine.client)),
  );
  const docSyncState = useLiveData(
    useMemo(
      () =>
        hasCloudEngine && workspace
          ? LiveData.from(workspace.engine.doc.docState$(doc.id), null)
          : null,
      [doc.id, hasCloudEngine, workspace],
    ),
  );
  const connectionState = useLiveData(
    useMemo(
      () =>
        hasCloudEngine && workspace
          ? LiveData.from(workspace.engine.connection.state$, null)
          : null,
      [hasCloudEngine, workspace],
    ),
  );
  const syncStatus = hasCloudEngine
    ? deriveDocumentSyncStatus(docSyncState, connectionState, online)
    : null;
  const syncDisplay = syncStatus ? SYNC_STATUS_META[syncStatus] : null;

  const stats = useDocumentTextStats(doc.virgultumDoc);
  const { backlinkCount } = useDocumentLinkCounts(true);
  const readingMode = useLiveData(editor.readingMode$);
  const focusMode = useLiveData(workbench.focusMode$);
  const pageWidth = useLiveData(doc.pageWidth$);
  const defaultFullWidth = useLiveData(
    editorSetting.settings$.selector((s) => s.fullWidthLayout),
  );
  const isFullWidth = pageWidth
    ? pageWidth === "fullWidth"
    : Boolean(defaultFullWidth);

  const numberFormatter = useMemo(
    () => new Intl.NumberFormat(t.language),
    [t.language],
  );

  const handleOpenLinks = useCallback(() => {
    workbench.openContextPanel();
    workbench.activeView$.value?.showTool("links");
  }, [workbench]);

  const [focusTooltipSuppressed, setFocusTooltipSuppressed] = useState(false);

  const handleSelectReadingMode = useCallback(
    (nextMode: string) => {
      const nextReading = nextMode === "reading";
      if (typeof editor.setReadingMode === "function") {
        editor.setReadingMode(nextReading);
        return;
      }
      if (nextReading !== readingMode) {
        editor.toggleReadingMode();
      }
    },
    [editor, readingMode],
  );

  const handleTogglePageWidth = useCallback(() => {
    void doc.setPageWidth(isFullWidth ? "standard" : "fullWidth");
  }, [doc, isFullWidth]);

  const handleToggleFocusMode = useCallback(
    (event: ReactMouseEvent<HTMLButtonElement>) => {
      if (event.detail > 0) {
        setFocusTooltipSuppressed(true);
      }
      workbench.toggleFocusMode(appSidebar);
    },
    [appSidebar, workbench],
  );

  const clearFocusTooltipSuppression = useCallback(() => {
    setFocusTooltipSuppressed(false);
  }, []);

  const wordsLabel = t["com.myoxus.editor.status-bar.words"]({
    count: numberFormatter.format(stats.words),
  });
  const charsLabel = t["com.myoxus.editor.status-bar.characters"]({
    count: numberFormatter.format(stats.characters),
  });
  const readingTimeLabel =
    stats.readingMinutes > 0
      ? t["com.myoxus.editor.status-bar.reading-time"]({
          minutes: numberFormatter.format(stats.readingMinutes),
        })
      : null;

  return (
    <DocumentStatusBarSurface data-testid="document-status-bar">
      <Group align="center" gap="xs" justify="space-between" wrap="nowrap">
        <Group
          align="center"
          data-myoxus-ui-role="document-status-bar-metrics"
          flex="1 1 auto"
          gap="sm"
          miw={0}
          wrap="nowrap"
        >
          {syncStatus && syncDisplay ? (
            <Group
              align="center"
              gap="xs"
              wrap="nowrap"
              role={syncDisplay.urgent ? "alert" : "status"}
              aria-live={syncDisplay.urgent ? "assertive" : "polite"}
              data-testid="document-sync-status"
              data-sync-state={syncStatus}
            >
              <StatusDot
                tone={syncDisplay.tone}
                label={
                  <MyoxusText
                    component="span"
                    tone={syncDisplay.urgent ? "primary" : "secondary"}
                    typographySlot="caption"
                  >
                    {syncStatusLabel(t, syncStatus)}
                  </MyoxusText>
                }
              />
            </Group>
          ) : null}
          <MyoxusText
            component="span"
            tone="secondary"
            typographySlot="caption"
            data-testid="document-status-words"
          >
            {wordsLabel}
          </MyoxusText>
          <MyoxusText
            component="span"
            tone="secondary"
            typographySlot="caption"
            data-testid="document-status-characters"
          >
            {charsLabel}
          </MyoxusText>
          {readingTimeLabel ? (
            <MyoxusText
              component="span"
              tone="secondary"
              typographySlot="caption"
              data-testid="document-status-reading-time"
            >
              {readingTimeLabel}
            </MyoxusText>
          ) : null}
          <Button
            size="compact"
            variant="plain"
            prefix={<LinkedPageIcon />}
            onClick={handleOpenLinks}
            data-testid="document-status-backlinks"
          >
            {`${t["com.myoxus.page-properties.backlinks"]()} · ${numberFormatter.format(backlinkCount ?? 0)}`}
          </Button>
        </Group>

        <Group
          align="center"
          data-myoxus-ui-role="document-status-bar-actions"
          flex="0 0 auto"
          gap="xs"
          wrap="nowrap"
        >
          {!permissionReadonly ? (
            <MyoxusSegmentedControl
              layout="inline"
              size="xs"
              testId="document-status-reading-mode"
              aria-label={t["com.myoxus.editor.reading-mode.label"]()}
              value={readingMode ? "reading" : "editing"}
              onChange={handleSelectReadingMode}
              data={[
                {
                  value: "editing",
                  testId: "document-status-mode-editing",
                  label: (
                    <Group align="center" gap="2xs" wrap="nowrap">
                      <EditIcon aria-hidden />
                      <span>{t["com.myoxus.editor.editing-mode.short"]()}</span>
                    </Group>
                  ),
                },
                {
                  value: "reading",
                  testId: "document-status-mode-reading",
                  label: (
                    <Group align="center" gap="2xs" wrap="nowrap">
                      <EyeIcon aria-hidden />
                      <span>{t["com.myoxus.editor.reading-mode.short"]()}</span>
                    </Group>
                  ),
                },
              ]}
            />
          ) : null}
          {!permissionReadonly ? (
            <Button
              size="compact"
              variant={isFullWidth ? "secondary" : "plain"}
              prefix={<ExpandWideIcon />}
              onClick={handleTogglePageWidth}
              aria-pressed={isFullWidth}
              data-testid="document-status-page-width"
            >
              {isFullWidth
                ? t[
                    "com.myoxus.settings.editorSettings.page.default-page-width.full-width"
                  ]()
                : t[
                    "com.myoxus.settings.editorSettings.page.default-page-width.standard"
                  ]()}
            </Button>
          ) : null}
          <IconButton
            size="xs"
            variant={focusMode ? "soft" : "plain"}
            aria-pressed={focusMode}
            data-myoxus-ui-role="document-status-focus-toggle"
            aria-label={
              focusMode
                ? t["com.myoxus.editor.focus-mode.exit"]()
                : t["com.myoxus.editor.focus-mode.enter"]()
            }
            tooltip={
              focusMode
                ? t["com.myoxus.editor.focus-mode.exit"]()
                : t["com.myoxus.editor.focus-mode.enter"]()
            }
            tooltipShortcut={["$mod", "Shift", "\\"]}
            tooltipOptions={{ disabled: focusTooltipSuppressed }}
            onClick={handleToggleFocusMode}
            onPointerLeave={clearFocusTooltipSuppression}
            onMouseLeave={clearFocusTooltipSuppression}
            onBlur={clearFocusTooltipSuppression}
            data-testid="document-status-focus-mode"
          >
            <ExpandFullIcon />
          </IconButton>
        </Group>
      </Group>
    </DocumentStatusBarSurface>
  );
}
