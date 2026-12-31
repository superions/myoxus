// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import "./word-doc.css";

import { useUserPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import {
  deriveDocumentSyncStatus,
  type DocumentSyncBadgeStatus,
} from "@myoxus/core/desktop/pages/workspace/detail-page/document-status-bar";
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
  extractStoryText,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import type { WordDocNoteRefEntry } from "@virgultum/content/word-doc/notes-ops";
import {
  listDocumentSections,
  resolveEffectiveHeaderFooterStoryId,
  type WordDocSectionDescriptor,
} from "@virgultum/content/word-doc/section-ops";
import {
  type MouseEvent as ReactMouseEvent,
  type MutableRefObject,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { WordDocNotesPane } from "./notes-pane";
import { WordDocPrintViewer } from "./print-viewer";
import { WordDocRuler } from "./ruler";
import {
  type WordDocActiveHeaderFooterBand,
  WordDocSectionSheet,
} from "./section-sheet";
import { WORD_DOC_PEER_PALETTE_HEXES } from "./story-editor";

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
}

export interface WordDocStatusBarProps {
  readonly docId: string;
  readonly session: WordDocSession | null;
  readonly estimatedPages: number;
  readonly activeSectionIndex: number;
  readonly showRuler: boolean;
  readonly showPageGuides: boolean;
  readonly onToggleRuler: () => void;
  readonly onTogglePageGuides: () => void;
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
 * in the Edit Canvas (matching `WordDocProtectedFlags::blocks_body_mutate` plus
 * `TrackedChanges` enforcement until `WD-11b` wires tracked-change editing).
 */
export function isWordDocProtectionBodyReadonly(
  flags: WordDocProtectedFlags | null | undefined,
): boolean {
  if (!flags?.isProtected) return false;
  if (flags.signed || flags.writeProtected) return true;
  return (
    flags.editRestriction === WordDocEditProtection.ReadOnly ||
    flags.editRestriction === WordDocEditProtection.Forms ||
    flags.editRestriction === WordDocEditProtection.Comments ||
    flags.editRestriction === WordDocEditProtection.TrackedChanges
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
            data-testid="word-doc-toggle-ruler"
            onClick={onToggleRuler}
          >
            {t["com.myoxus.word-doc.status.ruler"]()}
          </Button>
          <Button
            size="compact"
            variant={showPageGuides ? "secondary" : "plain"}
            aria-pressed={showPageGuides}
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
 * optional Ribbon slot (`WD-07a-2`), 5-mode protection banner ("Edit copy" +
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
  showFormattingMarks = false,
  ribbonSlot,
  onCanvasContainerChange,
  onMetaLoaded,
  scrollToPageRef,
  onEditCopy,
  onUnlockProtection,
  onContextMenu,
  onEstimatedPagesChange,
  onActiveSectionChange,
}: WordDocWorkspaceSurfaceProps) {
  const t = useI18n();
  const online = useSystemOnline();
  const { effectivePreferences } = useUserPreferences();

  const showRuler = effectivePreferences?.wordDocShowRuler ?? true;
  const showPageGuides = effectivePreferences?.wordDocShowPageGuides ?? true;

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

  useEffect(() => {
    setActiveStoryId(BODY_STORY_ID);
    setActiveBand(null);
    setPinnedSectionIndex(0);
    sectionPagesRef.current.clear();
    setSectionPagesVersion((v) => v + 1);
  }, [docId]);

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

  // Clear `activeBand` if a remote edit deletes its section or unlinks its story
  // so the body is never trapped dimmed/readonly without a visible Close button.
  useEffect(() => {
    if (!activeBand || !session?.root) return;
    if (activeBand.sectionIndex >= sections.length) {
      setActiveBand(null);
      setActiveStoryId(BODY_STORY_ID);
      return;
    }
    const currentEffective = resolveEffectiveHeaderFooterStoryId(
      session.ydoc,
      activeBand.sectionIndex,
      activeBand.kind,
      "default",
    );
    if (currentEffective !== activeBand.storyId) {
      setActiveBand(null);
      setActiveStoryId(BODY_STORY_ID);
    }
  }, [activeBand, docVersion, sections.length, session]);

  const handleActivateBody = useCallback(
    (storyId: string, sectionIndex: number) => {
      setActiveBand(null);
      setActiveStoryId(storyId);
      setPinnedSectionIndex(sectionIndex);
    },
    [],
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
    if (sections.length === 0) {
      onEstimatedPagesChange?.(1);
      return;
    }
    let total = 0;
    for (const sec of sections) {
      total += sectionPagesRef.current.get(sec.sectionIndex) ?? 1;
    }
    onEstimatedPagesChange?.(Math.max(1, total));
  }, [onEstimatedPagesChange, sectionPagesVersion, sections]);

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
      const root = canvasScrollRef.current;
      if (!root) return;
      const escaped =
        typeof CSS !== "undefined" && typeof CSS.escape === "function"
          ? CSS.escape(noteStoryId)
          : noteStoryId.replaceAll('"', '\\"');
      const target = root.querySelector<HTMLElement>(
        `[data-word-note-story="${escaped}"]`,
      );
      target?.scrollIntoView({ behavior: "smooth", block: "center" });
      const storyEl = target?.querySelector<HTMLElement>(
        "[data-word-story-root]",
      );
      storyEl?.focus({ preventScroll: true });
    },
    [session],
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
      if (!root) return;
      const escaped =
        typeof CSS !== "undefined" && typeof CSS.escape === "function"
          ? CSS.escape(entry.anchorBlockId)
          : entry.anchorBlockId.replaceAll('"', '\\"');
      const target = root.querySelector<HTMLElement>(
        `[data-word-block-id="${escaped}"]`,
      );
      target?.scrollIntoView({ behavior: "smooth", block: "center" });
    },
    [session],
  );

  if (viewMode === "print") {
    return (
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
      />
    );
  }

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

  return (
    <div
      className="word-doc-workspace"
      data-testid="word-doc-edit-workspace"
      data-view-mode={viewMode}
    >
      {ribbonSlot ?? null}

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
          readonly={readonly}
          shellRef={rulerShellRef}
        />
      ) : null}

      <div
        ref={setCanvasRef}
        className="word-doc-canvas-scroll"
        data-testid="word-doc-canvas-scroll"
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
                  readonly={readonly}
                  showPageGuides={showPageGuides}
                  showFormattingMarks={showFormattingMarks}
                  markupMode={markupMode}
                  showComments={showComments}
                  workspaceId={workspaceId}
                  docId={docId}
                  onActivateBody={handleActivateBody}
                  onActivateBand={handleActivateBand}
                  onNavigateNote={handleNavigateNote}
                  onEstimatedPagesChange={handleSectionEstimatedPages}
                  onContextMenu={onContextMenu}
                />
              );
            })}

            <WordDocNotesPane
              session={session}
              pageWidthPt={activeSection?.props.pageW ?? 612}
              activeStoryId={activeStoryId}
              editingHeaderOrFooter={activeBand !== null}
              readonly={readonly}
              showFormattingMarks={showFormattingMarks}
              markupMode={markupMode}
              showComments={showComments}
              workspaceId={workspaceId}
              docId={docId}
              onActivateStory={handleActivateNoteStory}
              onReturnToAnchor={handleReturnToNoteAnchor}
            />
          </div>
        )}
      </div>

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
