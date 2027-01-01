// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  formatRevisionTimestamp,
  getSelectedRevisionId,
  listOrderedRevisionItems,
  scrollToRevisionInContainer,
  setSelectedRevisionId,
  subscribeSelectedRevisionId,
  type WordDocRevisionSummaryItem,
} from "@myoxus/core/editor/virgultum/word-doc/story-decorations/revisions";
import { ViewContextSurface } from "@myoxus/core/modules/workbench";
import { WordDocEditProtection } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { CloseIcon, DoneIcon, ListChecksIcon } from "@myoxus/icons/react";
import {
  Badge,
  Button,
  EmptyState,
  Group,
  IconButton,
  MyoxusText,
  SettingsNotice,
  ShellPanelScroll,
  Stack,
  SurfaceList,
  SurfaceListItem,
} from "@myoxus/ui-facade";
import type { WordDocRevisionKind } from "@virgultum/content/word-doc";
import type { WordDocRevisionTargetKind } from "@virgultum/content/word-doc/track-changes";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

import { useWordDocSessionContext } from "../word-doc-session-context";

const WORD_DOC_VIEW_FAMILIES = ["document-page"] as const;

export interface WordDocSidecardStubProps {
  readonly docId: string;
  readonly workspaceId: string;
  readonly readonly: boolean;
}

function resolveKindMeta(
  kind: WordDocRevisionKind,
  moveName: string | undefined,
  t: ReturnType<typeof useI18n>,
): {
  readonly label: string;
  readonly tone: "success" | "error" | "info" | "neutral";
} {
  const isMove = typeof moveName === "string" && moveName.trim().length > 0;
  switch (kind) {
    case "insert":
      return {
        label: isMove
          ? t["com.myoxus.word-doc.review.kind.move-to"]()
          : t["com.myoxus.word-doc.review.kind.insert"](),
        tone: "success",
      };
    case "delete":
      return {
        label: isMove
          ? t["com.myoxus.word-doc.review.kind.move-from"]()
          : t["com.myoxus.word-doc.review.kind.delete"](),
        tone: "error",
      };
    case "format":
      return {
        label: t["com.myoxus.word-doc.review.kind.format"](),
        tone: "info",
      };
  }
}

function resolveTargetFallbackLabel(
  targetKind: WordDocRevisionTargetKind | undefined,
  t: ReturnType<typeof useI18n>,
): string {
  switch (targetKind) {
    case "paraMark":
      return t["com.myoxus.word-doc.review.target.para-break"]();
    case "tableProps":
    case "row":
    case "cellProps":
      return t["com.myoxus.word-doc.review.target.table"]();
    case "sectionProps":
      return t["com.myoxus.word-doc.review.target.section"]();
    case "style":
      return t["com.myoxus.word-doc.review.target.style"]();
    case "paraProps":
    case "run":
    default:
      return t["com.myoxus.word-doc.review.target.formatting"]();
  }
}

/**
 * WordCraft Reviewing Pane right-sidebar surface (`surfaceId="review"`, `WD-11b`).
 *
 * Lists every active tracked revision in document order with semantic kind
 * badges, author, locale-formatted timestamp, live excerpt, click-to-jump
 * canvas highlight, and single/bulk Accept & Reject actions gated by
 * `w:edit="trackedChanges"` protection enforcement.
 */
export function WordDocReviewSidecard({
  readonly,
}: WordDocSidecardStubProps): ReactNode {
  const t = useI18n();
  const ctx = useWordDocSessionContext();
  const session = ctx?.session ?? null;
  const markupMode = ctx?.markupMode ?? "all_markup";
  const onMarkupModeChange = ctx?.onMarkupModeChange;
  const protectedFlags = ctx?.protectedFlags ?? null;
  const container$ = ctx?.container$;
  const refreshPreview = ctx?.refreshPreview;

  const [revVersion, setRevVersion] = useState(0);
  const [selectedRevId, setSelectedRevIdState] = useState<string | null>(() =>
    session ? getSelectedRevisionId(session) : null,
  );

  useEffect(() => {
    if (!session) {
      setSelectedRevIdState(null);
      return;
    }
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

  const { items, trackChangesLocked } = useMemo(() => {
    void revVersion;
    if (!session) {
      return {
        items: [] as readonly WordDocRevisionSummaryItem[],
        trackChangesLocked:
          protectedFlags?.editRestriction ===
          WordDocEditProtection.TrackedChanges,
      };
    }
    const locked =
      session.isTrackChangesLocked() ||
      protectedFlags?.editRestriction === WordDocEditProtection.TrackedChanges;
    return {
      items: listOrderedRevisionItems(session),
      trackChangesLocked: locked,
    };
  }, [protectedFlags?.editRestriction, revVersion, session]);

  const isPrintMode = ctx?.viewMode === "print";
  const canMutate =
    Boolean(session) &&
    !readonly &&
    !isPrintMode &&
    !(session?.readonly ?? true) &&
    !trackChangesLocked;

  const handleSelectItem = useCallback(
    (item: WordDocRevisionSummaryItem) => {
      if (!session) return;
      if (markupMode !== "all_markup") {
        onMarkupModeChange?.("all_markup");
      }
      setSelectedRevisionId(session, item.revId);
      if (isPrintMode) return;
      requestAnimationFrame(() => {
        scrollToRevisionInContainer(
          container$?.value ?? null,
          session,
          item.revId,
        );
      });
    },
    [container$, isPrintMode, markupMode, onMarkupModeChange, session],
  );

  const handleAccept = useCallback(
    (revId: string) => {
      if (!session || !canMutate) return;
      session.acceptRevision(revId);
      if (getSelectedRevisionId(session) === revId) {
        setSelectedRevisionId(session, null);
      }
      refreshPreview?.();
    },
    [canMutate, refreshPreview, session],
  );

  const handleReject = useCallback(
    (revId: string) => {
      if (!session || !canMutate) return;
      session.rejectRevision(revId);
      if (getSelectedRevisionId(session) === revId) {
        setSelectedRevisionId(session, null);
      }
      refreshPreview?.();
    },
    [canMutate, refreshPreview, session],
  );

  const handleAcceptAll = useCallback(() => {
    if (!session || !canMutate) return;
    session.acceptAllRevisions();
    setSelectedRevisionId(session, null);
    refreshPreview?.();
  }, [canMutate, refreshPreview, session]);

  const handleRejectAll = useCallback(() => {
    if (!session || !canMutate) return;
    session.rejectAllRevisions();
    setSelectedRevisionId(session, null);
    refreshPreview?.();
  }, [canMutate, refreshPreview, session]);

  return (
    <ViewContextSurface
      surfaceId="review"
      order={65}
      label={t["com.myoxus.word-doc.review.pane.title"]()}
      tooltip={t["com.myoxus.word-doc.review.pane.tooltip"]()}
      icon={<ListChecksIcon />}
      viewFamilies={WORD_DOC_VIEW_FAMILIES}
      boundedBody
    >
      <Stack gap="xs" h="100%" data-testid="word-doc-review-sidecard">
        {trackChangesLocked ? (
          <SettingsNotice
            tone="warning"
            data-testid="word-doc-review-locked-notice"
          >
            {t["com.myoxus.word-doc.review.locked.notice"]()}
          </SettingsNotice>
        ) : null}

        <Group justify="space-between" align="center" wrap="wrap" gap="xs">
          <Badge tone="neutral" data-testid="word-doc-review-total-badge">
            {t["com.myoxus.word-doc.review.summary.count"]({
              count: String(items.length),
            })}
          </Badge>
          {canMutate && items.length > 0 ? (
            <Group gap="2xs" wrap="wrap">
              <Button
                size="compact"
                variant="secondary"
                prefix={<DoneIcon />}
                tooltip={t["com.myoxus.word-doc.review.accept-all"]()}
                data-testid="word-doc-review-accept-all"
                onClick={handleAcceptAll}
              >
                {t["com.myoxus.word-doc.review.accept-all"]()}
              </Button>
              <Button
                size="compact"
                variant="plain"
                prefix={<CloseIcon />}
                tooltip={t["com.myoxus.word-doc.review.reject-all"]()}
                data-testid="word-doc-review-reject-all"
                onClick={handleRejectAll}
              >
                {t["com.myoxus.word-doc.review.reject-all"]()}
              </Button>
            </Group>
          ) : null}
        </Group>

        <ShellPanelScroll>
          {items.length === 0 ? (
            <EmptyState
              media={<ListChecksIcon />}
              title={t["com.myoxus.word-doc.review.empty.title"]()}
              description={t["com.myoxus.word-doc.review.empty.description"]()}
              data-testid="word-doc-review-empty"
            />
          ) : (
            <SurfaceList
              label={t["com.myoxus.word-doc.review.pane.title"]()}
              gap="xs"
            >
              {items.map((item) => {
                const kindMeta = resolveKindMeta(
                  item.meta.kind,
                  item.meta.moveName,
                  t,
                );
                const author =
                  item.meta.author.trim() ||
                  t["com.myoxus.word-doc.review.unknown-author"]();
                const timestamp = formatRevisionTimestamp(
                  item.meta.date,
                  t.language,
                );
                const excerpt =
                  item.excerpt ||
                  resolveTargetFallbackLabel(
                    item.primaryOccurrence?.targetKind,
                    t,
                  );
                const isSelected = selectedRevId === item.revId;
                return (
                  <SurfaceListItem
                    key={item.revId}
                    appearance="card"
                    component="article"
                    density="compact"
                    fullWidth
                    interactive
                    layout="column"
                    selected={isSelected}
                    data-testid={`word-doc-review-item-${item.revId}`}
                    data-revision-kind={item.meta.kind}
                    onClick={() => handleSelectItem(item)}
                  >
                    <Group
                      justify="space-between"
                      align="center"
                      wrap="nowrap"
                      w="100%"
                      gap="xs"
                    >
                      <Group gap="xs" align="center" wrap="nowrap" miw={0}>
                        <Badge tone={kindMeta.tone}>{kindMeta.label}</Badge>
                        <MyoxusText typographySlot="label" truncate>
                          {author}
                        </MyoxusText>
                      </Group>
                      {canMutate ? (
                        <Group gap="2xs" wrap="nowrap">
                          <IconButton
                            size="xs"
                            variant="plain"
                            aria-label={t[
                              "com.myoxus.word-doc.review.accept"
                            ]()}
                            tooltip={t["com.myoxus.word-doc.review.accept"]()}
                            data-testid={`word-doc-review-accept-${item.revId}`}
                            icon={<DoneIcon />}
                            onClick={(e) => {
                              e.stopPropagation();
                              handleAccept(item.revId);
                            }}
                          />
                          <IconButton
                            size="xs"
                            variant="plain"
                            aria-label={t[
                              "com.myoxus.word-doc.review.reject"
                            ]()}
                            tooltip={t["com.myoxus.word-doc.review.reject"]()}
                            data-testid={`word-doc-review-reject-${item.revId}`}
                            icon={<CloseIcon />}
                            onClick={(e) => {
                              e.stopPropagation();
                              handleReject(item.revId);
                            }}
                          />
                        </Group>
                      ) : null}
                    </Group>

                    {timestamp ? (
                      <MyoxusText typographySlot="caption" tone="secondary">
                        {timestamp}
                      </MyoxusText>
                    ) : null}

                    <MyoxusText typographySlot="body" lineClamp={3}>
                      {excerpt}
                    </MyoxusText>
                  </SurfaceListItem>
                );
              })}
            </SurfaceList>
          )}
        </ShellPanelScroll>
      </Stack>
    </ViewContextSurface>
  );
}
