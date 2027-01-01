// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  WordDocMarkupViewMode,
  WordDocProtectedFlags,
} from "@myoxus/core/modules/word-doc/api";
import { WordDocEditProtection } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowLeftSmallIcon,
  ArrowRightSmallIcon,
  ChevronDownIcon,
  CloseIcon,
  CommentIcon,
  DoneIcon,
  EditIcon,
  ListChecksIcon,
  LockIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MenuSeparator,
  Stack,
  ToolbarRibbonGroup,
  ToolbarRibbonRow,
  ToolbarRibbonSelect,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import type { WordDocSession } from "@virgultum/content/word-doc";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { readSelectedQuoteInDeltaSpace } from "./selection-ops";
import {
  getSelectedRevisionId,
  listOrderedRevisionItems,
  navigateWordDocRevision,
  scrollToRevisionInContainer,
  setSelectedRevisionId,
  subscribeSelectedRevisionId,
} from "./story-decorations/revisions";

export interface WordDocReviewRibbonProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly viewMode?: "edit" | "print";
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly onMarkupModeChange?: (next: WordDocMarkupViewMode) => void;
  readonly showComments?: boolean;
  readonly onToggleShowComments?: (next: boolean) => void;
  readonly protectedFlags?: WordDocProtectedFlags | null;
  readonly onOpenCommentsSidecard?: () => void;
  readonly onOpenReviewSidecard?: () => void;
  readonly onOpenFindReplaceSidecard?: () => void;
  readonly onRefreshPreview?: () => void;
}

const MARKUP_MODE_OPTIONS: ReadonlyArray<{
  readonly value: WordDocMarkupViewMode;
  readonly labelKey:
    | "com.myoxus.word-doc.review.markup-mode.all"
    | "com.myoxus.word-doc.review.markup-mode.simple"
    | "com.myoxus.word-doc.review.markup-mode.none"
    | "com.myoxus.word-doc.review.markup-mode.original";
}> = [
  {
    value: "all_markup",
    labelKey: "com.myoxus.word-doc.review.markup-mode.all",
  },
  {
    value: "simple_markup",
    labelKey: "com.myoxus.word-doc.review.markup-mode.simple",
  },
  {
    value: "no_markup",
    labelKey: "com.myoxus.word-doc.review.markup-mode.none",
  },
  {
    value: "original",
    labelKey: "com.myoxus.word-doc.review.markup-mode.original",
  },
];

/**
 * WordCraft Studio **Review** ribbon tab (`WD-11b`):
 * - **Comments**: New comment shortcut (works for Editor and `DocRole::Commenter`)
 *   plus Comments sidecard toggle.
 * - **Tracking**: Track Changes toggle (enforcing `w:edit="trackedChanges"` lock),
 *   4-mode Markup View selector (`All Markup` / `Simple Markup` / `No Markup` /
 *   `Original`), and Reviewing Pane sidecard button.
 * - **Changes**: Previous/Next revision navigation plus Accept & Reject (single
 *   and all) with protection lock enforcement.
 */
export function WordDocReviewRibbon({
  session,
  activeStoryId,
  readonly,
  viewMode = "edit",
  markupMode = "all_markup",
  onMarkupModeChange,
  protectedFlags,
  onOpenCommentsSidecard,
  onOpenReviewSidecard,
  onRefreshPreview,
}: WordDocReviewRibbonProps) {
  const t = useI18n();
  const rootRef = useRef<HTMLDivElement>(null);
  const [revVersion, setRevVersion] = useState(0);
  const [selectedRevId, setSelectedRevIdState] = useState<string | null>(() =>
    getSelectedRevisionId(session),
  );
  const [openMenu, setOpenMenu] = useState<
    "markup" | "accept" | "reject" | null
  >(null);

  useEffect(() => {
    setSelectedRevIdState(getSelectedRevisionId(session));
    const unsubSession = session.subscribe(() => {
      setRevVersion((v) => v + 1);
    });
    const unsubFocus = subscribeSelectedRevisionId(session, () => {
      setSelectedRevIdState(getSelectedRevisionId(session));
    });
    return () => {
      unsubSession();
      unsubFocus();
    };
  }, [session]);

  const { trackChangesActive, trackChangesLocked, revisionItems, canComment } =
    useMemo(() => {
      void revVersion;
      const locked =
        session.isTrackChangesLocked() ||
        protectedFlags?.editRestriction ===
          WordDocEditProtection.TrackedChanges;
      const active = locked || session.isTrackingChanges();
      const items = listOrderedRevisionItems(session);
      return {
        trackChangesActive: active,
        trackChangesLocked: locked,
        revisionItems: items,
        canComment: session.hasNewCommentHook(),
      };
    }, [protectedFlags?.editRestriction, revVersion, session]);

  const keepEditorFocus = useCallback((event: ReactMouseEvent<HTMLElement>) => {
    event.preventDefault();
  }, []);

  const resolveCanvasRoot = useCallback((): HTMLElement | null => {
    return (
      rootRef.current?.closest<HTMLElement>(
        '[data-testid="word-doc-edit-workspace"]',
      ) ?? null
    );
  }, []);

  const handleNewComment = useCallback(() => {
    if (!session.hasNewCommentHook()) return;
    const quote = readSelectedQuoteInDeltaSpace(session, activeStoryId);
    void session.requestNewComment(quote || undefined);
  }, [activeStoryId, session]);

  const handleToggleTrackChanges = useCallback(() => {
    if (readonly || session.readonly) return;
    if (trackChangesLocked && trackChangesActive) return;
    const next = !trackChangesActive;
    session.setTrackChangesEnabled(next);
    if (next && (markupMode === "no_markup" || markupMode === "original")) {
      onMarkupModeChange?.("all_markup");
    }
  }, [
    markupMode,
    onMarkupModeChange,
    readonly,
    session,
    trackChangesActive,
    trackChangesLocked,
  ]);

  const ensureMarkupVisibleForNavigation = useCallback(() => {
    if (markupMode !== "all_markup") {
      onMarkupModeChange?.("all_markup");
    }
  }, [markupMode, onMarkupModeChange]);

  const handleNavigate = useCallback(
    (delta: 1 | -1) => {
      if (revisionItems.length === 0) return;
      ensureMarkupVisibleForNavigation();
      const target = navigateWordDocRevision(
        session,
        delta,
        resolveCanvasRoot(),
      );
      if (target) {
        requestAnimationFrame(() => {
          scrollToRevisionInContainer(
            resolveCanvasRoot(),
            session,
            target.revId,
          );
        });
      }
    },
    [
      ensureMarkupVisibleForNavigation,
      resolveCanvasRoot,
      revisionItems.length,
      session,
    ],
  );

  const resolveActiveRevId = useCallback((): string | null => {
    if (
      selectedRevId &&
      revisionItems.some((item) => item.revId === selectedRevId)
    ) {
      return selectedRevId;
    }
    return revisionItems[0]?.revId ?? null;
  }, [revisionItems, selectedRevId]);

  const handleAcceptCurrent = useCallback(
    (moveNext: boolean) => {
      if (readonly || session.readonly || trackChangesLocked) return;
      const targetId = resolveActiveRevId();
      if (!targetId) return;
      const idx = revisionItems.findIndex((item) => item.revId === targetId);
      const res = session.acceptRevision(targetId);
      if (res.changed) {
        onRefreshPreview?.();
      }
      if (moveNext) {
        const remaining = listOrderedRevisionItems(session);
        if (remaining.length > 0) {
          const next =
            remaining[Math.min(Math.max(0, idx), remaining.length - 1)]!;
          setSelectedRevisionId(session, next.revId);
          requestAnimationFrame(() => {
            scrollToRevisionInContainer(
              resolveCanvasRoot(),
              session,
              next.revId,
            );
          });
        } else {
          setSelectedRevisionId(session, null);
        }
      }
    },
    [
      onRefreshPreview,
      readonly,
      resolveActiveRevId,
      resolveCanvasRoot,
      revisionItems,
      session,
      trackChangesLocked,
    ],
  );

  const handleRejectCurrent = useCallback(
    (moveNext: boolean) => {
      if (readonly || session.readonly || trackChangesLocked) return;
      const targetId = resolveActiveRevId();
      if (!targetId) return;
      const idx = revisionItems.findIndex((item) => item.revId === targetId);
      const res = session.rejectRevision(targetId);
      if (res.changed) {
        onRefreshPreview?.();
      }
      if (moveNext) {
        const remaining = listOrderedRevisionItems(session);
        if (remaining.length > 0) {
          const next =
            remaining[Math.min(Math.max(0, idx), remaining.length - 1)]!;
          setSelectedRevisionId(session, next.revId);
          requestAnimationFrame(() => {
            scrollToRevisionInContainer(
              resolveCanvasRoot(),
              session,
              next.revId,
            );
          });
        } else {
          setSelectedRevisionId(session, null);
        }
      }
    },
    [
      onRefreshPreview,
      readonly,
      resolveActiveRevId,
      resolveCanvasRoot,
      revisionItems,
      session,
      trackChangesLocked,
    ],
  );

  const handleAcceptAll = useCallback(() => {
    if (readonly || session.readonly || trackChangesLocked) return;
    const res = session.acceptAllRevisions();
    setSelectedRevisionId(session, null);
    if (res.changed) {
      onRefreshPreview?.();
    }
  }, [onRefreshPreview, readonly, session, trackChangesLocked]);

  const handleRejectAll = useCallback(() => {
    if (readonly || session.readonly || trackChangesLocked) return;
    const res = session.rejectAllRevisions();
    setSelectedRevisionId(session, null);
    if (res.changed) {
      onRefreshPreview?.();
    }
  }, [onRefreshPreview, readonly, session, trackChangesLocked]);

  const activeMarkupOption =
    MARKUP_MODE_OPTIONS.find((opt) => opt.value === markupMode) ??
    MARKUP_MODE_OPTIONS[0]!;
  const canMutateRevisions =
    !readonly && !session.readonly && !trackChangesLocked;
  const hasRevisions = revisionItems.length > 0;

  return (
    <div ref={rootRef}>
      <ToolbarRibbonRow>
        <ToolbarScrollGroup>
          {/* Group 1: Comments */}
          <ToolbarRibbonGroup
            label={t["com.myoxus.word-doc.ribbon.review.group.comments"]()}
          >
            <Stack gap="2xs">
              <Group gap="2xs" wrap="nowrap">
                <Button
                  size="compact"
                  variant="plain"
                  prefix={<CommentIcon />}
                  disabled={!canComment || viewMode === "print"}
                  data-testid="word-doc-review-new-comment"
                  onMouseDown={keepEditorFocus}
                  onClick={handleNewComment}
                >
                  {t["com.myoxus.word-doc.context-menu.new-comment"]()}
                </Button>
              </Group>
              <Group gap="2xs" wrap="nowrap">
                <Button
                  size="compact"
                  variant="plain"
                  disabled={!onOpenCommentsSidecard}
                  data-testid="word-doc-review-open-comments"
                  onMouseDown={keepEditorFocus}
                  onClick={() => onOpenCommentsSidecard?.()}
                >
                  {t["com.myoxus.word-doc.review.comments.open"]()}
                </Button>
              </Group>
            </Stack>
          </ToolbarRibbonGroup>

          {/* Group 2: Tracking */}
          <ToolbarRibbonGroup
            label={t["com.myoxus.word-doc.ribbon.review.group.tracking"]()}
          >
            <Stack gap="2xs">
              <Group gap="2xs" wrap="nowrap" align="center">
                <Button
                  size="compact"
                  variant={trackChangesActive ? "primary" : "plain"}
                  prefix={trackChangesLocked ? <LockIcon /> : <EditIcon />}
                  aria-pressed={trackChangesActive}
                  disabled={
                    readonly ||
                    session.readonly ||
                    (trackChangesLocked && trackChangesActive)
                  }
                  tooltip={
                    trackChangesLocked
                      ? t[
                          "com.myoxus.word-doc.review.track-changes.locked-tooltip"
                        ]()
                      : undefined
                  }
                  data-testid="word-doc-track-changes-toggle"
                  onMouseDown={keepEditorFocus}
                  onClick={handleToggleTrackChanges}
                >
                  {t["com.myoxus.word-doc.review.track-changes"]()}
                </Button>
                <Button
                  size="compact"
                  variant="plain"
                  prefix={<ListChecksIcon />}
                  disabled={!onOpenReviewSidecard}
                  tooltip={t["com.myoxus.word-doc.review.pane.tooltip"]()}
                  data-testid="word-doc-open-review-sidecard"
                  onMouseDown={keepEditorFocus}
                  onClick={() => onOpenReviewSidecard?.()}
                >
                  <Group gap="2xs" wrap="nowrap" align="center">
                    <span>{t["com.myoxus.word-doc.review.pane.title"]()}</span>
                    {hasRevisions ? (
                      <Badge
                        tone="neutral"
                        data-testid="word-doc-review-count-badge"
                      >
                        {revisionItems.length}
                      </Badge>
                    ) : null}
                  </Group>
                </Button>
              </Group>
              <Group gap="2xs" wrap="nowrap" align="center">
                <Menu
                  rootOptions={{
                    open: openMenu === "markup",
                    onOpenChange: (o) => setOpenMenu(o ? "markup" : null),
                  }}
                  items={
                    <>
                      {MARKUP_MODE_OPTIONS.map((opt) => (
                        <MenuItem
                          key={opt.value}
                          checked={markupMode === opt.value}
                          data-testid={`word-doc-markup-mode-${opt.value}`}
                          onSelect={() => {
                            onMarkupModeChange?.(opt.value);
                          }}
                        >
                          {t[opt.labelKey]()}
                        </MenuItem>
                      ))}
                    </>
                  }
                >
                  <ToolbarRibbonSelect
                    aria-label={`${t[
                      "com.myoxus.word-doc.review.markup-mode.label"
                    ]()} · ${t[activeMarkupOption.labelKey]()}`}
                    data-testid="word-doc-markup-mode-select"
                    onMouseDown={keepEditorFocus}
                  >
                    {t[activeMarkupOption.labelKey]()}
                  </ToolbarRibbonSelect>
                </Menu>
              </Group>
            </Stack>
          </ToolbarRibbonGroup>

          {/* Group 3: Changes */}
          <ToolbarRibbonGroup
            label={t["com.myoxus.word-doc.ribbon.review.group.changes"]()}
          >
            <Stack gap="2xs">
              <Group gap="2xs" wrap="nowrap" align="center">
                <Button
                  size="compact"
                  variant="plain"
                  prefix={<DoneIcon />}
                  disabled={!canMutateRevisions || !hasRevisions}
                  tooltip={
                    trackChangesLocked
                      ? t[
                          "com.myoxus.word-doc.review.track-changes.locked-tooltip"
                        ]()
                      : undefined
                  }
                  data-testid="word-doc-rev-accept"
                  onMouseDown={keepEditorFocus}
                  onClick={() => handleAcceptCurrent(true)}
                >
                  {t["com.myoxus.word-doc.review.accept"]()}
                </Button>
                <Menu
                  rootOptions={{
                    open: openMenu === "accept",
                    onOpenChange: (o) => setOpenMenu(o ? "accept" : null),
                  }}
                  items={
                    <>
                      <MenuItem
                        disabled={!canMutateRevisions || !hasRevisions}
                        data-testid="word-doc-rev-accept-next"
                        onSelect={() => handleAcceptCurrent(true)}
                      >
                        {t["com.myoxus.word-doc.review.accept-and-next"]()}
                      </MenuItem>
                      <MenuSeparator />
                      <MenuItem
                        disabled={!canMutateRevisions || !hasRevisions}
                        data-testid="word-doc-rev-accept-all"
                        onSelect={handleAcceptAll}
                      >
                        {t["com.myoxus.word-doc.review.accept-all"]()}
                      </MenuItem>
                    </>
                  }
                >
                  <IconButton
                    size="xs"
                    variant="plain"
                    disabled={!canMutateRevisions || !hasRevisions}
                    aria-label={t["com.myoxus.word-doc.review.accept"]()}
                    data-testid="word-doc-rev-accept-menu"
                    icon={<ChevronDownIcon />}
                    onMouseDown={keepEditorFocus}
                  />
                </Menu>

                <Button
                  size="compact"
                  variant="plain"
                  prefix={<CloseIcon />}
                  disabled={!canMutateRevisions || !hasRevisions}
                  tooltip={
                    trackChangesLocked
                      ? t[
                          "com.myoxus.word-doc.review.track-changes.locked-tooltip"
                        ]()
                      : undefined
                  }
                  data-testid="word-doc-rev-reject"
                  onMouseDown={keepEditorFocus}
                  onClick={() => handleRejectCurrent(true)}
                >
                  {t["com.myoxus.word-doc.review.reject"]()}
                </Button>
                <Menu
                  rootOptions={{
                    open: openMenu === "reject",
                    onOpenChange: (o) => setOpenMenu(o ? "reject" : null),
                  }}
                  items={
                    <>
                      <MenuItem
                        disabled={!canMutateRevisions || !hasRevisions}
                        data-testid="word-doc-rev-reject-next"
                        onSelect={() => handleRejectCurrent(true)}
                      >
                        {t["com.myoxus.word-doc.review.reject-and-next"]()}
                      </MenuItem>
                      <MenuSeparator />
                      <MenuItem
                        disabled={!canMutateRevisions || !hasRevisions}
                        data-testid="word-doc-rev-reject-all"
                        onSelect={handleRejectAll}
                      >
                        {t["com.myoxus.word-doc.review.reject-all"]()}
                      </MenuItem>
                    </>
                  }
                >
                  <IconButton
                    size="xs"
                    variant="plain"
                    disabled={!canMutateRevisions || !hasRevisions}
                    aria-label={t["com.myoxus.word-doc.review.reject"]()}
                    data-testid="word-doc-rev-reject-menu"
                    icon={<ChevronDownIcon />}
                    onMouseDown={keepEditorFocus}
                  />
                </Menu>
              </Group>

              <Group gap="2xs" wrap="nowrap" align="center">
                <Button
                  size="compact"
                  variant="plain"
                  prefix={<ArrowLeftSmallIcon />}
                  disabled={!hasRevisions || viewMode === "print"}
                  data-testid="word-doc-rev-prev"
                  onMouseDown={keepEditorFocus}
                  onClick={() => handleNavigate(-1)}
                >
                  {t["com.myoxus.word-doc.review.prev"]()}
                </Button>
                <Button
                  size="compact"
                  variant="plain"
                  prefix={<ArrowRightSmallIcon />}
                  disabled={!hasRevisions || viewMode === "print"}
                  data-testid="word-doc-rev-next"
                  onMouseDown={keepEditorFocus}
                  onClick={() => handleNavigate(1)}
                >
                  {t["com.myoxus.word-doc.review.next"]()}
                </Button>
              </Group>
            </Stack>
          </ToolbarRibbonGroup>
        </ToolbarScrollGroup>
      </ToolbarRibbonRow>
    </div>
  );
}
