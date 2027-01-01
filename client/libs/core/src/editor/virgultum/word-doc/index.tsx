// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import "./word-doc.css";

import { useUserPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import {
  deriveDocumentSyncStatus,
  type DocumentSyncBadgeStatus,
} from "@myoxus/core/desktop/pages/workspace/detail-page/document-status-bar";
import { EditorLinkEditor } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/link-editor";
import type {
  WordDocImportDiagnostics,
  WordDocMarkupViewMode,
  WordDocProtectedFlags,
} from "@myoxus/core/modules/word-doc/api";
import type { WordDocPreviewMeta } from "@myoxus/core/modules/word-doc/preview-transport";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { WordDocEditProtection } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { DuplicateIcon, LockIcon, LockKeyholeIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Button,
  DocumentStatusBarSurface,
  Group,
  Input,
  Loading,
  Modal,
  MyoxusText,
  notify,
  SettingsNotice,
  Stack,
  StatusDot,
} from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  createParagraphRelPos,
  ENDNOTE_STORY_PREFIX,
  extractStoryText,
  FOOTNOTE_STORY_PREFIX,
  getParagraphDelta,
  getWordDocObjects,
  isCollapsedWordSelection,
  isSafeWordUrl,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  resolveParagraphRelPos,
  sanitizeWordUrl,
  toPlainObject,
  type WordDocCharProps,
  type WordDocParaBlock,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import { setWordDrawingLink } from "@virgultum/content/word-doc/image-ops";
import {
  getHeaderFooterConfig,
  isStoryDescendantOf,
  isStoryInsideHeaderOrFooter,
  type WordDocNoteRefEntry,
} from "@virgultum/content/word-doc/notes-ops";
import {
  checkControlRangeEditability,
  prepareEditableControlForDirectTyping,
} from "@virgultum/content/word-doc/objects-ops";
import {
  listDocumentSections,
  resolveEffectiveHeaderFooterStoryId,
  type WordDocSectionDescriptor,
} from "@virgultum/content/word-doc/section-ops";
import type { EditorLinkEditorControls } from "@virgultum/editor/shared/services";
import {
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  type MutableRefObject,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";

import {
  WordDocContextMenu,
  type WordDocContextMenuLinkTarget,
  type WordDocContextMenuObjectTarget,
  type WordDocContextMenuPosition,
} from "./context-menu";
import { openSafeWordDrawingLink } from "./node-renderers/image-view";
import { useWordDocImagePasteHook } from "./insert-groups/image";
import { WordDocNotesPane } from "./notes-pane";
import { WordDocPrintViewer } from "./print-viewer";
import { WordDocRibbon } from "./ribbon";
import { WordDocRuler } from "./ruler";
import {
  type WordDocActiveHeaderFooterBand,
  WordDocSectionSheet,
} from "./section-sheet";
import {
  applyPendingMarksToAttrs,
  clearWordFormatting,
  deleteTextSelectionInSession,
  extractInlineEmbedText,
  getResolvedTypingAttrsAt,
  paragraphAlignedText,
  restoreWordStoryFocus,
  serializeSelectionForClipboard,
  toggleWordQuickMark,
} from "./selection-ops";
import { WORD_DOC_PEER_PALETTE_HEXES } from "./story-editor";
import { WordDocTabsDialog } from "./tabs-dialog";

export { WORD_DOC_PEER_PALETTE_HEXES };

export type WordDocWorkspaceViewMode = "edit" | "print";

export interface WordDocWorkspaceSurfaceProps {
  readonly workspaceId: string;
  readonly docId: string;
  readonly session: WordDocSession | null;
  readonly viewMode: WordDocWorkspaceViewMode;
  readonly readonly: boolean;
  readonly canEdit: boolean;
  readonly canCreateDoc: boolean;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly onToggleShowComments?: (next: boolean) => void;
  readonly revisionKey?: string | number;
  readonly protectedFlags?: WordDocProtectedFlags | null;
  readonly importDiagnostics?: WordDocImportDiagnostics | null;
  readonly infoLoadError?: boolean;
  readonly onRetryInfoLoad?: () => void;
  readonly showFormattingMarks?: boolean;
  readonly ribbonSlot?: ReactNode;
  readonly onCanvasContainerChange?: (el: HTMLElement | null) => void;
  readonly onMetaLoaded?: (meta: WordDocPreviewMeta) => void;
  readonly scrollToPageRef?: MutableRefObject<
    ((pageIndex: number) => void) | null
  >;
  readonly onEditCopy?: () => Promise<void>;
  readonly onUnlockProtection?: (password?: string) => Promise<boolean>;
  readonly onContextMenu?: (event: ReactMouseEvent<HTMLDivElement>) => void;
  readonly onEstimatedPagesChange?: (totalPages: number) => void;
  readonly onActiveSectionChange?: (sectionIndex: number) => void;
  readonly onViewModeChange?: (next: WordDocWorkspaceViewMode) => void;
  readonly onMarkupModeChange?: (next: WordDocMarkupViewMode) => void;
  readonly onOpenStylesInspector?: () => void;
  readonly onOpenCommentsSidecard?: () => void;
  readonly onOpenReviewSidecard?: () => void;
  readonly onOpenFindReplaceSidecard?: () => void;
  readonly onRefreshPreview?: () => void;
  readonly onPrint?: () => void;
  readonly printBusy?: boolean;
  readonly viewSwitching?: boolean;
  readonly onDownloadPdf?: () => void;
}

export interface WordDocStatusBarProps {
  readonly docId: string;
  readonly session: WordDocSession | null;
  readonly viewMode?: WordDocWorkspaceViewMode;
  readonly estimatedPages: number;
  readonly activeSectionIndex: number;
  readonly showRuler: boolean;
  readonly showPageGuides: boolean;
  readonly onToggleRuler: () => void;
  readonly onTogglePageGuides: () => void;
}

const PX_TO_PT = 72 / 96;

interface LinkEditorTargetObject {
  readonly kind: "object";
  readonly storyId: string;
  readonly blockId: string;
  readonly objId: string;
  readonly tooltip?: string;
}

const LINKABLE_DRAWING_TYPES = new Set(["image", "graphic", "shape", "group"]);

interface LinkEditorTargetSpan {
  readonly kind?: "text";
  readonly storyId: string;
  readonly startBlockId: string;
  readonly endBlockId: string;
  readonly startOffset: number;
  readonly endOffset: number;
  readonly startRelPos: Record<string, unknown> | null;
  readonly endRelPos: Record<string, unknown> | null;
  readonly isRange: boolean;
  readonly preservedAttrs?: WordDocCharProps;
}

type LinkEditorTarget = LinkEditorTargetSpan | LinkEditorTargetObject;

interface LinkEditorState {
  readonly id: number;
  readonly x: number;
  readonly y: number;
  readonly text: string;
  readonly url: string;
  readonly target: LinkEditorTarget | null;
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

function protectionBannerMessage(
  flags: WordDocProtectedFlags,
  t: ReturnType<typeof useI18n>,
): string {
  if (flags.signed) {
    return t["com.myoxus.word-doc.protection.mode.signed"]();
  }
  if (flags.writeProtected) {
    return t["com.myoxus.word-doc.protection.mode.write-protected"]();
  }
  switch (flags.editRestriction) {
    case WordDocEditProtection.ReadOnly:
      return t["com.myoxus.word-doc.protection.mode.read-only"]();
    case WordDocEditProtection.Comments:
      return t["com.myoxus.word-doc.protection.mode.comments"]();
    case WordDocEditProtection.TrackedChanges:
      return t["com.myoxus.word-doc.protection.mode.tracked-changes"]();
    case WordDocEditProtection.Forms:
      return t["com.myoxus.word-doc.protection.mode.forms"]();
    case WordDocEditProtection.FormattingOnly:
      return t["com.myoxus.word-doc.protection.mode.formatting-only"]();
    default:
      if (flags.protectFormatting) {
        return t["com.myoxus.word-doc.protection.mode.formatting-only"]();
      }
      if (flags.hasPasswordHash) {
        return t["com.myoxus.word-doc.protection.mode.password-protected"]();
      }
      return t["com.myoxus.word-doc.protection.mode.read-only"]();
  }
}

/**
 * Determine whether OOXML protection flags require blocking direct body edits
 * in the Edit Canvas (matching `WordDocProtectedFlags::blocks_body_mutate`;
 * `TrackedChanges` remains editable with enforced tracked-change recording).
 */
export function isWordDocProtectionBodyReadonly(
  flags: WordDocProtectedFlags | null | undefined,
): boolean {
  if (!flags?.isProtected) return false;
  if (flags.signed || flags.writeProtected) return true;
  return (
    flags.editRestriction === WordDocEditProtection.ReadOnly ||
    flags.editRestriction === WordDocEditProtection.Forms ||
    flags.editRestriction === WordDocEditProtection.Comments
  );
}

/**
 * Bottom status bar for `WordDocument`s using `<DocumentStatusBarSurface>` and
 * `deriveDocumentSyncStatus`, showing live sync state, word/character/page
 * counts, active section, and persisted Ruler & Page Guide toggles.
 */
export function WordDocStatusBar({
  docId,
  session,
  viewMode = "edit",
  estimatedPages,
  activeSectionIndex,
  showRuler,
  showPageGuides,
  onToggleRuler,
  onTogglePageGuides,
}: WordDocStatusBarProps) {
  const t = useI18n();
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const online = useSystemOnline();
  const [stats, setStats] = useState({ words: 0, characters: 0 });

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
          ? LiveData.from(workspace.engine.doc.docState$(docId), null)
          : null,
      [docId, hasCloudEngine, workspace],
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

  useEffect(() => {
    if (!session) {
      setStats({ words: 0, characters: 0 });
      return;
    }
    let timer: ReturnType<typeof setTimeout> | null = null;
    const compute = () => {
      const plain = extractStoryText(
        session.ydoc,
        BODY_STORY_ID,
        "final",
      ).trim();
      const characters = plain.length;
      const words = plain ? plain.split(/\s+/).filter(Boolean).length : 0;
      setStats((prev) =>
        prev.words === words && prev.characters === characters
          ? prev
          : { words, characters },
      );
    };
    const schedule = () => {
      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        compute();
      }, 200);
    };
    compute();
    const unsub = session.subscribe(schedule);
    return () => {
      if (timer !== null) clearTimeout(timer);
      unsub();
    };
  }, [session]);

  const numberFormatter = useMemo(
    () => new Intl.NumberFormat(t.language),
    [t.language],
  );

  const pageCount = Math.max(1, estimatedPages);

  return (
    <DocumentStatusBarSurface data-testid="word-doc-status-bar">
      <Group align="center" gap="xs" justify="space-between" wrap="nowrap">
        <Group align="center" flex="1 1 auto" gap="sm" miw={0} wrap="nowrap">
          {syncStatus && syncDisplay ? (
            <Group
              align="center"
              gap="xs"
              wrap="nowrap"
              role={syncDisplay.urgent ? "alert" : "status"}
              aria-live={syncDisplay.urgent ? "assertive" : "polite"}
              data-testid="word-doc-sync-status"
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
            data-testid="word-doc-status-pages"
          >
            {pageCount === 1
              ? t["com.myoxus.word-doc.status.pages_one"]({
                  count: numberFormatter.format(pageCount),
                })
              : t["com.myoxus.word-doc.status.pages_other"]({
                  count: numberFormatter.format(pageCount),
                })}
          </MyoxusText>

          <MyoxusText
            component="span"
            tone="secondary"
            typographySlot="caption"
            data-testid="word-doc-status-words"
          >
            {t["com.myoxus.editor.status-bar.words"]({
              count: numberFormatter.format(stats.words),
            })}
          </MyoxusText>

          <MyoxusText
            component="span"
            tone="secondary"
            typographySlot="caption"
            data-testid="word-doc-status-characters"
          >
            {t["com.myoxus.editor.status-bar.characters"]({
              count: numberFormatter.format(stats.characters),
            })}
          </MyoxusText>

          <MyoxusText
            component="span"
            tone="secondary"
            typographySlot="caption"
            data-testid="word-doc-status-section"
          >
            {t["com.myoxus.word-doc.status.section"]({
              index: String(activeSectionIndex + 1),
            })}
          </MyoxusText>
        </Group>

        <Group align="center" flex="0 0 auto" gap="xs" wrap="nowrap">
          <Button
            size="compact"
            variant={showRuler ? "secondary" : "plain"}
            aria-pressed={showRuler}
            disabled={viewMode === "print"}
            data-testid="word-doc-toggle-ruler"
            onClick={onToggleRuler}
          >
            {t["com.myoxus.word-doc.status.ruler"]()}
          </Button>
          <Button
            size="compact"
            variant={showPageGuides ? "secondary" : "plain"}
            aria-pressed={showPageGuides}
            disabled={viewMode === "print"}
            data-testid="word-doc-toggle-page-guides"
            onClick={onTogglePageGuides}
          >
            {t["com.myoxus.word-doc.status.page-guides"]()}
          </Button>
        </Group>
      </Group>
    </DocumentStatusBarSurface>
  );
}

/**
 * Primary WordCraft Studio workspace host switching between the sanitized
 * Per-Section Continuous Paper Edit Canvas (`WD-06b`) and pixel-exact Print
 * Preview (`WordDocPrintViewer`, switch wired in `WD-12`), together with the
 * modular 2-row Word Ribbon (`WD-07a-2`), Tabs dialog, reused `EditorLinkEditor`
 * and `EditorActionMenu` context menu, 5-mode protection banner ("Edit copy" +
 * in-place password unlock), Ruler, and Page Guides (default ON via
 * `UserPreferences`).
 */
export function WordDocWorkspaceSurface({
  workspaceId,
  docId,
  session,
  viewMode,
  readonly,
  canEdit,
  canCreateDoc,
  markupMode = "no_markup",
  showComments = false,
  onToggleShowComments,
  revisionKey,
  protectedFlags,
  importDiagnostics,
  infoLoadError = false,
  onRetryInfoLoad,
  showFormattingMarks,
  ribbonSlot,
  onCanvasContainerChange,
  onMetaLoaded,
  scrollToPageRef,
  onEditCopy,
  onUnlockProtection,
  onContextMenu,
  onEstimatedPagesChange,
  onActiveSectionChange,
  onViewModeChange,
  onMarkupModeChange,
  onOpenStylesInspector,
  onOpenCommentsSidecard,
  onOpenReviewSidecard,
  onOpenFindReplaceSidecard,
  onRefreshPreview,
  onPrint,
  printBusy = false,
  viewSwitching = false,
  onDownloadPdf,
}: WordDocWorkspaceSurfaceProps) {
  const t = useI18n();
  const online = useSystemOnline();
  const { effectivePreferences, updatePreferences } = useUserPreferences();

  const showRuler = effectivePreferences?.wordDocShowRuler ?? true;
  const showPageGuides = effectivePreferences?.wordDocShowPageGuides ?? true;

  const [internalFormattingMarks, setInternalFormattingMarks] = useState(false);
  const effectiveFormattingMarks =
    showFormattingMarks ?? internalFormattingMarks;
  const [tabsDialogOpen, setTabsDialogOpen] = useState(false);
  const [contextMenuPos, setContextMenuPos] =
    useState<WordDocContextMenuPosition | null>(null);
  const [linkEditorState, setLinkEditorState] =
    useState<LinkEditorState | null>(null);
  const linkEditorSeqRef = useRef(0);

  const [docVersion, setDocVersion] = useState(0);
  const [activeStoryId, setActiveStoryId] = useState<string>(BODY_STORY_ID);
  const [activeBand, setActiveBand] =
    useState<WordDocActiveHeaderFooterBand | null>(null);
  const [pinnedSectionIndex, setPinnedSectionIndex] = useState(0);
  const [editCopyBusy, setEditCopyBusy] = useState(false);
  const [unlockOpen, setUnlockOpen] = useState(false);
  const [unlockPassword, setUnlockPassword] = useState("");
  const [unlockBusy, setUnlockBusy] = useState(false);
  const [unlockError, setUnlockError] = useState<string | null>(null);
  const [showFieldCodes, setShowFieldCodes] = useState(false);
  const [editZoom, setEditZoom] = useState<number>(1);
  const [printIsFitWidth, setPrintIsFitWidth] = useState(true);
  const [printZoomRequest, setPrintZoomRequest] = useState<{
    readonly scale: number;
    readonly seq: number;
  } | null>(null);
  const printZoomSeqRef = useRef(0);

  const canvasScrollRef = useRef<HTMLDivElement | null>(null);
  const rulerShellRef = useRef<HTMLDivElement | null>(null);
  const sectionPagesRef = useRef<Map<number, number>>(new Map());
  const [sectionPagesVersion, setSectionPagesVersion] = useState(0);

  const setCanvasRef = useCallback(
    (el: HTMLDivElement | null) => {
      canvasScrollRef.current = el;
      onCanvasContainerChange?.(el);
    },
    [onCanvasContainerChange],
  );

  // Keep the Ruler horizontally aligned with wide/landscape paper sheets on scroll.
  const handleCanvasScroll = useCallback(() => {
    const canvas = canvasScrollRef.current;
    const rulerShell = rulerShellRef.current;
    if (canvas && rulerShell) {
      rulerShell.scrollLeft = canvas.scrollLeft;
    }
  }, []);

  const handleRestoreEditorFocus = useCallback(() => {
    restoreWordStoryFocus(canvasScrollRef.current, session, activeStoryId);
  }, [activeStoryId, session]);

  useEffect(() => {
    setActiveStoryId(BODY_STORY_ID);
    setActiveBand(null);
    setPinnedSectionIndex(0);
    setContextMenuPos(null);
    setLinkEditorState(null);
    setTabsDialogOpen(false);
    setShowFieldCodes(false);
    setEditZoom(1);
    setPrintIsFitWidth(true);
    setPrintZoomRequest(null);
    sectionPagesRef.current.clear();
    setSectionPagesVersion((v) => v + 1);
  }, [docId]);

  useEffect(() => {
    setPrintIsFitWidth(true);
    setPrintZoomRequest(null);
    if (viewMode === "print") {
      setActiveBand(null);
      setContextMenuPos(null);
      setLinkEditorState(null);
      setTabsDialogOpen(false);
    }
  }, [viewMode]);

  // Keep the horizontal ruler scroll position synced after Edit <-> Print
  // switches, zoom changes, or ruler visibility toggles.
  useEffect(() => {
    if (viewMode !== "edit" || !showRuler) return;
    const raf = requestAnimationFrame(() => {
      const canvas = canvasScrollRef.current;
      const rulerShell = rulerShellRef.current;
      if (canvas && rulerShell) {
        rulerShell.scrollLeft = canvas.scrollLeft;
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [editZoom, showRuler, viewMode]);

  useEffect(() => {
    if (!session) return;
    return session.subscribe(() => {
      setDocVersion((v) => v + 1);
    });
  }, [session]);

  const sections: readonly WordDocSectionDescriptor[] = useMemo(() => {
    void docVersion;
    if (!session?.root) return [];
    return listDocumentSections(session.ydoc);
  }, [docVersion, session]);

  // Clear `activeBand` or stale non-body `activeStoryId` / `session.selection`
  // if a remote edit deletes the owning section, header/footer, table cell,
  // note, or textbox.
  useEffect(() => {
    if (!session?.root) return;
    const isStaleOrHfSelection = (storyId: string): boolean =>
      isStoryInsideHeaderOrFooter(session.ydoc, storyId) ||
      session.getOrderedBlocks(storyId).length === 0;

    if (activeBand) {
      if (activeBand.sectionIndex >= sections.length) {
        setActiveBand(null);
        setActiveStoryId(BODY_STORY_ID);
        if (
          session.selection &&
          isStaleOrHfSelection(session.selection.storyId)
        ) {
          session.setSelection(null);
        }
        return;
      }
      const slot = activeBand.slot ?? "default";
      const hfConfig = getHeaderFooterConfig(
        session.ydoc,
        activeBand.sectionIndex,
      );
      const slotDisabled =
        (slot === "first" && !hfConfig?.titlePage) ||
        (slot === "even" && !hfConfig?.evenOddHeaders);
      if (slotDisabled) {
        const fallback = resolveEffectiveHeaderFooterStoryId(
          session.ydoc,
          activeBand.sectionIndex,
          activeBand.kind,
          "default",
        );
        if (fallback) {
          setActiveBand({
            ...activeBand,
            storyId: fallback,
            slot: "default",
          });
          setActiveStoryId(fallback);
          if (
            session.selection &&
            !isStoryDescendantOf(
              session.ydoc,
              session.selection.storyId,
              fallback,
            )
          ) {
            session.setSelection(null);
          }
        } else {
          setActiveBand(null);
          setActiveStoryId(BODY_STORY_ID);
          if (
            session.selection &&
            isStaleOrHfSelection(session.selection.storyId)
          ) {
            session.setSelection(null);
          }
        }
        return;
      }
      const currentEffective = resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        activeBand.sectionIndex,
        activeBand.kind,
        slot,
      );
      if (currentEffective !== activeBand.storyId) {
        if (currentEffective) {
          setActiveBand({
            ...activeBand,
            storyId: currentEffective,
          });
          if (
            activeStoryId === activeBand.storyId ||
            !isStoryDescendantOf(session.ydoc, activeStoryId, currentEffective)
          ) {
            setActiveStoryId(currentEffective);
            if (
              session.selection &&
              !isStoryDescendantOf(
                session.ydoc,
                session.selection.storyId,
                currentEffective,
              )
            ) {
              session.setSelection(null);
            }
          }
        } else {
          setActiveBand(null);
          setActiveStoryId(BODY_STORY_ID);
          if (
            session.selection &&
            isStaleOrHfSelection(session.selection.storyId)
          ) {
            session.setSelection(null);
          }
        }
        return;
      }
    }
    if (activeStoryId !== BODY_STORY_ID) {
      const blocks = session.getOrderedBlocks(activeStoryId);
      if (blocks.length === 0) {
        setActiveStoryId(BODY_STORY_ID);
      }
    }
    if (
      session.selection &&
      session.getOrderedBlocks(session.selection.storyId).length === 0
    ) {
      session.setSelection(null);
    }
  }, [activeBand, activeStoryId, docVersion, sections.length, session]);

  const handleActivateBody = useCallback(
    (storyId: string, sectionIndex: number) => {
      setActiveBand(null);
      setActiveStoryId(storyId);
      setPinnedSectionIndex(sectionIndex);
      if (
        session?.selection &&
        (isStoryInsideHeaderOrFooter(session.ydoc, session.selection.storyId) ||
          session.getOrderedBlocks(session.selection.storyId).length === 0)
      ) {
        session.setSelection(null);
      }
    },
    [session],
  );

  const handleActivateBand = useCallback(
    (band: WordDocActiveHeaderFooterBand, storyId?: string) => {
      setActiveBand(band);
      setActiveStoryId(storyId ?? band.storyId);
      setPinnedSectionIndex(band.sectionIndex);
    },
    [],
  );

  const handleActivateNoteStory = useCallback((storyId: string) => {
    setActiveBand(null);
    setActiveStoryId(storyId);
  }, []);

  const activeBlockId = useMemo(() => {
    void docVersion;
    if (!session) return null;
    const sel = session.selection;
    if (sel && sel.storyId === activeStoryId) {
      if (sel.kind === "text") return sel.focus.blockId;
      if (sel.kind === "object") return sel.blockId;
      return sel.tableBlockId;
    }
    const firstPara = session
      .getOrderedBlocks(activeStoryId)
      .find((b) => b.kind === "para");
    return firstPara?.blockId ?? null;
  }, [activeStoryId, docVersion, session]);

  const activeSection = useMemo(() => {
    if (sections.length === 0) return null;
    if (activeBand) {
      return sections[activeBand.sectionIndex] ?? sections[0] ?? null;
    }
    if (activeStoryId === BODY_STORY_ID && activeBlockId) {
      const found = sections.find((sec) =>
        sec.blockIds.includes(activeBlockId),
      );
      if (found) return found;
    }
    return sections[pinnedSectionIndex] ?? sections[0] ?? null;
  }, [activeBand, activeBlockId, activeStoryId, pinnedSectionIndex, sections]);

  useEffect(() => {
    if (activeSection) {
      setPinnedSectionIndex(activeSection.sectionIndex);
      onActiveSectionChange?.(activeSection.sectionIndex);
    } else {
      onActiveSectionChange?.(0);
    }
  }, [activeSection, onActiveSectionChange]);

  useWordDocImagePasteHook(
    session,
    activeStoryId,
    activeSection?.sectionIndex ?? pinnedSectionIndex,
    readonly || viewMode === "print",
  );

  const handleSectionEstimatedPages = useCallback(
    (sectionIndex: number, pageCount: number) => {
      const prev = sectionPagesRef.current.get(sectionIndex);
      if (prev === pageCount) return;
      sectionPagesRef.current.set(sectionIndex, pageCount);
      setSectionPagesVersion((v) => v + 1);
    },
    [],
  );

  useEffect(() => {
    void sectionPagesVersion;
    // In Print Preview, `WordDocPrintViewer`'s authoritative `meta.pageCount`
    // owns the status bar page count; avoid overwriting it with Edit estimates.
    if (viewMode === "print") return;
    if (sections.length === 0) {
      onEstimatedPagesChange?.(1);
      return;
    }
    let total = 0;
    for (const sec of sections) {
      total += sectionPagesRef.current.get(sec.sectionIndex) ?? 1;
    }
    onEstimatedPagesChange?.(Math.max(1, total));
  }, [onEstimatedPagesChange, sectionPagesVersion, sections, viewMode]);

  const handleEditCopyClick = useCallback(async () => {
    if (!onEditCopy || editCopyBusy) return;
    setEditCopyBusy(true);
    try {
      await onEditCopy();
    } finally {
      setEditCopyBusy(false);
    }
  }, [editCopyBusy, onEditCopy]);

  const handleUnlockTrigger = useCallback(async () => {
    if (!onUnlockProtection || unlockBusy) return;
    if (protectedFlags?.hasPasswordHash) {
      setUnlockPassword("");
      setUnlockError(null);
      setUnlockOpen(true);
      return;
    }
    setUnlockBusy(true);
    try {
      const ok = await onUnlockProtection(undefined);
      if (!ok) {
        notify.error({
          title: t["com.myoxus.word-doc.protection.unlock-failed"](),
        });
      }
    } catch {
      notify.error({
        title: t["com.myoxus.word-doc.protection.unlock-failed"](),
      });
    } finally {
      setUnlockBusy(false);
    }
  }, [onUnlockProtection, protectedFlags?.hasPasswordHash, t, unlockBusy]);

  const handleSubmitUnlock = useCallback(async () => {
    if (!onUnlockProtection || unlockBusy || unlockPassword.length === 0) {
      return;
    }
    setUnlockBusy(true);
    setUnlockError(null);
    try {
      const ok = await onUnlockProtection(unlockPassword);
      if (ok) {
        setUnlockOpen(false);
        setUnlockPassword("");
      } else {
        setUnlockError(t["com.myoxus.word-doc.protection.unlock-failed"]());
      }
    } catch {
      setUnlockError(t["com.myoxus.word-doc.protection.unlock-failed"]());
    } finally {
      setUnlockBusy(false);
    }
  }, [onUnlockProtection, t, unlockBusy, unlockPassword]);

  const handleToggleRulerPref = useCallback(() => {
    void updatePreferences({ wordDocShowRuler: !showRuler });
  }, [showRuler, updatePreferences]);

  const handleTogglePageGuidesPref = useCallback(() => {
    void updatePreferences({ wordDocShowPageGuides: !showPageGuides });
  }, [showPageGuides, updatePreferences]);

  const handleToggleFormattingMarks = useCallback(() => {
    setInternalFormattingMarks((prev) => !prev);
  }, []);

  const handleCloseHeaderFooter = useCallback(() => {
    setActiveBand(null);
    setActiveStoryId(BODY_STORY_ID);
    if (
      session?.selection &&
      (isStoryInsideHeaderOrFooter(session.ydoc, session.selection.storyId) ||
        session.getOrderedBlocks(session.selection.storyId).length === 0)
    ) {
      session.setSelection(null);
    }
  }, [session]);

  const writeClipboardSelection = useCallback(async (): Promise<boolean> => {
    if (!session) return false;
    const payload = serializeSelectionForClipboard(session, activeStoryId);
    if (!payload) return false;
    const navClip =
      typeof navigator !== "undefined" ? navigator.clipboard : null;
    if (!navClip) return false;
    if (
      typeof ClipboardItem !== "undefined" &&
      typeof navClip.write === "function"
    ) {
      try {
        const item = new ClipboardItem({
          "text/plain": new Blob([payload.plain], { type: "text/plain" }),
          "text/html": new Blob([payload.html], { type: "text/html" }),
        });
        await navClip.write([item]);
        return true;
      } catch {
        // Fall through to plain-text writeText when HTML clipboard item is blocked.
      }
    }
    if (typeof navClip.writeText === "function") {
      try {
        await navClip.writeText(payload.plain);
        return true;
      } catch {
        return false;
      }
    }
    return false;
  }, [activeStoryId, session]);

  const handleClipboardCopy = useCallback(() => {
    void writeClipboardSelection().then((ok) => {
      if (!ok && session) {
        const hasRange =
          session.selection?.kind === "text" &&
          !isCollapsedWordSelection(session.selection);
        if (hasRange) {
          notify.error({
            title: t["com.myoxus.common.operation-failed"](),
          });
        }
      }
    });
  }, [session, t, writeClipboardSelection]);

  const handleClipboardCut = useCallback(() => {
    if (!session || readonly || session.readonly) return;
    const storyId = activeStoryId || BODY_STORY_ID;
    const sel = session.selection;
    if (!sel || sel.kind !== "text" || sel.storyId !== storyId) return;
    if (isCollapsedWordSelection(sel)) return;
    const capturedSel = structuredClone(sel);
    const anchorRelPos =
      capturedSel.anchor.relPos ??
      createParagraphRelPos(
        session.ydoc,
        storyId,
        capturedSel.anchor.blockId,
        capturedSel.anchor.offset,
      );
    const focusRelPos =
      capturedSel.focus.relPos ??
      createParagraphRelPos(
        session.ydoc,
        storyId,
        capturedSel.focus.blockId,
        capturedSel.focus.offset,
      );

    void writeClipboardSelection().then((ok) => {
      if (!ok) {
        notify.error({
          title: t["com.myoxus.common.operation-failed"](),
        });
        return;
      }
      if (readonly || session.readonly || markupMode === "original") return;
      const anchorBlk = session.getBlock(storyId, capturedSel.anchor.blockId);
      const focusBlk = session.getBlock(storyId, capturedSel.focus.blockId);
      if (anchorBlk?.kind !== "para" || focusBlk?.kind !== "para") return;

      const resolvedAnchorOffset =
        (anchorRelPos
          ? resolveParagraphRelPos(
              session.ydoc,
              storyId,
              capturedSel.anchor.blockId,
              anchorRelPos,
            )
          : null) ?? capturedSel.anchor.offset;
      const resolvedFocusOffset =
        (focusRelPos
          ? resolveParagraphRelPos(
              session.ydoc,
              storyId,
              capturedSel.focus.blockId,
              focusRelPos,
            )
          : null) ?? capturedSel.focus.offset;

      const liveSel = {
        ...capturedSel,
        anchor: {
          blockId: capturedSel.anchor.blockId,
          offset: resolvedAnchorOffset,
        },
        focus: {
          blockId: capturedSel.focus.blockId,
          offset: resolvedFocusOffset,
        },
      };
      if (isCollapsedWordSelection(liveSel)) return;
      const cutCheck = checkControlRangeEditability(
        session.ydoc,
        storyId,
        liveSel.anchor.blockId,
        liveSel.anchor.offset,
        liveSel.focus.blockId,
        liveSel.focus.offset,
        "delete",
      );
      if (!cutCheck.allowed) return;

      let point = {
        blockId: liveSel.anchor.blockId,
        offset: liveSel.anchor.offset,
      };
      session.transactLocal(() => {
        point = deleteTextSelectionInSession(session, storyId, liveSel);
      });
      session.setSelection({
        kind: "text",
        storyId,
        anchor: point,
        focus: point,
      });
    });
  }, [
    activeStoryId,
    markupMode,
    readonly,
    session,
    t,
    writeClipboardSelection,
  ]);

  const handleClipboardPaste = useCallback(() => {
    if (!session || readonly || session.readonly || markupMode === "original")
      return;
    const navClip =
      typeof navigator !== "undefined" ? navigator.clipboard : null;
    if (!navClip) {
      notify.error({
        title: t["com.myoxus.common.operation-failed"](),
      });
      return;
    }

    const storyId = activeStoryId || BODY_STORY_ID;
    // Ensure paste lands in the active story (e.g. header/footer/note) when no
    // selection is currently stored on `session`.
    if (!session.selection || session.selection.storyId !== storyId) {
      const firstPara = session
        .getOrderedBlocks(storyId)
        .find((b): b is WordDocParaBlock => b.kind === "para");
      if (firstPara) {
        const endOff = paragraphAlignedText(
          session,
          storyId,
          firstPara.blockId,
        ).length;
        session.setSelection({
          kind: "text",
          storyId,
          anchor: { blockId: firstPara.blockId, offset: endOff },
          focus: { blockId: firstPara.blockId, offset: endOff },
        });
      }
    }

    const applyPaste = (input: {
      readonly html: string;
      readonly text: string;
      readonly files: readonly File[];
    }) => {
      if (!input.html && !input.text && input.files.length === 0) return;

      const isMultiLine =
        /[\r\n]/.test(input.text) ||
        /<(?:p|div|br|li|h[1-6]|tr)\b/i.test(input.html);
      let targetSel =
        session.selection?.kind === "text" &&
        session.selection.storyId === storyId
          ? session.selection
          : null;
      if (!targetSel) {
        const fallbackStory = session
          .getOrderedBlocks(storyId)
          .some((b) => b.kind === "para")
          ? storyId
          : BODY_STORY_ID;
        const fallbackPara = session
          .getOrderedBlocks(fallbackStory)
          .find((b): b is WordDocParaBlock => b.kind === "para");
        if (fallbackPara) {
          const endOff = paragraphAlignedText(
            session,
            fallbackStory,
            fallbackPara.blockId,
          ).length;
          targetSel = {
            kind: "text",
            storyId: fallbackStory,
            anchor: { blockId: fallbackPara.blockId, offset: endOff },
            focus: { blockId: fallbackPara.blockId, offset: endOff },
          };
          session.setSelection(targetSel);
        }
      }
      if (targetSel) {
        const pasteStoryId = targetSel.storyId;
        const pasteCheck = checkControlRangeEditability(
          session.ydoc,
          pasteStoryId,
          targetSel.anchor.blockId,
          targetSel.anchor.offset,
          targetSel.focus.blockId,
          targetSel.focus.offset,
          isMultiLine ? "insertParagraph" : "insert",
        );
        if (!pasteCheck.allowed) return;
        let caretPt = {
          blockId: targetSel.anchor.blockId,
          offset: targetSel.anchor.offset,
        };
        let selectionUpdated = false;
        session.transactLocal(() => {
          if (!isCollapsedWordSelection(targetSel)) {
            caretPt = deleteTextSelectionInSession(
              session,
              pasteStoryId,
              targetSel,
              { forReplacement: true },
            );
            selectionUpdated = true;
          }
          const cleared = prepareEditableControlForDirectTyping(
            session.ydoc,
            pasteStoryId,
            caretPt.blockId,
            caretPt.offset,
            session.localOrigin,
          );
          if (cleared) {
            caretPt = cleared;
            selectionUpdated = true;
          }
        });
        if (selectionUpdated) {
          session.setSelection({
            kind: "text",
            storyId: pasteStoryId,
            anchor: caretPt,
            focus: caretPt,
          });
        }
      }
      void session
        .pasteClipboardData(input)
        .then((res) => {
          if (res.blockedUrls > 0 || res.blockedExternalImages > 0) {
            notify({
              title: t["com.myoxus.word-doc.canvas.paste-sanitized"](),
            });
          }
        })
        .catch(() => {
          notify.error({
            title: t["com.myoxus.common.operation-failed"](),
          });
        });
    };

    const fallbackReadText = () => {
      if (typeof navClip.readText === "function") {
        void navClip
          .readText()
          .then((text) => applyPaste({ html: "", text, files: [] }))
          .catch(() => {
            notify.error({
              title: t["com.myoxus.common.operation-failed"](),
            });
          });
      } else {
        notify.error({
          title: t["com.myoxus.common.operation-failed"](),
        });
      }
    };

    if (typeof navClip.read === "function") {
      void navClip
        .read()
        .then(async (items) => {
          let html = "";
          let text = "";
          const files: File[] = [];
          for (const item of items) {
            if (!html && item.types.includes("text/html")) {
              const blob = await item.getType("text/html");
              html = await blob.text();
            }
            if (!text && item.types.includes("text/plain")) {
              const blob = await item.getType("text/plain");
              text = await blob.text();
            }
            for (const mime of item.types) {
              if (mime.toLowerCase().startsWith("image/")) {
                const blob = await item.getType(mime);
                const ext = mime.split("/")[1]?.split(";")[0] || "png";
                files.push(
                  new File([blob], `clipboard.${ext}`, { type: mime }),
                );
              }
            }
          }
          applyPaste({ html, text, files });
        })
        .catch(fallbackReadText);
    } else {
      fallbackReadText();
    }
  }, [activeStoryId, markupMode, readonly, session, t]);

  const handleToggleQuickMark = useCallback(
    (mark: "bold" | "italic" | "underline") => {
      if (!session || readonly || session.readonly || markupMode === "original")
        return;
      toggleWordQuickMark(session, activeStoryId, mark);
    },
    [activeStoryId, markupMode, readonly, session],
  );

  const handleClearFormatting = useCallback(() => {
    if (!session || readonly || session.readonly || markupMode === "original")
      return;
    clearWordFormatting(session, activeStoryId);
  }, [activeStoryId, markupMode, readonly, session]);

  const handleOpenLinkEditor = useCallback(
    (
      anchor: HTMLElement | WordDocContextMenuPosition | null,
      explicitLinkTarget?: WordDocContextMenuLinkTarget | null,
      explicitObjectTarget?: WordDocContextMenuObjectTarget | null,
    ) => {
      if (!session || readonly || session.readonly || markupMode === "original")
        return;
      setContextMenuPos(null);

      if (explicitLinkTarget) {
        session.setSelection({
          kind: "text",
          storyId: explicitLinkTarget.storyId,
          anchor: {
            blockId: explicitLinkTarget.blockId,
            offset: explicitLinkTarget.offset,
          },
          focus: {
            blockId: explicitLinkTarget.blockId,
            offset: explicitLinkTarget.offset,
          },
        });
      }

      const storyId =
        explicitLinkTarget?.storyId ?? (activeStoryId || BODY_STORY_ID);
      let x = 320;
      let y = 140;
      if (anchor instanceof HTMLElement) {
        const rect = anchor.getBoundingClientRect();
        x = rect.left;
        y = rect.bottom + 4;
      } else if (anchor && typeof anchor.x === "number") {
        x = anchor.x;
        y = anchor.y;
      } else if (canvasScrollRef.current) {
        const rect = canvasScrollRef.current.getBoundingClientRect();
        x = rect.left + Math.min(240, rect.width / 3);
        y = rect.top + 32;
      }

      const sel = session.selection;
      let selectedText = "";
      let existingUrl = "";
      let target: LinkEditorTarget | null = null;

      const resolvedObjectSel =
        explicitObjectTarget ??
        (sel?.kind === "object"
          ? {
              objId: sel.objId,
              storyId: sel.storyId,
              blockId: sel.blockId,
            }
          : null);

      if (resolvedObjectSel) {
        const rawObj = getWordDocObjects(session.ydoc)?.get(
          resolvedObjectSel.objId,
        );
        const plainObj = toPlainObject(rawObj);
        const objType = typeof plainObj?.type === "string" ? plainObj.type : "";
        if (!LINKABLE_DRAWING_TYPES.has(objType)) {
          return;
        }
        let existingTooltip: string | undefined;
        const delta = getParagraphDelta(
          session.ydoc,
          resolvedObjectSel.storyId,
          resolvedObjectSel.blockId,
        );
        for (const op of delta) {
          if (
            op.insert &&
            typeof op.insert === "object" &&
            "objId" in op.insert &&
            op.insert.objId === resolvedObjectSel.objId
          ) {
            if (typeof op.attributes?.link === "string") {
              existingUrl = op.attributes.link;
            }
            if (
              typeof op.attributes?.linkTooltip === "string" &&
              op.attributes.linkTooltip.trim().length > 0
            ) {
              existingTooltip = op.attributes.linkTooltip;
            }
            break;
          }
        }
        target = {
          kind: "object",
          storyId: resolvedObjectSel.storyId,
          blockId: resolvedObjectSel.blockId,
          objId: resolvedObjectSel.objId,
          tooltip: existingTooltip,
        };
      } else if (sel?.kind === "text" && sel.storyId === storyId) {
        const { start, end } = normalizeTextSelectionOrder(session.ydoc, sel);
        const collapsed = isCollapsedWordSelection(sel);

        if (collapsed) {
          const blk = session.getBlock(storyId, start.blockId);
          if (blk?.kind === "para") {
            const delta = getParagraphDelta(session.ydoc, storyId, blk.blockId);
            // Detect whether caret lies inside (or on boundary of) an existing link run
            // and expand to the contiguous runs sharing that exact URL.
            let pos = 0;
            let hitIndex = -1;
            const spans: Array<{
              readonly from: number;
              readonly to: number;
              readonly text: string;
              readonly link: string;
              readonly attrs?: WordDocCharProps;
            }> = [];
            for (const op of delta) {
              const len = typeof op.insert === "string" ? op.insert.length : 1;
              const opEnd = pos + len;
              if (typeof op.insert === "string") {
                const idx = spans.length;
                const link =
                  typeof op.attributes?.link === "string"
                    ? op.attributes.link
                    : "";
                spans.push({
                  from: pos,
                  to: opEnd,
                  text: op.insert,
                  link,
                  attrs: op.attributes,
                });
                if (
                  hitIndex === -1 &&
                  link &&
                  start.offset >= pos &&
                  start.offset <= opEnd &&
                  opEnd > pos
                ) {
                  hitIndex = idx;
                }
              }
              pos = opEnd;
            }

            if (hitIndex !== -1) {
              const hitSpan = spans[hitIndex]!;
              existingUrl = hitSpan.link;
              let lo = hitIndex;
              while (
                lo > 0 &&
                spans[lo - 1]!.link === existingUrl &&
                spans[lo - 1]!.to === spans[lo]!.from
              ) {
                lo -= 1;
              }
              let hi = hitIndex;
              while (
                hi + 1 < spans.length &&
                spans[hi + 1]!.link === existingUrl &&
                spans[hi + 1]!.from === spans[hi]!.to
              ) {
                hi += 1;
              }
              const spanStart = spans[lo]!.from;
              const spanEnd = spans[hi]!.to;
              selectedText = spans
                .slice(lo, hi + 1)
                .map((s) => s.text)
                .join("");
              target = {
                storyId,
                startBlockId: blk.blockId,
                endBlockId: blk.blockId,
                startOffset: spanStart,
                endOffset: spanEnd,
                startRelPos: createParagraphRelPos(
                  session.ydoc,
                  storyId,
                  blk.blockId,
                  spanStart,
                ),
                endRelPos: createParagraphRelPos(
                  session.ydoc,
                  storyId,
                  blk.blockId,
                  spanEnd,
                ),
                isRange: true,
                preservedAttrs: applyPendingMarksToAttrs(
                  hitSpan.attrs,
                  undefined,
                ),
              };
            } else {
              target = {
                storyId,
                startBlockId: blk.blockId,
                endBlockId: blk.blockId,
                startOffset: start.offset,
                endOffset: start.offset,
                startRelPos: createParagraphRelPos(
                  session.ydoc,
                  storyId,
                  blk.blockId,
                  start.offset,
                ),
                endRelPos: createParagraphRelPos(
                  session.ydoc,
                  storyId,
                  blk.blockId,
                  start.offset,
                ),
                isRange: false,
                preservedAttrs: getResolvedTypingAttrsAt(
                  session,
                  storyId,
                  blk.blockId,
                  start.offset,
                ),
              };
            }
          }
        } else {
          // Non-collapsed range: inspect strictly inside `[start, end)` so a
          // selection starting at a run boundary never reads the preceding link.
          const blocks = listOrderedStoryBlocks(session.ydoc, storyId);
          const sIdx = blocks.findIndex((b) => b.blockId === start.blockId);
          const eIdx = blocks.findIndex((b) => b.blockId === end.blockId);
          let firstAttrs: WordDocCharProps | undefined;
          const parts: string[] = [];

          if (sIdx !== -1 && eIdx >= sIdx) {
            for (let i = sIdx; i <= eIdx; i += 1) {
              const blk = blocks[i];
              if (!blk || blk.kind !== "para") continue;
              const delta = getParagraphDelta(
                session.ydoc,
                storyId,
                blk.blockId,
              );
              const alignedLen = delta.reduce(
                (acc, op) =>
                  acc + (typeof op.insert === "string" ? op.insert.length : 1),
                0,
              );
              const sliceStart = i === sIdx ? start.offset : 0;
              const sliceEnd = i === eIdx ? end.offset : alignedLen;
              let pos = 0;
              let line = "";
              for (const op of delta) {
                const len =
                  typeof op.insert === "string" ? op.insert.length : 1;
                const opEnd = pos + len;
                if (typeof op.insert === "string") {
                  const from = Math.max(sliceStart, pos);
                  const to = Math.min(sliceEnd, opEnd);
                  if (to > from) {
                    if (!firstAttrs && op.attributes) {
                      firstAttrs = applyPendingMarksToAttrs(
                        op.attributes,
                        undefined,
                      );
                    }
                    if (
                      !existingUrl &&
                      typeof op.attributes?.link === "string"
                    ) {
                      existingUrl = op.attributes.link;
                    }
                    line += op.insert.slice(from - pos, to - pos);
                  }
                } else if (pos >= sliceStart && pos < sliceEnd) {
                  line += extractInlineEmbedText(session, op.insert);
                }
                pos = opEnd;
              }
              parts.push(line);
            }
          }
          selectedText = parts.join(" ");
          target = {
            storyId,
            startBlockId: start.blockId,
            endBlockId: end.blockId,
            startOffset: start.offset,
            endOffset: end.offset,
            startRelPos: createParagraphRelPos(
              session.ydoc,
              storyId,
              start.blockId,
              start.offset,
            ),
            endRelPos: createParagraphRelPos(
              session.ydoc,
              storyId,
              end.blockId,
              end.offset,
            ),
            isRange: true,
            preservedAttrs: firstAttrs,
          };
        }
      }

      linkEditorSeqRef.current += 1;
      setLinkEditorState({
        id: linkEditorSeqRef.current,
        x,
        y,
        text: selectedText,
        url: existingUrl,
        target,
      });
    },
    [activeStoryId, markupMode, readonly, session],
  );

  const linkEditorControls = useMemo<EditorLinkEditorControls | null>(() => {
    if (!linkEditorState || !session) return null;
    const objectTarget =
      linkEditorState.target?.kind === "object" ? linkEditorState.target : null;
    const closeAndFocus = () => {
      setLinkEditorState(null);
      requestAnimationFrame(() => {
        if (objectTarget && canvasScrollRef.current) {
          const escaped =
            typeof CSS !== "undefined" && typeof CSS.escape === "function"
              ? CSS.escape(objectTarget.objId)
              : objectTarget.objId.replace(/["\\]/g, "\\$&");
          const objEl = canvasScrollRef.current.querySelector<HTMLElement>(
            `[data-word-obj-id="${escaped}"]`,
          );
          if (objEl) {
            objEl.focus({ preventScroll: true });
            return;
          }
        }
        handleRestoreEditorFocus();
      });
    };

    return {
      url: linkEditorState.url,
      text: linkEditorState.text,
      editing: objectTarget === null,
      isValidUrl: (raw: string) => isSafeWordUrl(raw),
      close: closeAndFocus,
      setAnchor: (node) => {
        if (!node) return;
        Object.assign(node.style, {
          position: "fixed",
          display: "block",
          left: `${linkEditorState.x * PX_TO_PT}pt`,
          top: `${linkEditorState.y * PX_TO_PT}pt`,
          width: "0",
          height: "0",
          pointerEvents: "none",
        });
      },
      confirm: (rawUrl: string, rawText?: string) => {
        const checked = sanitizeWordUrl(rawUrl);
        if (!checked.ok || readonly || session.readonly) return;

        const target = linkEditorState.target;
        if (target?.kind === "object") {
          setWordDrawingLink(
            session.ydoc,
            target.storyId,
            target.blockId,
            target.objId,
            checked.href,
            target.tooltip,
            session.localOrigin,
          );
          closeAndFocus();
          return;
        }

        const storyId = target?.storyId ?? (activeStoryId || BODY_STORY_ID);
        const editedText = rawText ?? "";
        const textChanged =
          editedText !== linkEditorState.text &&
          editedText.trim() !== linkEditorState.text.trim();

        session.transactLocal(() => {
          let targetBlockId: string | null = null;
          let insertOffset = 0;

          if (target) {
            const startBlk = session.getBlock(storyId, target.startBlockId);
            const endBlk = session.getBlock(storyId, target.endBlockId);
            if (startBlk?.kind === "para" && endBlk?.kind === "para") {
              const resolvedStart =
                (target.startRelPos
                  ? resolveParagraphRelPos(
                      session.ydoc,
                      storyId,
                      target.startBlockId,
                      target.startRelPos,
                    )
                  : null) ?? target.startOffset;
              const resolvedEnd =
                (target.endRelPos
                  ? resolveParagraphRelPos(
                      session.ydoc,
                      storyId,
                      target.endBlockId,
                      target.endRelPos,
                    )
                  : null) ?? target.endOffset;

              if (
                target.isRange &&
                target.startBlockId === target.endBlockId &&
                resolvedEnd > resolvedStart &&
                !textChanged
              ) {
                session.insertSanitizedLink(
                  storyId,
                  target.startBlockId,
                  resolvedStart,
                  resolvedEnd - resolvedStart,
                  checked.href,
                );
                return;
              }

              if (target.isRange) {
                const collapsed = deleteTextSelectionInSession(
                  session,
                  storyId,
                  {
                    kind: "text",
                    storyId,
                    anchor: {
                      blockId: target.startBlockId,
                      offset: resolvedStart,
                    },
                    focus: {
                      blockId: target.endBlockId,
                      offset: resolvedEnd,
                    },
                  },
                  { forReplacement: true },
                );
                targetBlockId = collapsed.blockId;
                insertOffset = collapsed.offset;
              } else {
                targetBlockId = target.startBlockId;
                insertOffset = resolvedStart;
              }
            }
          }

          if (!targetBlockId) {
            const firstPara = session
              .getOrderedBlocks(storyId)
              .find((b): b is WordDocParaBlock => b.kind === "para");
            if (firstPara) {
              targetBlockId = firstPara.blockId;
              insertOffset = paragraphAlignedText(
                session,
                storyId,
                firstPara.blockId,
              ).length;
            }
          }

          if (!targetBlockId) return;
          const linkLabel =
            editedText.replaceAll("\uFFFC", "").trim() || checked.href;
          const afterOffset = session.insertText(
            storyId,
            targetBlockId,
            insertOffset,
            linkLabel,
            target?.preservedAttrs,
          );
          const insertedLen = afterOffset - insertOffset;
          if (insertedLen > 0) {
            session.insertSanitizedLink(
              storyId,
              targetBlockId,
              insertOffset,
              insertedLen,
              checked.href,
            );
          }
          session.setSelection({
            kind: "text",
            storyId,
            anchor: { blockId: targetBlockId, offset: afterOffset },
            focus: { blockId: targetBlockId, offset: afterOffset },
          });
        });

        closeAndFocus();
      },
    };
  }, [
    activeStoryId,
    handleRestoreEditorFocus,
    linkEditorState,
    readonly,
    session,
  ]);

  const handleCanvasContextMenu = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>) => {
      onContextMenu?.(event);
      if (event.defaultPrevented || !session) return;
      event.preventDefault();
      setLinkEditorState(null);

      const targetEl =
        event.target instanceof Element
          ? event.target
          : event.target instanceof Node
            ? event.target.parentElement
            : null;

      // 1. Detect right-clicked tracked revision element (`ins`/`del`/`fmt`/row/para-mark).
      const revEl = targetEl?.closest<HTMLElement>(
        "[data-word-rev-del], [data-word-rev-ins], [data-word-rev-fmt], [data-word-para-mark-del-rev], [data-word-para-mark-ins-rev]",
      );
      const revisionId =
        revEl?.dataset.wordRevDel ||
        revEl?.dataset.wordRevIns ||
        revEl?.dataset.wordRevFmt ||
        revEl?.dataset.wordParaMarkDelRev ||
        revEl?.dataset.wordParaMarkInsRev ||
        null;

      // 2. Detect right-clicked inline object (`image`, `shape` frame, `graphic`, `field`).
      //    Skip outer shape wrapper when right-clicking text inside its nested textbox story.
      let objectTarget: WordDocContextMenuObjectTarget | null = null;
      const objEl = targetEl?.closest<HTMLElement>(
        "[data-word-obj-id][data-word-obj-type]",
      );
      if (objEl) {
        const objId = objEl.dataset.wordObjId;
        const objType = objEl.dataset.wordObjType;
        const nestedStoryRoot = targetEl?.closest<HTMLElement>(
          "[data-word-story-root]",
        );
        const insideOwnNestedStory = Boolean(
          nestedStoryRoot && objEl.contains(nestedStoryRoot),
        );
        if (objId && objType && !insideOwnNestedStory) {
          const owningStoryId =
            objEl.closest<HTMLElement>("[data-word-story-root]")?.dataset
              .wordStoryRoot ??
            (session.selection?.kind === "object" &&
            session.selection.objId === objId
              ? session.selection.storyId
              : activeStoryId || BODY_STORY_ID);
          const owningBlockId =
            objEl.closest<HTMLElement>("[data-word-run-block-id]")?.dataset
              .wordRunBlockId ??
            objEl.closest<HTMLElement>('[data-word-block-kind="para"]')?.dataset
              .wordBlockId ??
            (session.selection?.kind === "object" &&
            session.selection.objId === objId
              ? session.selection.blockId
              : null);
          if (owningBlockId) {
            objectTarget = {
              objId,
              objType,
              storyId: owningStoryId,
              blockId: owningBlockId,
            };
          }
        }
      }

      // 3. Detect right-clicked hyperlink (`<a class="word-doc-run-link">`).
      let linkTarget: WordDocContextMenuLinkTarget | null = null;
      const linkEl = targetEl?.closest<HTMLAnchorElement>(
        "a.word-doc-run-link[href]",
      );
      if (linkEl) {
        const rawHref = linkEl.getAttribute("href") ?? "";
        const checkedHref = sanitizeWordUrl(rawHref);
        const runEl = linkEl.closest<HTMLElement>("[data-word-offset]");
        const linkStoryId =
          linkEl.closest<HTMLElement>("[data-word-story-root]")?.dataset
            .wordStoryRoot ??
          activeStoryId ??
          BODY_STORY_ID;
        const linkBlockId =
          runEl?.dataset.wordRunBlockId ??
          linkEl.closest<HTMLElement>('[data-word-block-kind="para"]')?.dataset
            .wordBlockId ??
          null;
        const linkOffset = Number(runEl?.dataset.wordOffset ?? "0");
        if (checkedHref.ok && linkBlockId && Number.isFinite(linkOffset)) {
          linkTarget = {
            href: checkedHref.href,
            storyId: linkStoryId,
            blockId: linkBlockId,
            offset: linkOffset,
          };
        }
      }

      // 4. Detect whether the clicked surface lives in an inactive/readonly story
      //    (inactive header/footer band, dimmed body during H/F editing, or a
      //    tracked-deleted table row) so mutating actions stay disabled there.
      const clickedStoryRoot = targetEl?.closest<HTMLElement>(
        "[data-word-story-root]",
      );
      const targetReadonly =
        Boolean(
          clickedStoryRoot &&
          (clickedStoryRoot.getAttribute("aria-readonly") === "true" ||
            clickedStoryRoot.dataset.wordStoryActive === "false"),
        ) || Boolean(targetEl?.closest("tr[data-word-rev-del]"));

      setContextMenuPos({
        x: event.clientX,
        y: event.clientY,
        revisionId,
        linkTarget,
        objectTarget,
        targetReadonly,
      });
    },
    [activeStoryId, onContextMenu, session],
  );

  const handleCloseContextMenu = useCallback(
    (restoreFocus = true) => {
      setContextMenuPos(null);
      if (restoreFocus) {
        requestAnimationFrame(() => handleRestoreEditorFocus());
      }
    },
    [handleRestoreEditorFocus],
  );

  const handleNavigateNote = useCallback(
    (noteStoryId: string) => {
      setActiveBand(null);
      setActiveStoryId(noteStoryId);
      if (session) {
        const firstPara = session
          .getOrderedBlocks(noteStoryId)
          .find((b) => b.kind === "para");
        if (firstPara) {
          session.setSelection({
            kind: "text",
            storyId: noteStoryId,
            anchor: { blockId: firstPara.blockId, offset: 0 },
            focus: { blockId: firstPara.blockId, offset: 0 },
          });
        }
      }
      const focusMountedNote = (): boolean => {
        const root = canvasScrollRef.current;
        if (!root) return false;
        const escaped =
          typeof CSS !== "undefined" && typeof CSS.escape === "function"
            ? CSS.escape(noteStoryId)
            : noteStoryId.replaceAll('"', '\\"');
        const target = root.querySelector<HTMLElement>(
          `.word-doc-notes-entry[data-word-note-story="${escaped}"]`,
        );
        if (!target) return false;
        target.scrollIntoView({ behavior: "smooth", block: "center" });
        const storyEl = target.querySelector<HTMLElement>(
          "[data-word-story-root]",
        );
        storyEl?.focus({ preventScroll: true });
        return true;
      };
      if (!focusMountedNote()) {
        requestAnimationFrame(() => {
          focusMountedNote();
        });
      }
    },
    [session],
  );

  const handleRibbonActivateStory = useCallback(
    (storyId: string) => {
      if (
        storyId.startsWith(FOOTNOTE_STORY_PREFIX) ||
        storyId.startsWith(ENDNOTE_STORY_PREFIX)
      ) {
        handleNavigateNote(storyId);
        return;
      }
      if (
        activeBand &&
        session &&
        isStoryDescendantOf(session.ydoc, storyId, activeBand.storyId)
      ) {
        setActiveStoryId(storyId);
        return;
      }
      handleActivateNoteStory(storyId);
    },
    [activeBand, handleActivateNoteStory, handleNavigateNote, session],
  );

  const handleReturnToNoteAnchor = useCallback(
    (entry: WordDocNoteRefEntry) => {
      setActiveBand(null);
      setActiveStoryId(entry.anchorStoryId);
      if (session) {
        session.setSelection({
          kind: "text",
          storyId: entry.anchorStoryId,
          anchor: {
            blockId: entry.anchorBlockId,
            offset: entry.anchorOffset,
          },
          focus: {
            blockId: entry.anchorBlockId,
            offset: entry.anchorOffset,
          },
        });
      }
      const root = canvasScrollRef.current;
      if (root) {
        const escaped =
          typeof CSS !== "undefined" && typeof CSS.escape === "function"
            ? CSS.escape(entry.anchorBlockId)
            : entry.anchorBlockId.replaceAll('"', '\\"');
        const target = root.querySelector<HTMLElement>(
          `[data-word-block-id="${escaped}"]`,
        );
        target?.scrollIntoView({ behavior: "smooth", block: "center" });
      }
      requestAnimationFrame(() => {
        restoreWordStoryFocus(
          canvasScrollRef.current,
          session,
          entry.anchorStoryId,
        );
      });
    },
    [session],
  );

  const handleToggleFieldCodes = useCallback(() => {
    setShowFieldCodes((prev) => !prev);
  }, []);

  const handleViewZoomChange = useCallback(
    (next: number) => {
      const clamped = Math.min(2, Math.max(0.5, next));
      setEditZoom(clamped);
      if (viewMode === "print") {
        setPrintIsFitWidth(false);
        printZoomSeqRef.current += 1;
        setPrintZoomRequest({ scale: clamped, seq: printZoomSeqRef.current });
      }
    },
    [viewMode],
  );

  const showProtectionBanner = Boolean(protectedFlags?.isProtected);
  const showConvertedBanner = Boolean(importDiagnostics?.convertedFromFormat);
  const showOfflineBanner = !online;
  const showInfoErrorBanner = online && infoLoadError;
  const hasAnyBanner =
    showProtectionBanner ||
    showConvertedBanner ||
    showOfflineBanner ||
    showInfoErrorBanner;

  let cumulativePage = 1;

  const linkEditorOverlay =
    viewMode === "edit" && session && linkEditorState && linkEditorControls ? (
      <EditorLinkEditor
        key={linkEditorState.id}
        controls={linkEditorControls}
      />
    ) : null;

  const workspaceStyle = useMemo(
    () =>
      ({
        "--word-zoom": editZoom,
      }) as CSSProperties & Record<string, string | number>,
    [editZoom],
  );

  return (
    <div
      className="word-doc-workspace"
      style={workspaceStyle}
      data-testid="word-doc-edit-workspace"
      data-view-mode={viewMode}
      data-word-zoom={String(editZoom)}
    >
      {ribbonSlot !== undefined ? (
        ribbonSlot
      ) : session ? (
        <WordDocRibbon
          session={session}
          activeStoryId={activeStoryId}
          activeSectionIndex={activeSection?.sectionIndex ?? 0}
          activeBand={viewMode === "print" ? null : activeBand}
          viewMode={viewMode}
          viewSwitching={viewSwitching}
          readonly={readonly}
          showRuler={showRuler}
          showPageGuides={showPageGuides}
          showFormattingMarks={effectiveFormattingMarks}
          showFieldCodes={showFieldCodes}
          zoom={editZoom}
          isFitWidth={printIsFitWidth}
          printBusy={printBusy}
          markupMode={markupMode}
          showComments={showComments}
          protectedFlags={protectedFlags}
          workspaceId={workspaceId}
          docId={docId}
          onViewModeChange={onViewModeChange}
          onToggleRuler={handleToggleRulerPref}
          onTogglePageGuides={handleTogglePageGuidesPref}
          onToggleFormattingMarks={handleToggleFormattingMarks}
          onToggleFieldCodes={handleToggleFieldCodes}
          onZoomChange={handleViewZoomChange}
          onMarkupModeChange={onMarkupModeChange}
          onToggleShowComments={onToggleShowComments}
          onActivateStory={handleRibbonActivateStory}
          onActivateBand={handleActivateBand}
          onCloseHeaderFooter={handleCloseHeaderFooter}
          onOpenTabsDialog={() => {
            setContextMenuPos(null);
            setLinkEditorState(null);
            setTabsDialogOpen(true);
          }}
          onOpenLinkEditor={(anchorEl) => handleOpenLinkEditor(anchorEl)}
          onOpenStylesInspector={onOpenStylesInspector}
          onOpenCommentsSidecard={onOpenCommentsSidecard}
          onOpenReviewSidecard={onOpenReviewSidecard}
          onOpenFindReplaceSidecard={onOpenFindReplaceSidecard}
          onRefreshPreview={onRefreshPreview}
          onPrint={onPrint}
          onClipboardCut={handleClipboardCut}
          onClipboardCopy={handleClipboardCopy}
          onClipboardPaste={handleClipboardPaste}
          onRestoreEditorFocus={handleRestoreEditorFocus}
        />
      ) : null}

      {viewMode === "print" ? (
        <WordDocPrintViewer
          workspaceId={workspaceId}
          docId={docId}
          markupMode={markupMode}
          showComments={showComments}
          onToggleShowComments={onToggleShowComments}
          revisionKey={revisionKey}
          protectedFlags={protectedFlags}
          importDiagnostics={importDiagnostics}
          onMetaLoaded={onMetaLoaded}
          scrollToPageRef={scrollToPageRef}
          onDownloadPdf={onDownloadPdf}
          controlledZoomRequest={printZoomRequest}
          onZoomSelectionChange={(selection) => {
            if (selection === "fit-width") {
              setPrintIsFitWidth(true);
            } else {
              setPrintIsFitWidth(false);
              setEditZoom(selection);
            }
          }}
        />
      ) : (
        <>
          {hasAnyBanner ? (
            <div className="word-doc-banners" data-testid="word-doc-banners">
              {showInfoErrorBanner ? (
                <SettingsNotice
                  tone="warning"
                  data-testid="word-doc-info-error-banner"
                >
                  <Group
                    justify="space-between"
                    align="center"
                    gap="sm"
                    wrap="wrap"
                  >
                    <MyoxusText typographySlot="body-small">
                      {t["com.myoxus.word-doc.canvas.info-load-error"]()}
                    </MyoxusText>
                    {onRetryInfoLoad ? (
                      <Button
                        size="compact"
                        variant="secondary"
                        data-testid="word-doc-info-retry"
                        onClick={onRetryInfoLoad}
                      >
                        {t["Retry"]()}
                      </Button>
                    ) : null}
                  </Group>
                </SettingsNotice>
              ) : null}

              {showProtectionBanner && protectedFlags ? (
                <SettingsNotice
                  tone="warning"
                  data-testid="word-doc-protection-banner"
                >
                  <Group
                    justify="space-between"
                    align="center"
                    gap="sm"
                    wrap="wrap"
                  >
                    <Group gap="xs" align="center" wrap="nowrap">
                      <LockIcon aria-hidden />
                      <MyoxusText typographySlot="body-small">
                        {protectionBannerMessage(protectedFlags, t)}
                      </MyoxusText>
                    </Group>
                    <Group gap="xs" align="center" wrap="nowrap">
                      {protectedFlags.canUnlockInPlace &&
                      canEdit &&
                      online &&
                      onUnlockProtection ? (
                        <Button
                          size="compact"
                          variant="secondary"
                          prefix={<LockKeyholeIcon />}
                          disabled={unlockBusy}
                          aria-busy={unlockBusy}
                          data-testid="word-doc-unlock-protection"
                          onClick={() => void handleUnlockTrigger()}
                        >
                          {t["com.myoxus.editor.context-menu.unlock"]()}
                        </Button>
                      ) : null}
                      {canCreateDoc && online && onEditCopy ? (
                        <Button
                          size="compact"
                          variant="primary"
                          prefix={<DuplicateIcon />}
                          disabled={editCopyBusy}
                          aria-busy={editCopyBusy}
                          data-testid="word-doc-edit-copy"
                          onClick={() => void handleEditCopyClick()}
                        >
                          {t["com.myoxus.word-doc.protection.edit-copy"]()}
                        </Button>
                      ) : null}
                    </Group>
                  </Group>
                </SettingsNotice>
              ) : null}

              {showConvertedBanner && importDiagnostics?.convertedFromFormat ? (
                <SettingsNotice tone="info">
                  {t["com.myoxus.word-doc.print.diagnostics-converted"]({
                    format: importDiagnostics.convertedFromFormat.toUpperCase(),
                  })}
                </SettingsNotice>
              ) : null}

              {showOfflineBanner ? (
                <SettingsNotice tone="warning">
                  {t["com.myoxus.word-doc.print.offline-notice"]()}
                </SettingsNotice>
              ) : null}
            </div>
          ) : null}

          {session && activeSection && showRuler ? (
            <WordDocRuler
              session={session}
              section={activeSection}
              activeStoryId={activeStoryId}
              activeBlockId={activeBlockId}
              readonly={readonly || markupMode === "original"}
              shellRef={rulerShellRef}
            />
          ) : null}

          <div
            ref={setCanvasRef}
            className="word-doc-canvas-scroll"
            data-testid="word-doc-canvas-scroll"
            tabIndex={0}
            onScroll={handleCanvasScroll}
          >
            {!session || sections.length === 0 ? (
              <Stack align="center" justify="center" gap="sm" py="xl">
                <Loading />
                <MyoxusText tone="secondary" typographySlot="body-small">
                  {t["com.myoxus.word-doc.canvas.loading"]()}
                </MyoxusText>
              </Stack>
            ) : (
              <div className="word-doc-canvas-stack">
                {sections.map((section) => {
                  const startPage = cumulativePage;
                  cumulativePage +=
                    sectionPagesRef.current.get(section.sectionIndex) ?? 1;
                  return (
                    <WordDocSectionSheet
                      key={section.sectionIndex}
                      session={session}
                      section={section}
                      startPageNumber={startPage}
                      activeBand={activeBand}
                      readonly={readonly || markupMode === "original"}
                      showPageGuides={showPageGuides}
                      zoom={editZoom}
                      showFormattingMarks={effectiveFormattingMarks}
                      showFieldCodes={showFieldCodes}
                      onToggleFieldCodes={handleToggleFieldCodes}
                      markupMode={markupMode}
                      showComments={showComments}
                      workspaceId={workspaceId}
                      docId={docId}
                      onActivateBody={handleActivateBody}
                      onActivateBand={handleActivateBand}
                      onNavigateNote={handleNavigateNote}
                      onEstimatedPagesChange={handleSectionEstimatedPages}
                      onContextMenu={handleCanvasContextMenu}
                    />
                  );
                })}

                <WordDocNotesPane
                  session={session}
                  pageWidthPt={activeSection?.props.pageW ?? 612}
                  activeStoryId={activeStoryId}
                  activeSectionIndex={activeSection?.sectionIndex ?? 0}
                  editingHeaderOrFooter={activeBand !== null}
                  readonly={readonly || markupMode === "original"}
                  showFormattingMarks={effectiveFormattingMarks}
                  showFieldCodes={showFieldCodes}
                  onToggleFieldCodes={handleToggleFieldCodes}
                  markupMode={markupMode}
                  showComments={showComments}
                  workspaceId={workspaceId}
                  docId={docId}
                  onActivateStory={handleActivateNoteStory}
                  onReturnToAnchor={handleReturnToNoteAnchor}
                  onContextMenu={handleCanvasContextMenu}
                />
              </div>
            )}
          </div>

          {session ? (
            <>
              <WordDocTabsDialog
                open={tabsDialogOpen}
                onOpenChange={setTabsDialogOpen}
                session={session}
                activeStoryId={activeStoryId}
                readonly={readonly || markupMode === "original"}
                onRestoreEditorFocus={handleRestoreEditorFocus}
              />
              <WordDocContextMenu
                position={contextMenuPos}
                session={session}
                activeStoryId={activeStoryId}
                readonly={readonly || markupMode === "original"}
                trackChangesLocked={
                  session.isTrackChangesLocked() ||
                  protectedFlags?.editRestriction ===
                    WordDocEditProtection.TrackedChanges
                }
                onClose={handleCloseContextMenu}
                onCut={handleClipboardCut}
                onCopy={handleClipboardCopy}
                onPaste={handleClipboardPaste}
                onToggleMark={handleToggleQuickMark}
                onClearFormatting={handleClearFormatting}
                onOpenLinkEditor={(pos, linkTarget, objectTarget) =>
                  handleOpenLinkEditor(pos, linkTarget, objectTarget)
                }
                onFollowLink={(href) =>
                  openSafeWordDrawingLink(href, canvasScrollRef.current)
                }
                onOpenTabsDialog={() => {
                  setLinkEditorState(null);
                  setTabsDialogOpen(true);
                }}
                onToggleFieldCodes={handleToggleFieldCodes}
                onRefreshPreview={onRefreshPreview}
              />
              {linkEditorOverlay
                ? typeof document !== "undefined"
                  ? createPortal(linkEditorOverlay, document.body)
                  : linkEditorOverlay
                : null}
            </>
          ) : null}
        </>
      )}

      <Modal
        open={unlockOpen}
        onOpenChange={(open) => {
          if (!unlockBusy) setUnlockOpen(open);
        }}
        title={t["com.myoxus.word-doc.protection.unlock-title"]()}
        contentOptions={{ "data-testid": "word-doc-unlock-modal" }}
      >
        <Stack gap="md">
          <MyoxusText typographySlot="body-small" tone="secondary">
            {t["com.myoxus.word-doc.protection.unlock-description"]()}
          </MyoxusText>
          <Input
            type="password"
            label={t["com.myoxus.word-doc.protection.unlock-password-label"]()}
            value={unlockPassword}
            block
            disabled={unlockBusy}
            data-testid="word-doc-unlock-password-input"
            onChange={(value) => {
              setUnlockPassword(value);
              if (unlockError) setUnlockError(null);
            }}
            onEnter={() => void handleSubmitUnlock()}
          />
          {unlockError ? (
            <SettingsNotice tone="error" data-testid="word-doc-unlock-error">
              {unlockError}
            </SettingsNotice>
          ) : null}
          <Group justify="flex-end" gap="xs">
            <Button
              variant="secondary"
              disabled={unlockBusy}
              onClick={() => setUnlockOpen(false)}
            >
              {t["Cancel"]()}
            </Button>
            <Button
              variant="primary"
              disabled={unlockBusy || unlockPassword.length === 0}
              aria-busy={unlockBusy}
              data-testid="word-doc-unlock-submit"
              onClick={() => void handleSubmitUnlock()}
            >
              {t["com.myoxus.editor.context-menu.unlock"]()}
            </Button>
          </Group>
        </Stack>
      </Modal>
    </div>
  );
}
