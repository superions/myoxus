// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useDocumentOperations } from "@myoxus/core/components/hooks/myoxus/use-document-operations";
import { useExportWordDoc } from "@myoxus/core/components/hooks/myoxus/use-export-page";
import { useUserPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useDocumentViewContext } from "@myoxus/core/components/hooks/use-document-view-context";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { MoveToTrash } from "@myoxus/core/components/page-list";
import { TrashPageFooter } from "@myoxus/core/components/pure/trash-page-footer";
import { WorkbenchToolsMenuSub } from "@myoxus/core/components/workbench-tools-menu";
import { FavoriteButton } from "@myoxus/core/editor/virgultum/doc-header/favorite";
import { PublicStatusButton } from "@myoxus/core/editor/virgultum/doc-header/public-status";
import {
  isWordDocProtectionBodyReadonly,
  WORD_DOC_PEER_PALETTE_HEXES,
  WordDocStatusBar,
  WordDocWorkspaceSurface,
  type WordDocWorkspaceViewMode,
} from "@myoxus/core/editor/virgultum/word-doc";
import type { WordDocStaticOutlineItem } from "@myoxus/core/editor/virgultum/word-doc/outline-controller";
import {
  cleanupWordDocPrintContainer,
  printWordDocument,
} from "@myoxus/core/editor/virgultum/word-doc/print-action";
import { DocumentActivePeopleTool } from "@myoxus/core/modules/content-presence/document-active-people-tool";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import { waitForDocumentVersionSync } from "@myoxus/core/modules/doc-versioning/document-sync";
import { useHistoryNavigation } from "@myoxus/core/modules/doc-versioning/history-navigation";
import {
  type HistoryRestoreTarget,
  type PreparedHistoryRestore,
  prepareHistoryRestore,
  restoreHistory,
} from "@myoxus/core/modules/doc-versioning/restore-action";
import { GuardService } from "@myoxus/core/modules/permissions";
import { RecentWorkspaceItemsService } from "@myoxus/core/modules/quicksearch";
import {
  FetchService,
  GraphQLService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { SharePageButton } from "@myoxus/core/modules/share-menu";
import { TemplateDocService } from "@myoxus/core/modules/template-doc";
import {
  fetchWordDocInfo,
  packageFlavorToExtension,
  unlockWordDocProtection,
  type WordDocFlavorExtension,
  type WordDocImportDiagnostics,
  type WordDocInfo,
  type WordDocMarkupViewMode,
} from "@myoxus/core/modules/word-doc/api";
import {
  createAuthenticatedWordDocPreviewTransport,
  WordDocPreviewError,
  type WordDocPreviewMeta,
} from "@myoxus/core/modules/word-doc/preview-transport";
import { createWordDocSessionForDoc } from "@myoxus/core/modules/word-doc/session";
import {
  useIsActiveView,
  ViewBody,
  ViewFooter,
  ViewHeader,
  ViewIcon,
  ViewService,
  ViewTitle,
  WorkbenchService,
  WorkbenchToolLayoutBinding,
} from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import type { DocImpl } from "@myoxus/core/modules/workspace/impls/doc";
import { useI18n } from "@myoxus/i18n";
import {
  BookTemplateIcon,
  DownloadIcon,
  DuplicateIcon,
  EditIcon,
  ExportIcon,
  ExportToPdfIcon,
  FileTextIcon,
  HistoryIcon,
  InformationIcon,
  PrinterIcon,
  SplitViewIcon,
} from "@myoxus/icons/react";
import {
  LiveData,
  useLiveData,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import {
  Badge,
  Box,
  Button,
  Group,
  HeaderMenuButton,
  IconButton,
  Input,
  Loading,
  Menu,
  MenuItem,
  MenuSeparator,
  MenuSub,
  Modal,
  MyoxusText,
  MyoxusTitle,
  notify,
  Scrollable,
  SettingsNotice,
  Stack,
  useConfirmModal,
  WorkbenchHeaderContextPath,
  WorkbenchHeaderFrame,
} from "@myoxus/ui-facade";
import {
  type AwarenessLike,
  BODY_STORY_ID,
  extractParagraphText,
  extractTableText,
  listOrderedStoryBlocks,
  type WordDocParaProps,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import {
  getWordDocStyleSheet,
  resolveEffectiveParaProps,
  resolveStyleChain,
  type WordDocStyleSheet,
} from "@virgultum/content/word-doc/styles-ops";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { Awareness } from "y-protocols/awareness";
import * as Y from "yjs";

import { useDocumentBreadcrumb } from "./detail-page-header";
import {
  type WordDocSessionContextValue,
  WordDocSessionProvider,
} from "./word-doc-session-context";
import { WordDocSidecards } from "./word-doc-sidecards";

const DocumentSnapshotHistoryView = lazy(async () => ({
  default: (await import("./history-view")).DocumentSnapshotHistoryView,
}));

const HEADING_STYLE_RE = /^Heading\s*([1-6])$/i;
const CONVERTED_LEGACY_FORMATS = new Set(["doc", "odt", "fodt", "rtf"]);

/**
 * Ref-count active `WordDocDetail` mounts per `${workspaceId}:${docId}` so
 * closing one Split View pane never wipes the shared `Awareness` cursor of a
 * surviving sibling pane on the same document.
 */
const activeWordDocPaneCounts = new Map<string, number>();

function createSplitSafeAwarenessProxy(
  awareness: Awareness,
  shouldSuppressSelectionClear: () => boolean,
): AwarenessLike {
  return {
    get clientID() {
      return awareness.clientID;
    },
    getLocalState: () => awareness.getLocalState(),
    setLocalStateField: (field: string, value: unknown) => {
      if (
        field === "wordDocSelection" &&
        value === null &&
        shouldSuppressSelectionClear()
      ) {
        return;
      }
      awareness.setLocalStateField(field, value);
    },
    getStates: () => awareness.getStates(),
    on: (event, handler) => awareness.on(event, handler),
    off: (event, handler) => awareness.off(event, handler),
  };
}

type HistoricalPreviewBlock =
  | {
      readonly kind: "heading";
      readonly id: string;
      readonly level: 1 | 2 | 3 | 4 | 5 | 6;
      readonly text: string;
    }
  | { readonly kind: "paragraph"; readonly id: string; readonly text: string }
  | {
      readonly kind: "table";
      readonly id: string;
      readonly rows: readonly string[][];
    };

function resolveHistoricalHeadingOrder(
  sheet: WordDocStyleSheet,
  props: WordDocParaProps | undefined,
): (1 | 2 | 3 | 4 | 5 | 6) | null {
  const effective = resolveEffectiveParaProps(sheet, props).props;
  const rawOutline = effective.outlineLevel;
  if (typeof rawOutline === "number" && Number.isFinite(rawOutline)) {
    if (rawOutline >= 0 && rawOutline <= 5) {
      return (Math.floor(rawOutline) + 1) as 1 | 2 | 3 | 4 | 5 | 6;
    }
    return null;
  }
  const styleId = effective.style ?? props?.style;
  if (typeof styleId !== "string" || !styleId.trim()) return null;
  const direct = HEADING_STYLE_RE.exec(styleId.trim());
  if (direct) return Number(direct[1]) as 1 | 2 | 3 | 4 | 5 | 6;
  const chain = resolveStyleChain(sheet, styleId.trim());
  for (let i = chain.length - 1; i >= 0; i -= 1) {
    const entry = chain[i];
    const idMatch = HEADING_STYLE_RE.exec(entry.id.trim());
    if (idMatch) return Number(idMatch[1]) as 1 | 2 | 3 | 4 | 5 | 6;
    const nameMatch = HEADING_STYLE_RE.exec(entry.name.trim());
    if (nameMatch) return Number(nameMatch[1]) as 1 | 2 | 3 | 4 | 5 | 6;
  }
  return null;
}

function extractHistoricalPreviewBlocks(
  bytes: Uint8Array,
): HistoricalPreviewBlock[] {
  const ydoc = new Y.Doc();
  try {
    Y.applyUpdate(ydoc, bytes);
    const sheet = getWordDocStyleSheet(ydoc);
    const blocks = listOrderedStoryBlocks(ydoc, BODY_STORY_ID);
    const out: HistoricalPreviewBlock[] = [];
    for (const block of blocks) {
      if (block.kind === "para") {
        const text = extractParagraphText(
          ydoc,
          BODY_STORY_ID,
          block.blockId,
          "final",
        ).trim();
        if (!text) continue;
        const headingLevel = resolveHistoricalHeadingOrder(sheet, block.props);
        if (headingLevel) {
          out.push({
            kind: "heading",
            id: block.blockId,
            level: headingLevel,
            text,
          });
        } else {
          out.push({ kind: "paragraph", id: block.blockId, text });
        }
      } else {
        const rawTable = extractTableText(ydoc, block.map, "final");
        const rows = rawTable
          .split("\n")
          .map((line) => line.split("\t").map((cell) => cell.trim()))
          .filter((cells) => cells.some((cell) => cell.length > 0));
        if (rows.length > 0) {
          out.push({ kind: "table", id: block.blockId, rows });
        }
      }
    }
    return out;
  } finally {
    ydoc.destroy();
  }
}

function WordDocHistoricalSnapshotPreview({
  workspaceId,
  docId,
  snapshotId,
  flavorExt,
  downloadDisabled,
  downloading,
  onDownload,
  onSelectedSnapshotChange,
}: {
  readonly workspaceId: string;
  readonly docId: string;
  readonly snapshotId: string;
  readonly flavorExt: WordDocFlavorExtension;
  readonly downloadDisabled: boolean;
  readonly downloading: boolean;
  readonly onDownload: (historyId: number) => void;
  readonly onSelectedSnapshotChange: (snapshotId: string) => void;
}) {
  const t = useI18n();
  const server = useLiveData(useService(WorkspaceServerService).server$);
  const [blocks, setBlocks] = useState<
    readonly HistoricalPreviewBlock[] | null
  >(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [retryCount, setRetryCount] = useState(0);

  useEffect(() => {
    onSelectedSnapshotChange(snapshotId);
  }, [onSelectedSnapshotChange, snapshotId]);

  useEffect(() => {
    if (!server) {
      setBlocks(null);
      setLoading(true);
      setError(null);
      return;
    }
    const controller = new AbortController();
    let cancelled = false;
    setLoading(true);
    setError(null);

    void (async () => {
      try {
        const fetchService = server.scope.get(FetchService);
        const response = await fetchService.fetch(
          `/api/workspaces/${encodeURIComponent(workspaceId)}/docs/${encodeURIComponent(docId)}/histories/by-id/${encodeURIComponent(snapshotId)}`,
          {
            method: "GET",
            credentials: "include",
            throwOnHttpError: false,
            signal: controller.signal,
          },
        );
        if (cancelled) return;
        if (!response.ok) {
          throw new Error(`HTTP ${response.status}`);
        }
        const bytes = new Uint8Array(await response.arrayBuffer());
        if (cancelled) return;
        setBlocks(extractHistoricalPreviewBlocks(bytes));
        setLoading(false);
      } catch {
        if (cancelled || controller.signal.aborted) return;
        setBlocks(null);
        setLoading(false);
        setError(t["com.myoxus.word-doc.history.snapshot-load-error"]());
      }
    })();

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [docId, retryCount, server, snapshotId, t, workspaceId]);

  const parsedHistoryId = Number(snapshotId);
  const canDownloadHistory =
    Number.isSafeInteger(parsedHistoryId) && parsedHistoryId > 0;

  return (
    <Stack
      flex="1 1 0"
      mih={0}
      gap="sm"
      data-testid="word-doc-history-preview"
      data-snapshot-id={snapshotId}
    >
      <Group justify="space-between" align="center" gap="sm" wrap="wrap">
        <SettingsNotice tone="info">
          {t["com.myoxus.word-doc.history.snapshot-notice"]()}
        </SettingsNotice>
        {canDownloadHistory ? (
          <Button
            size="sm"
            variant="secondary"
            disabled={downloadDisabled}
            aria-busy={downloading}
            prefix={<DownloadIcon />}
            data-testid="word-doc-history-download-version"
            onClick={() => onDownload(parsedHistoryId)}
          >
            {t["com.myoxus.word-doc.download.history-version"]({
              ext: flavorExt,
            })}
          </Button>
        ) : null}
      </Group>

      {loading ? (
        <Stack flex="1 1 0" align="center" justify="center" p="md">
          <Loading />
        </Stack>
      ) : error ? (
        <Stack gap="sm" p="md" align="flex-start">
          <SettingsNotice tone="error">{error}</SettingsNotice>
          <Button
            size="sm"
            variant="secondary"
            onClick={() => setRetryCount((count) => count + 1)}
          >
            {t["Retry"]()}
          </Button>
        </Stack>
      ) : !blocks || blocks.length === 0 ? (
        <SettingsNotice>
          {t["com.myoxus.word-doc.history.snapshot-empty"]()}
        </SettingsNotice>
      ) : (
        <Scrollable.Root flex="1 1 0" minHeight={0}>
          <Scrollable.Viewport fill scrollbars="y">
            <Stack
              gap="sm"
              p="lg"
              bg="var(--myoxus-background-primary-color)"
              style={{
                borderStyle: "solid",
                borderWidth: "thin",
                borderColor: "var(--myoxus-border-color)",
                borderRadius: "var(--mantine-radius-md)",
              }}
            >
              {blocks.map((block) => {
                if (block.kind === "heading") {
                  return (
                    <MyoxusTitle key={block.id} order={block.level}>
                      {block.text}
                    </MyoxusTitle>
                  );
                }
                if (block.kind === "table") {
                  return (
                    <Box key={block.id} style={{ overflowX: "auto" }} w="100%">
                      <Box
                        component="table"
                        w="100%"
                        style={{
                          borderCollapse: "collapse",
                          borderStyle: "solid",
                          borderWidth: "thin",
                          borderColor: "var(--myoxus-border-color)",
                        }}
                      >
                        <tbody>
                          {block.rows.map((row, rowIndex) => (
                            <tr key={rowIndex}>
                              {row.map((cell, cellIndex) => (
                                <Box
                                  key={cellIndex}
                                  component="td"
                                  p="xs"
                                  style={{
                                    borderStyle: "solid",
                                    borderWidth: "thin",
                                    borderColor: "var(--myoxus-border-color)",
                                    verticalAlign: "top",
                                  }}
                                >
                                  <MyoxusText typographySlot="body-small">
                                    {cell}
                                  </MyoxusText>
                                </Box>
                              ))}
                            </tr>
                          ))}
                        </tbody>
                      </Box>
                    </Box>
                  );
                }
                return (
                  <MyoxusText key={block.id} component="p">
                    {block.text}
                  </MyoxusText>
                );
              })}
            </Stack>
          </Scrollable.Viewport>
          <Scrollable.Scrollbar />
        </Scrollable.Root>
      )}
    </Stack>
  );
}

/**
 * Authenticated `WordDocument` detail route rendered outside `<PageScopes>`.
 *
 * Hosts `WordDocPrintViewer`, `WordDocSessionProvider` (live session slot for
 * `WD-06b`), `WordDocSidecards` (Outline, Tags, Document Info + Wave 3 stubs),
 * `DocumentSnapshotHistoryView` (Preview, Version Diff, Restore, Save/Name),
 * Public Sharing + Collaborator Invite modal (`DocRole.Commenter`), Download
 * menu, and Word header overflow menu.
 */
export default function WordDocDetail({ pageId }: { readonly pageId: string }) {
  const t = useI18n();
  const { title, breadcrumbParents } = useDocumentBreadcrumb(pageId);
  const workspace = useService(WorkspaceService).workspace;
  const workbench = useService(WorkbenchService).workbench;
  const view = useServiceOptional(ViewService)?.view;
  const docs = useService(DocsService);
  const templateDocService = useService(TemplateDocService);
  const dialogs = useService(WorkspaceDialogService);
  const guards = useService(GuardService);
  const graphql = useService(GraphQLService);
  const metadataCache = useServiceOptional(DocumentMetadataCacheService);
  const recentWorkspaceItemsService = useService(RecentWorkspaceItemsService);
  const server = useLiveData(useService(WorkspaceServerService).server$);

  const isActiveView = useIsActiveView();
  const online = useSystemOnline();
  const history = useHistoryNavigation();
  const { duplicate, moveToTrash } = useDocumentOperations();
  const { openConfirmModal } = useConfirmModal();
  const { busy: exportBusy, download } = useExportWordDoc(pageId);
  const { effectivePreferences, updatePreferences } = useUserPreferences();
  const account = useLiveData(server?.account$);

  const showRuler = effectivePreferences?.wordDocShowRuler ?? true;
  const showPageGuides = effectivePreferences?.wordDocShowPageGuides ?? true;

  const docRecord$ = useMemo(() => docs.list.doc$(pageId), [docs, pageId]);
  const docRecord = useLiveData(docRecord$);
  const isInTrash = Boolean(useLiveData(docRecord?.trash$));
  const isTemplate$ = useMemo(
    () => templateDocService.list.isTemplate$(pageId),
    [pageId, templateDocService],
  );
  const isTemplate = Boolean(useLiveData(isTemplate$));

  const canRead = useGuard("Doc_Read", pageId, { revalidate: "if-missing" });
  const canEdit = useGuard("Doc_Update", pageId, { revalidate: "if-missing" });
  const canTrash = useGuard("Doc_Trash", pageId, { revalidate: "if-missing" });
  const canCreateDoc = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });

  const [wordInfoState, setWordInfoState] = useState<{
    readonly docKey: string;
    readonly info: WordDocInfo;
  } | null>(null);
  const [wordInfoErrorKey, setWordInfoErrorKey] = useState<string | null>(null);
  const [viewMode, setViewMode] = useState<WordDocWorkspaceViewMode>("edit");
  const [viewSwitching, setViewSwitching] = useState(false);
  const [printBusy, setPrintBusy] = useState(false);
  const [docImplState, setDocImplState] = useState<{
    readonly docKey: string;
    readonly docImpl: DocImpl;
  } | null>(() => {
    const initial = workspace.docCollection.getDoc(pageId) as DocImpl | null;
    return initial
      ? { docKey: `${workspace.id}:${pageId}`, docImpl: initial }
      : null;
  });
  const [sessionState, setSessionState] = useState<{
    readonly docKey: string;
    readonly session: WordDocSession;
    readonly awareness: Awareness;
  } | null>(null);
  const [estimatedPages, setEstimatedPages] = useState(1);
  const [activeSectionIndex, setActiveSectionIndex] = useState(0);
  const [previewRevision, setPreviewRevision] = useState(0);
  const [infoRevision, setInfoRevision] = useState(0);
  const [markupMode, setMarkupMode] =
    useState<WordDocMarkupViewMode>("all_markup");
  const [showComments, setShowComments] = useState(false);
  const [outlineEntries, setOutlineEntries] = useState<
    readonly WordDocStaticOutlineItem[]
  >([]);
  const [fallbackHistorySnapshotId, setFallbackHistorySnapshotId] = useState<
    string | null
  >(null);
  const [downloadMenuOpen, setDownloadMenuOpen] = useState(false);
  const [headerMenuOpen, setHeaderMenuOpen] = useState(false);
  const [templateBusy, setTemplateBusy] = useState(false);
  const [renameOpen, setRenameOpen] = useState(false);
  const [renameDraft, setRenameDraft] = useState("");
  const [renameBusy, setRenameBusy] = useState(false);
  const [renameError, setRenameError] = useState<string | null>(null);

  const sessionRef = useRef<WordDocSession | null>(null);
  const scrollToPageRef = useRef<((pageIndex: number) => void) | null>(null);
  const headerMenuTriggerRef = useRef<HTMLButtonElement>(null);
  const viewSwitchSeqRef = useRef(0);
  const viewSwitchAbortRef = useRef<AbortController | null>(null);
  const printAbortRef = useRef<AbortController | null>(null);
  const docKeyRef = useRef("");
  const canvasContainer$ = useMemo(
    () => new LiveData<HTMLElement | null>(null),
    [],
  );

  const docKey = `${workspace.id}:${pageId}`;
  docKeyRef.current = docKey;
  const wordInfo = wordInfoState?.docKey === docKey ? wordInfoState.info : null;
  const wordInfoLoadError = wordInfo === null && wordInfoErrorKey === docKey;
  const docImpl = docImplState?.docKey === docKey ? docImplState.docImpl : null;
  const liveSession =
    sessionState?.docKey === docKey ? sessionState.session : null;
  const awareness =
    sessionState?.docKey === docKey ? sessionState.awareness : null;

  // Bind the underlying `DocImpl` (`spaceDoc` + `awarenessStore`) directly
  // without mounting `<PageScopes>` or touching Virgultum `yBlocks`/`getStore`.
  useEffect(() => {
    const releasePriority = workspace.engine.doc.addPriority(pageId, 10);
    const resolveAndLoad = () => {
      const resolved = workspace.docCollection.getDoc(pageId) as DocImpl | null;
      if (resolved) {
        resolved.load();
        setDocImplState({ docKey, docImpl: resolved });
        return true;
      }
      return false;
    };

    if (!resolveAndLoad()) {
      setDocImplState(null);
    }

    const metaSub = workspace.docCollection.meta.docMetaAdded.subscribe(
      (addedId) => {
        if (addedId === pageId) {
          resolveAndLoad();
        }
      },
    );

    return () => {
      metaSub.unsubscribe();
      releasePriority();
    };
  }, [docKey, docRecord, pageId, workspace]);

  // Create and manage a split-view isolated `WordDocSession` (unique localOrigin
  // per pane so Undo stacks never collide, plus ref-counted awareness cleanup).
  useEffect(() => {
    if (!docImpl || docImpl.id !== pageId) {
      sessionRef.current = null;
      setSessionState(null);
      return;
    }

    const paneCount = (activeWordDocPaneCounts.get(docKey) ?? 0) + 1;
    activeWordDocPaneCounts.set(docKey, paneCount);

    const docAwareness = docImpl.awarenessStore.awareness;
    const localState = docAwareness.getLocalState();
    if (typeof localState?.color !== "string" || !localState.color) {
      const accent =
        WORD_DOC_PEER_PALETTE_HEXES[
          Math.abs(docAwareness.clientID) % WORD_DOC_PEER_PALETTE_HEXES.length
        ];
      docAwareness.setLocalStateField("color", accent);
    }

    const paneOrigin = Symbol(`word-doc:local:${docKey}`);
    let suppressClearOnDispose = false;
    const awarenessProxy = createSplitSafeAwarenessProxy(
      docAwareness,
      () => suppressClearOnDispose,
    );

    const created = createWordDocSessionForDoc(
      {
        id: docImpl.id,
        spaceDoc: docImpl.spaceDoc,
        awarenessStore: { awareness: awarenessProxy },
      },
      {
        localOrigin: paneOrigin,
        readonly: true,
        ensureRoot: false,
      },
    );
    sessionRef.current = created;
    setSessionState({ docKey, session: created, awareness: docAwareness });

    return () => {
      const remaining = Math.max(
        0,
        (activeWordDocPaneCounts.get(docKey) ?? 1) - 1,
      );
      if (remaining === 0) {
        activeWordDocPaneCounts.delete(docKey);
      } else {
        activeWordDocPaneCounts.set(docKey, remaining);
      }
      suppressClearOnDispose = remaining > 0;
      sessionRef.current = null;
      setSessionState((prev) => (prev?.session === created ? null : prev));
      created.dispose();
    };
  }, [docImpl, docKey, pageId]);

  useEffect(() => {
    if (!awareness || !account) return;
    awareness.setLocalStateField("user", {
      id: account.id,
      name: account.label || account.email,
    });
  }, [account, awareness]);

  // Reset per-document UI state whenever workspace or pageId changes.
  useEffect(() => {
    viewSwitchSeqRef.current += 1;
    viewSwitchAbortRef.current?.abort();
    viewSwitchAbortRef.current = null;
    printAbortRef.current?.abort();
    printAbortRef.current = null;
    cleanupWordDocPrintContainer();
    setViewMode("edit");
    setViewSwitching(false);
    setPrintBusy(false);
    setOutlineEntries([]);
    setShowComments(false);
    setMarkupMode("all_markup");
    setFallbackHistorySnapshotId(null);
    setDownloadMenuOpen(false);
    setHeaderMenuOpen(false);
    setRenameOpen(false);
    setRenameError(null);
    setTemplateBusy(false);
    setEstimatedPages(1);
    setActiveSectionIndex(0);
    setWordInfoErrorKey(null);
  }, [docKey]);

  useEffect(
    () => () => {
      viewSwitchAbortRef.current?.abort();
      viewSwitchAbortRef.current = null;
      printAbortRef.current?.abort();
      printAbortRef.current = null;
      cleanupWordDocPrintContainer();
    },
    [],
  );

  useEffect(() => {
    if (!history.state.open) {
      setFallbackHistorySnapshotId(null);
    }
  }, [history.state.open]);

  // Project active document context consistently (including History mode) so
  // Electron `$mod+f` yields cleanly.
  useDocumentViewContext({
    active: isActiveView,
    docId: pageId,
    editorContainer: null,
    isInTrash,
    mode: "page",
  });

  useEffect(() => {
    if (!isInTrash) {
      recentWorkspaceItemsService.addRecentDoc(pageId);
    }
  }, [isInTrash, pageId, recentWorkspaceItemsService]);

  // Load authoritative package flavor, source format, and protection flags.
  useEffect(() => {
    if (!server || !online) return;
    const controller = new AbortController();
    let cancelled = false;
    setWordInfoErrorKey((prev) => (prev === docKey ? null : prev));
    void fetchWordDocInfo(server, workspace.id, pageId, controller.signal)
      .then((info) => {
        if (!cancelled) {
          setWordInfoState({ docKey, info });
          setWordInfoErrorKey((prev) => (prev === docKey ? null : prev));
        }
      })
      .catch(() => {
        if (!cancelled && !controller.signal.aborted) {
          setWordInfoErrorKey(docKey);
        }
      });
    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [
    docKey,
    infoRevision,
    online,
    pageId,
    previewRevision,
    server,
    workspace.id,
  ]);

  const flavorExt: WordDocFlavorExtension =
    packageFlavorToExtension(wordInfo?.packageFlavor) ?? "docx";

  const importDiagnostics = useMemo<WordDocImportDiagnostics | null>(() => {
    const raw = wordInfo?.sourceFormat?.trim().toLowerCase();
    if (!raw || !CONVERTED_LEGACY_FORMATS.has(raw)) return null;
    return {
      hasMailMerge: false,
      removePersonalInfo: false,
      removeDateTime: false,
      wasEncrypted: false,
      convertedFromFormat: raw,
    };
  }, [wordInfo?.sourceFormat]);

  const refreshMetadataOnly = useCallback(async () => {
    setInfoRevision((rev) => rev + 1);
    if (metadataCache) {
      await metadataCache
        .hydrateMetadata(pageId, undefined, { refresh: true })
        .catch(() => undefined);
    }
  }, [metadataCache, pageId]);

  const refreshAfterRestore = useCallback(async () => {
    sessionRef.current?.undoController.clear();
    sessionRef.current?.setSelection(null);
    setPreviewRevision((rev) => rev + 1);
    setInfoRevision((rev) => rev + 1);
    if (metadataCache) {
      await metadataCache
        .hydrateMetadata(pageId, undefined, { refresh: true })
        .catch(() => undefined);
    }
  }, [metadataCache, pageId]);

  const syncBeforeHistoryOp = useCallback(async () => {
    if (sessionRef.current) {
      await waitForDocumentVersionSync(workspace, pageId);
    }
  }, [pageId, workspace]);

  const handleMetaLoaded = useCallback((loaded: WordDocPreviewMeta) => {
    if (loaded.pageCount > 0) {
      setEstimatedPages(loaded.pageCount);
    }
    setOutlineEntries(
      loaded.outline.map((entry, idx) => ({
        id: `word-outline:${idx}:${entry.pageIndex}`,
        title: entry.title,
        level: entry.level,
        pageIndex: entry.pageIndex,
        pageNumber: entry.pageNumber,
      })),
    );
  }, []);

  const handleViewModeChange = useCallback(
    (next: WordDocWorkspaceViewMode) => {
      if (next === viewMode) return;
      if (next === "print") {
        if (viewSwitching) return;
        const seq = ++viewSwitchSeqRef.current;
        const targetKey = docKey;
        if (!online || !sessionRef.current) {
          setOutlineEntries([]);
          setPreviewRevision((rev) => rev + 1);
          setViewMode("print");
          return;
        }
        const controller = new AbortController();
        viewSwitchAbortRef.current?.abort();
        viewSwitchAbortRef.current = controller;
        setViewSwitching(true);
        void waitForDocumentVersionSync(workspace, pageId, controller.signal)
          .then(() => {
            if (
              controller.signal.aborted ||
              viewSwitchSeqRef.current !== seq ||
              docKeyRef.current !== targetKey
            ) {
              return;
            }
            setOutlineEntries([]);
            setPreviewRevision((rev) => rev + 1);
            setViewMode("print");
          })
          .catch(() => {
            if (
              controller.signal.aborted ||
              viewSwitchSeqRef.current !== seq ||
              docKeyRef.current !== targetKey
            ) {
              return;
            }
            notify.warning({
              title: t["com.myoxus.word-doc.view.print-preview"](),
              message: t["com.myoxus.common.document-sync-required"](),
            });
            setOutlineEntries([]);
            setPreviewRevision((rev) => rev + 1);
            setViewMode("print");
          })
          .finally(() => {
            if (viewSwitchAbortRef.current === controller) {
              viewSwitchAbortRef.current = null;
              setViewSwitching(false);
            }
          });
        return;
      }
      viewSwitchSeqRef.current += 1;
      viewSwitchAbortRef.current?.abort();
      viewSwitchAbortRef.current = null;
      setViewSwitching(false);
      setViewMode("edit");
    },
    [docKey, online, pageId, t, viewMode, viewSwitching, workspace],
  );

  const handlePrint = useCallback(async () => {
    if (printBusy || canRead === false) return;
    if (!online || !server) {
      notify.warning({
        title: t["com.myoxus.export.print"](),
        message: t["com.myoxus.word-doc.print.offline-notice"](),
      });
      return;
    }

    const controller = new AbortController();
    printAbortRef.current?.abort();
    printAbortRef.current = controller;
    setPrintBusy(true);
    const preparingToastId = notify(
      {
        title: t["com.myoxus.word-doc.print.preparing"](),
      },
      { duration: 0 },
    );

    try {
      const transport = createAuthenticatedWordDocPreviewTransport(
        server.scope.get(FetchService),
        workspace.id,
        pageId,
      );
      const result = await printWordDocument({
        transport,
        markupMode,
        showComments,
        signal: controller.signal,
        beforeFetch: async (sig) => {
          if (sessionRef.current) {
            await waitForDocumentVersionSync(workspace, pageId, sig);
          }
        },
      });
      if (result.reason === "empty") {
        notify.warning({
          title: t["com.myoxus.export.print"](),
          message: t["com.myoxus.word-doc.print.empty-print"](),
        });
      } else if (result.reason === "busy") {
        notify.warning({
          title: t["com.myoxus.export.print"](),
          message: t["com.myoxus.word-doc.print.busy-error"](),
        });
      }
    } catch (error: unknown) {
      if (controller.signal.aborted) return;
      const busy =
        error instanceof WordDocPreviewError &&
        (error.status === 429 || error.status === 504);
      notify.error({
        title: t["com.myoxus.export.print"](),
        message: busy
          ? t["com.myoxus.word-doc.print.busy-error"]()
          : t["com.myoxus.word-doc.print.failed"](),
      });
    } finally {
      notify.dismiss(preparingToastId);
      if (printAbortRef.current === controller) {
        printAbortRef.current = null;
        setPrintBusy(false);
      }
    }
  }, [
    canRead,
    markupMode,
    online,
    pageId,
    printBusy,
    server,
    showComments,
    t,
    workspace,
  ]);

  // Intercept `Ctrl/Cmd+P` on active non-trashed WordCraft documents to print
  // exact server-rendered high-DPI pages instead of browser chrome, yielding
  // whenever a modal dialog or picker overlay sits above the workspace.
  useEffect(() => {
    if (!isActiveView || history.state.open || isInTrash) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat) return;
      if (!(
        (event.ctrlKey || event.metaKey) &&
        !event.shiftKey &&
        !event.altKey &&
        event.key.toLowerCase() === "p"
      )) {
        return;
      }
      if (document.querySelector('[role="dialog"][aria-modal="true"]')) {
        return;
      }
      const targetEl = event.target instanceof Element ? event.target : null;
      if (
        targetEl?.closest(
          '[role="dialog"], [role="alertdialog"], [role="listbox"], [role="menu"]',
        )
      ) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      void handlePrint();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [handlePrint, history.state.open, isActiveView, isInTrash]);

  const jumpToPage = useCallback((pageIndex: number) => {
    scrollToPageRef.current?.(pageIndex);
  }, []);

  const refreshPreview = useCallback(() => {
    const targetKey = docKey;
    const flush =
      online && sessionRef.current
        ? waitForDocumentVersionSync(workspace, pageId).catch(() => undefined)
        : Promise.resolve();
    void flush.then(() => {
      if (docKeyRef.current === targetKey) {
        setPreviewRevision((rev) => rev + 1);
      }
    });
  }, [docKey, online, pageId, workspace]);

  const handleCanvasContainerChange = useCallback(
    (el: HTMLElement | null) => {
      canvasContainer$.next(el);
    },
    [canvasContainer$],
  );

  const handleRetryInfoLoad = useCallback(() => {
    setInfoRevision((rev) => rev + 1);
  }, []);

  const readonly = !canEdit || isInTrash;
  const protectionBodyReadonly = isWordDocProtectionBodyReadonly(
    wordInfo?.protectedFlags,
  );
  const canvasReadonly =
    readonly || !online || wordInfo === null || protectionBodyReadonly;

  useEffect(() => {
    liveSession?.setReadonly(canvasReadonly);
  }, [canvasReadonly, liveSession]);

  const handleToggleRuler = useCallback(() => {
    void updatePreferences({ wordDocShowRuler: !showRuler }).catch(() => {
      notify.error({ title: t["com.myoxus.common.operation-failed"]() });
    });
  }, [showRuler, t, updatePreferences]);

  const handleTogglePageGuides = useCallback(() => {
    void updatePreferences({ wordDocShowPageGuides: !showPageGuides }).catch(
      () => {
        notify.error({ title: t["com.myoxus.common.operation-failed"]() });
      },
    );
  }, [showPageGuides, t, updatePreferences]);

  const handleEditCopy = useCallback(async () => {
    if (!canCreateDoc || !online) return;
    try {
      const createdId = await docs.duplicateWordDoc(pageId, { editCopy: true });
      workbench.openDoc(createdId);
    } catch {
      notify.error({
        title: t["com.myoxus.word-doc.protection.edit-copy-failed"](),
      });
    }
  }, [canCreateDoc, docs, online, pageId, t, workbench]);

  const handleUnlockProtection = useCallback(
    async (password?: string): Promise<boolean> => {
      if (!server || !online || !canEdit) return false;
      try {
        const result = await unlockWordDocProtection(server, {
          workspaceId: workspace.id,
          docId: pageId,
          ...(password !== undefined ? { password } : {}),
        });
        setWordInfoState((prev) =>
          prev && prev.docKey === docKey
            ? {
                ...prev,
                info: { ...prev.info, protectedFlags: result.protectedFlags },
              }
            : prev,
        );
        notify.success({
          title: t["com.myoxus.word-doc.protection.unlock-success"](),
        });
        void refreshMetadataOnly();
        return true;
      } catch {
        return false;
      }
    },
    [
      canEdit,
      docKey,
      online,
      pageId,
      refreshMetadataOnly,
      server,
      t,
      workspace.id,
    ],
  );

  const sessionContextValue = useMemo<WordDocSessionContextValue>(
    () => ({
      docId: pageId,
      workspaceId: workspace.id,
      readonly: canvasReadonly,
      session: liveSession,
      viewMode,
      markupMode,
      onMarkupModeChange: setMarkupMode,
      protectedFlags: wordInfo?.protectedFlags ?? null,
      outlineEntries,
      container$: canvasContainer$,
      jumpToPage,
      refreshPreview,
    }),
    [
      canvasContainer$,
      canvasReadonly,
      jumpToPage,
      liveSession,
      markupMode,
      outlineEntries,
      pageId,
      refreshPreview,
      viewMode,
      wordInfo?.protectedFlags,
      workspace.id,
    ],
  );

  const openRenameDialog = useCallback(() => {
    setHeaderMenuOpen(false);
    setRenameDraft(docRecord?.title$.value ?? title);
    setRenameError(null);
    setRenameOpen(true);
  }, [docRecord, title]);

  const submitRename = useCallback(async () => {
    const trimmed = renameDraft.trim();
    if (!trimmed || renameBusy) return;
    setRenameBusy(true);
    setRenameError(null);
    try {
      await docs.changeDocTitle(pageId, trimmed);
      setRenameOpen(false);
      await refreshMetadataOnly();
    } catch {
      setRenameError(t["com.myoxus.word-doc.rename.failed"]());
    } finally {
      setRenameBusy(false);
    }
  }, [docs, pageId, refreshMetadataOnly, renameBusy, renameDraft, t]);

  const toggleTemplateMark = useCallback(async () => {
    if (!docRecord || readonly || !online || templateBusy) return;
    setHeaderMenuOpen(false);
    setTemplateBusy(true);
    try {
      await docRecord.setTemplateState(!isTemplate);
    } catch {
      notify.error({ title: t["com.myoxus.common.operation-failed"]() });
    } finally {
      setTemplateBusy(false);
    }
  }, [docRecord, isTemplate, online, readonly, t, templateBusy]);

  const confirmTrash = useCallback(() => {
    setHeaderMenuOpen(false);
    openConfirmModal({
      cancelText: t["Cancel"](),
      confirmButtonOptions: { variant: "error" },
      confirmText: t["Delete"](),
      description: t["com.myoxus.moveToTrash.confirmModal.description"]({
        title: title || t["Untitled"](),
      }),
      onConfirm: async () => {
        if (!(await guards.can("Doc_Trash", pageId))) {
          notify({ title: t["com.myoxus.no-permission"]() });
          return;
        }
        await moveToTrash(pageId);
      },
      title: t["com.myoxus.moveToTrash.confirmModal.title"](),
    });
  }, [guards, moveToTrash, openConfirmModal, pageId, t, title]);

  const handleDownloadCurrent = useCallback(() => {
    void download({
      kind: "package",
      selection: "current",
      fallbackTitle: title,
    });
  }, [download, title]);

  const handleDownloadOriginal = useCallback(() => {
    void download({
      kind: "package",
      selection: "original",
      fallbackTitle: title,
    });
  }, [download, title]);

  const handleDownloadPdf = useCallback(() => {
    void download({
      kind: "pdf",
      markupMode,
      showComments,
      fallbackTitle: title,
    });
  }, [download, markupMode, showComments, title]);

  const handleDownloadHistory = useCallback(
    (historyId: number) => {
      void download({
        kind: "package",
        selection: "history",
        historyId,
        fallbackTitle: title,
      });
    },
    [download, title],
  );

  const handlePrepareRestore = useCallback(
    (target: HistoryRestoreTarget) =>
      prepareHistoryRestore(
        graphql,
        workspace.id,
        pageId,
        syncBeforeHistoryOp,
        target,
      ),
    [graphql, pageId, syncBeforeHistoryOp, workspace.id],
  );

  const handleRestore = useCallback(
    async (
      target: HistoryRestoreTarget,
      _context: unknown,
      prepared?: PreparedHistoryRestore,
    ) => {
      const resolvedPrepared =
        prepared ??
        (await prepareHistoryRestore(
          graphql,
          workspace.id,
          pageId,
          syncBeforeHistoryOp,
          target,
        ));
      const result = await restoreHistory(
        graphql,
        workspace.id,
        pageId,
        syncBeforeHistoryOp,
        resolvedPrepared,
        refreshAfterRestore,
      );
      if (result.refreshError) {
        return {
          refreshError: result.refreshError,
          retryRefresh: refreshAfterRestore,
        };
      }
      return undefined;
    },
    [graphql, pageId, refreshAfterRestore, syncBeforeHistoryOp, workspace.id],
  );

  // Derive active snapshot ID directly from HistoryNavigation so Header Download
  // remains available across Preview <-> Changes mode switches and deep links.
  const activeHistorySnapshotId =
    history.state.open && !history.state.invalid
      ? (history.state.selection?.snapshotId ?? fallbackHistorySnapshotId)
      : null;
  const parsedSelectedHistoryId = activeHistorySnapshotId
    ? Number(activeHistorySnapshotId)
    : NaN;
  const hasSelectedHistoryId =
    Number.isSafeInteger(parsedSelectedHistoryId) &&
    parsedSelectedHistoryId > 0;

  const historyLabel = t["com.myoxus.history.version-history"]();
  const splitLabel = t["com.myoxus.workbench.split-view.page-menu-open"]();
  const downloadLabel = t["com.myoxus.word-doc.download.menu"]();
  const isProtected = Boolean(wordInfo?.protectedFlags.isProtected);
  const downloadDisabled = exportBusy || !online || canRead === false;

  return (
    <WordDocSessionProvider value={sessionContextValue}>
      <ViewTitle title={title} />
      <ViewIcon icon="wordDoc" />
      <WorkbenchToolLayoutBinding
        workspaceId={workspace.id}
        viewFamily="document-page"
      />
      <ViewHeader>
        <WorkbenchHeaderFrame
          data-myoxus-ui-role="workbench-document-header-frame"
          left={
            history.state.open ? (
              <Badge>
                {history.state.mode === "changes"
                  ? t["com.myoxus.history.mode.changes"]()
                  : t["com.myoxus.history.mode.preview"]()}
              </Badge>
            ) : isProtected ? (
              <Badge tone="warning" data-testid="word-doc-protected-badge">
                {t["com.myoxus.sidebar.document-versions.meta.protected"]()}
              </Badge>
            ) : null
          }
          title={
            <WorkbenchHeaderContextPath
              parents={breadcrumbParents}
              current={title}
            />
          }
          right={
            <Group gap="xs" wrap="nowrap">
              {isTemplate ? (
                <Badge
                  tone="info"
                  data-myoxus-ui-role="workbench-document-template-badge"
                  data-testid="word-doc-template-badge"
                >
                  {t["Template"]()}
                </Badge>
              ) : null}

              {history.state.open ? (
                <>
                  {hasSelectedHistoryId ? (
                    <IconButton
                      variant="plain"
                      aria-label={t[
                        "com.myoxus.word-doc.download.history-version"
                      ]({ ext: flavorExt })}
                      tooltip={t[
                        "com.myoxus.word-doc.download.history-version"
                      ]({ ext: flavorExt })}
                      disabled={downloadDisabled}
                      aria-busy={exportBusy}
                      data-testid="word-doc-header-download-history"
                      onClick={() =>
                        handleDownloadHistory(parsedSelectedHistoryId)
                      }
                    >
                      <DownloadIcon />
                    </IconButton>
                  ) : null}
                  <Button
                    data-testid="history-back-to-document"
                    onClick={history.close}
                  >
                    {t["com.myoxus.history.back-to-page"]()}
                  </Button>
                </>
              ) : (
                <>
                  {!isInTrash ? (
                    <Menu
                      rootOptions={{
                        open: downloadMenuOpen,
                        onOpenChange: setDownloadMenuOpen,
                      }}
                      items={
                        <>
                          <MenuItem
                            data-testid="word-doc-download-current"
                            disabled={downloadDisabled}
                            prefixIcon={<FileTextIcon />}
                            onSelect={handleDownloadCurrent}
                          >
                            {t["com.myoxus.word-doc.download.current"]({
                              ext: flavorExt,
                            })}
                          </MenuItem>
                          <MenuItem
                            data-testid="word-doc-download-original"
                            disabled={downloadDisabled}
                            prefixIcon={<DownloadIcon />}
                            onSelect={handleDownloadOriginal}
                          >
                            {t["com.myoxus.word-doc.download.original"]({
                              ext: flavorExt,
                            })}
                          </MenuItem>
                          <MenuSeparator />
                          <MenuItem
                            data-testid="word-doc-download-pdf"
                            disabled={downloadDisabled}
                            prefixIcon={<ExportToPdfIcon />}
                            onSelect={handleDownloadPdf}
                          >
                            {t["com.myoxus.word-doc.download.pdf"]()}
                          </MenuItem>
                          <MenuItem
                            data-testid="word-doc-menu-print"
                            disabled={printBusy || !online || canRead === false}
                            prefixIcon={<PrinterIcon />}
                            onSelect={() => void handlePrint()}
                          >
                            {t["com.myoxus.export.print"]()}
                          </MenuItem>
                        </>
                      }
                    >
                      <IconButton
                        variant="plain"
                        aria-label={downloadLabel}
                        tooltip={downloadLabel}
                        tooltipOptions={{
                          opened: downloadMenuOpen ? false : undefined,
                        }}
                        disabled={downloadDisabled}
                        aria-busy={exportBusy}
                        data-testid="word-doc-download-menu-button"
                      >
                        <DownloadIcon />
                      </IconButton>
                    </Menu>
                  ) : null}

                  {!isInTrash ? (
                    <IconButton
                      variant="plain"
                      aria-label={historyLabel}
                      tooltip={historyLabel}
                      data-testid="word-doc-history-button"
                      onClick={(event) =>
                        history.open(undefined, event.currentTarget)
                      }
                    >
                      <HistoryIcon />
                    </IconButton>
                  ) : null}

                  <IconButton
                    variant="plain"
                    aria-label={splitLabel}
                    tooltip={splitLabel}
                    data-testid="header-open-split-view"
                    onClick={() => workbench.openDoc(pageId, { at: "beside" })}
                  >
                    <SplitViewIcon />
                  </IconButton>

                  <FavoriteButton pageId={pageId} />

                  {!isInTrash ? (
                    <PublicStatusButton pageId={pageId} allowEdgeless={false} />
                  ) : null}

                  {!isInTrash ? (
                    <SharePageButton
                      workspace={workspace}
                      docId={pageId}
                      allowExportTab={false}
                      allowEdgeless={false}
                      allowModeLinks={false}
                    />
                  ) : null}

                  {!isInTrash ? (
                    <HeaderMenuButton
                      ref={headerMenuTriggerRef}
                      ariaLabel={t["com.myoxus.common.open-menu"]()}
                      data-testid="header-dropDownButton"
                      open={headerMenuOpen}
                      onOpenChange={setHeaderMenuOpen}
                      items={
                        <>
                          <MenuItem
                            data-testid="editor-option-menu-rename"
                            disabled={readonly || !online}
                            prefixIcon={<EditIcon />}
                            onSelect={openRenameDialog}
                          >
                            {t["Rename"]()}
                          </MenuItem>
                          <MenuItem
                            data-testid="editor-option-menu-duplicate"
                            disabled={!canCreateDoc || !online}
                            prefixIcon={<DuplicateIcon />}
                            onSelect={() => {
                              setHeaderMenuOpen(false);
                              void duplicate(pageId);
                            }}
                          >
                            {t["com.myoxus.header.option.duplicate"]()}
                          </MenuItem>
                          <MenuItem
                            data-testid="word-doc-option-menu-template"
                            disabled={
                              readonly || !docRecord || !online || templateBusy
                            }
                            prefixIcon={<BookTemplateIcon />}
                            onSelect={() => void toggleTemplateMark()}
                          >
                            {isTemplate
                              ? t["com.myoxus.word-doc.menu.unmark-template"]()
                              : t["com.myoxus.word-doc.menu.mark-template"]()}
                          </MenuItem>
                          <MenuSeparator />
                          <MenuItem
                            data-testid="editor-option-menu-info"
                            prefixIcon={<InformationIcon />}
                            onSelect={() => {
                              setHeaderMenuOpen(false);
                              dialogs.open("doc-info", {
                                docId: pageId,
                                returnFocusRef: headerMenuTriggerRef,
                              });
                            }}
                          >
                            {t["com.myoxus.page-properties.page-info.view"]()}
                          </MenuItem>
                          <MenuSub
                            triggerOptions={{
                              prefixIcon: <ExportIcon />,
                              "data-testid": "word-doc-option-menu-export",
                            }}
                            items={
                              <>
                                <MenuItem
                                  disabled={downloadDisabled}
                                  prefixIcon={<FileTextIcon />}
                                  onSelect={handleDownloadCurrent}
                                >
                                  {t["com.myoxus.word-doc.download.current"]({
                                    ext: flavorExt,
                                  })}
                                </MenuItem>
                                <MenuItem
                                  disabled={downloadDisabled}
                                  prefixIcon={<DownloadIcon />}
                                  onSelect={handleDownloadOriginal}
                                >
                                  {t["com.myoxus.word-doc.download.original"]({
                                    ext: flavorExt,
                                  })}
                                </MenuItem>
                                <MenuItem
                                  disabled={downloadDisabled}
                                  prefixIcon={<ExportToPdfIcon />}
                                  onSelect={handleDownloadPdf}
                                >
                                  {t["com.myoxus.word-doc.download.pdf"]()}
                                </MenuItem>
                                <MenuItem
                                  disabled={
                                    printBusy || !online || canRead === false
                                  }
                                  prefixIcon={<PrinterIcon />}
                                  onSelect={() => void handlePrint()}
                                >
                                  {t["com.myoxus.export.print"]()}
                                </MenuItem>
                              </>
                            }
                          >
                            {t["Export"]()}
                          </MenuSub>
                          <MenuSeparator />
                          <WorkbenchToolsMenuSub />
                          <MenuSeparator />
                          <MoveToTrash
                            data-testid="editor-option-menu-delete"
                            disabled={!canTrash}
                            onSelect={confirmTrash}
                          />
                        </>
                      }
                    />
                  ) : null}
                </>
              )}
            </Group>
          }
        />
      </ViewHeader>

      <ViewBody viewportBounded>
        {history.state.open ? (
          <Suspense fallback={<Loading />}>
            <DocumentSnapshotHistoryView
              pageId={pageId}
              docTitle={title}
              enableDiff
              canName={!readonly && online}
              canCapture={!readonly && online}
              beforeCapture={syncBeforeHistoryOp}
              canRestore={
                !readonly && online && wordInfo !== null && !isProtected
              }
              prepareRestore={handlePrepareRestore}
              onRestore={handleRestore}
              onRestored={history.close}
            >
              {(snapshotId) => (
                <WordDocHistoricalSnapshotPreview
                  workspaceId={workspace.id}
                  docId={pageId}
                  snapshotId={snapshotId}
                  flavorExt={flavorExt}
                  downloadDisabled={downloadDisabled}
                  downloading={exportBusy}
                  onDownload={handleDownloadHistory}
                  onSelectedSnapshotChange={setFallbackHistorySnapshotId}
                />
              )}
            </DocumentSnapshotHistoryView>
          </Suspense>
        ) : (
          <WordDocWorkspaceSurface
            workspaceId={workspace.id}
            docId={pageId}
            session={liveSession}
            viewMode={viewMode}
            onViewModeChange={handleViewModeChange}
            readonly={canvasReadonly}
            canEdit={Boolean(canEdit)}
            canCreateDoc={Boolean(canCreateDoc)}
            markupMode={markupMode}
            onMarkupModeChange={setMarkupMode}
            showComments={showComments}
            onToggleShowComments={setShowComments}
            revisionKey={previewRevision}
            protectedFlags={wordInfo?.protectedFlags}
            importDiagnostics={importDiagnostics}
            infoLoadError={wordInfoLoadError}
            onRetryInfoLoad={handleRetryInfoLoad}
            onCanvasContainerChange={handleCanvasContainerChange}
            onMetaLoaded={handleMetaLoaded}
            scrollToPageRef={scrollToPageRef}
            onEditCopy={handleEditCopy}
            onUnlockProtection={handleUnlockProtection}
            onEstimatedPagesChange={setEstimatedPages}
            onActiveSectionChange={setActiveSectionIndex}
            onOpenStylesInspector={() => view?.showTool("styles")}
            onOpenCommentsSidecard={() => view?.showTool("comment")}
            onOpenReviewSidecard={() => view?.showTool("review")}
            onOpenFindReplaceSidecard={() => view?.showTool("find-replace")}
            onRefreshPreview={refreshPreview}
            onPrint={() => void handlePrint()}
            printBusy={printBusy}
            viewSwitching={viewSwitching}
            onDownloadPdf={handleDownloadPdf}
          />
        )}
      </ViewBody>

      {!history.state.open ? (
        <ViewFooter>
          {isInTrash && docRecord ? (
            <TrashPageFooter doc={docRecord} />
          ) : (
            <WordDocStatusBar
              docId={pageId}
              session={liveSession}
              viewMode={viewMode}
              estimatedPages={estimatedPages}
              activeSectionIndex={activeSectionIndex}
              showRuler={showRuler}
              showPageGuides={showPageGuides}
              onToggleRuler={handleToggleRuler}
              onTogglePageGuides={handleTogglePageGuides}
            />
          )}
        </ViewFooter>
      ) : null}

      {!history.state.open && awareness ? (
        <DocumentActivePeopleTool awareness={awareness} />
      ) : null}

      {!history.state.open ? (
        <WordDocSidecards
          docId={pageId}
          docTitle={title}
          readonly={canvasReadonly}
          workspaceId={workspace.id}
        />
      ) : null}

      <Modal
        open={renameOpen}
        onOpenChange={(open) => {
          if (!renameBusy) setRenameOpen(open);
        }}
        returnFocusRef={headerMenuTriggerRef}
        title={t["com.myoxus.word-doc.rename.title"]()}
        contentOptions={{ "data-testid": "word-doc-rename-modal" }}
      >
        <Stack gap="md">
          <Input
            label={t["com.myoxus.editor.toolbar.document-title"]()}
            value={renameDraft}
            autoSelect
            block
            disabled={renameBusy}
            data-testid="word-doc-rename-input"
            onChange={(value) => {
              setRenameDraft(value);
              if (renameError) setRenameError(null);
            }}
            onEnter={() => void submitRename()}
          />
          {renameError ? (
            <SettingsNotice tone="error">{renameError}</SettingsNotice>
          ) : null}
          <Group justify="flex-end" gap="xs">
            <Button
              variant="secondary"
              disabled={renameBusy}
              onClick={() => setRenameOpen(false)}
            >
              {t["Cancel"]()}
            </Button>
            <Button
              variant="primary"
              disabled={renameBusy || !renameDraft.trim()}
              aria-busy={renameBusy}
              data-testid="word-doc-rename-submit"
              onClick={() => void submitRename()}
            >
              {t["Save"]()}
            </Button>
          </Group>
        </Stack>
      </Modal>
    </WordDocSessionProvider>
  );
}
