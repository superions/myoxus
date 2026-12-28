// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useEnableServer } from "@myoxus/core/components/hooks/myoxus/use-enable-server";
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { useHistoryNavigation } from "@myoxus/core/modules/doc-versioning/history-navigation";
import { PublicUserService } from "@myoxus/core/modules/server";
import { ShareMenuContent } from "@myoxus/core/modules/share-menu";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  DocumentReviewLifecycleState,
  documentReviewQuery,
  type DocumentReviewFragmentFragment,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  AlertTriangleIcon,
  CloseIcon,
  ExternalLinkIcon,
  FileClockIcon,
  HistoryIcon,
  RefreshCwIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { cssVar } from "@myoxus/theme";
import {
  Box,
  Button,
  Divider,
  Group,
  IconButton,
  Modal,
  MyoxusText,
  Stack,
} from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { DocumentReviewDecisionView } from "../database/assistance/document-review";
import {
  fetchDocumentReviewsForDocument,
  subscribeDocumentReviewsChanged,
} from "../database/assistance/document-review-client";
import {
  DocumentReviewRequestModal,
  formatRelativeDeadline,
} from "../database/assistance/document-review-request-modal";
import { formatDateTime } from "../database/model";
import { classifyDatabaseError } from "../database/route-state";
import { useTaskFreshness } from "../database/tasks/use-task-freshness";
import { useTaskIdentity } from "../database/tasks/use-workspace-tasks";

type BannerModalChannel = "none" | "decide" | "resubmit" | "share";

// Per-session dismissed terminal banners keyed by actor+workspace+doc+run+state.
const dismissedBannerKeys = new Set<string>();

function useMemberDisplayName(
  userId: string | null | undefined,
  server: ReturnType<typeof useTaskIdentity>["server"],
) {
  const t = useI18n();
  const fallbackService = useServiceOptional(PublicUserService);
  const publicUsers =
    server?.scope?.get(PublicUserService) ?? fallbackService ?? null;
  const profile$ = useMemo(
    () => (publicUsers && userId ? publicUsers.publicUser$(userId) : undefined),
    [publicUsers, userId],
  );
  const profile = useLiveData(profile$);
  useEffect(() => {
    if (userId) publicUsers?.revalidate(userId);
  }, [publicUsers, userId]);
  if (profile && "removed" in profile && profile.removed) {
    return t["Unknown User"]();
  }
  if (profile && "name" in profile && profile.name) {
    return profile.name;
  }
  return t["Member"]();
}

/**
 * Compact document-level review banner (`DRV10-09`) mounted in normal flow
 * inside `DetailPageMainFrame` alongside `TopTip`. Renders nothing (zero layout
 * shift) when no active or actionable review state exists.
 */
export function DocumentReviewBanner({
  docId,
  docTitle,
  page,
  isInTrash,
}: {
  docId: string;
  docTitle: string;
  page: Store;
  isInTrash: boolean;
}) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const workspace = useService(WorkspaceService).workspace;
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const historyNav = useHistoryNavigation();
  const migrateWorkspace = useEnableServer();
  const regional = useRegionalPreferences();
  const online = useSystemOnline();

  const canCreate = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });
  const canEditDoc = useGuard("Doc_Update", docId, {
    revalidate: "if-missing",
  });
  const accountId = owner.account?.id ?? null;
  const ownerIdentity = owner.identity;
  const enabled = Boolean(
    workspace.flavour !== "local" &&
    !isInTrash &&
    online &&
    owner.server &&
    accountId &&
    ownerIdentity &&
    owner.availability.status === "available",
  );

  const [reviewState, setReviewState] = useState<{
    ownerIdentity: string;
    docId: string;
    review: DocumentReviewFragmentFragment | null;
  } | null>(null);
  const [decisionReview, setDecisionReview] =
    useState<DocumentReviewFragmentFragment | null>(null);
  const [resubmitSource, setResubmitSource] =
    useState<DocumentReviewFragmentFragment | null>(null);
  const [previousSnapshotId, setPreviousSnapshotId] = useState<string | null>(
    null,
  );
  const [clockNowMs, setClockNowMs] = useState<number>(() => Date.now());
  const [dismissVersion, setDismissVersion] = useState(0);
  const [modalChannel, setModalChannel] = useState<BannerModalChannel>("none");

  const triggerRef = useRef<HTMLButtonElement>(null);
  const sequenceRef = useRef(0);
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  // Synchronously fence stored review to the active actor/workspace/doc to prevent 1-frame cross-account leaks.
  const review =
    ownerIdentity &&
    reviewState?.ownerIdentity === ownerIdentity &&
    reviewState.docId === docId
      ? reviewState.review
      : null;

  const loadReview = useCallback(async () => {
    const server = owner.server;
    if (!enabled || !server || !accountId || !ownerIdentity) {
      return;
    }
    const epoch = ++sequenceRef.current;
    try {
      const connection = await fetchDocumentReviewsForDocument(
        {
          server,
          accountId,
          workspaceId: owner.workspace.id,
        },
        docId,
        { limit: 1 },
      );
      if (
        !aliveRef.current ||
        epoch !== sequenceRef.current ||
        server.account$.value?.id !== accountId
      ) {
        return;
      }
      // Prefer activeReview strictly while still Pending; otherwise use the newest run in items[0].
      const primary =
        connection.activeReview?.reviewState ===
        DocumentReviewLifecycleState.Pending
          ? connection.activeReview
          : (connection.items[0] ?? connection.activeReview ?? null);
      setReviewState({ ownerIdentity, docId, review: primary });
      setDecisionReview((currentDecision) => {
        if (!currentDecision) return null;
        if (primary && primary.run.id === currentDecision.run.id) {
          return primary;
        }
        return currentDecision;
      });
      setClockNowMs(Date.now());
    } catch (error) {
      if (!aliveRef.current || epoch !== sequenceRef.current) return;
      const denied = ["forbidden", "missing"].includes(
        classifyDatabaseError(error),
      );
      setReviewState((previous) => {
        if (
          !denied &&
          previous &&
          previous.ownerIdentity === ownerIdentity &&
          previous.docId === docId
        ) {
          return previous;
        }
        return { ownerIdentity, docId, review: null };
      });
    }
  }, [
    enabled,
    owner.server,
    accountId,
    ownerIdentity,
    owner.workspace.id,
    docId,
  ]);

  const invalidateLoads = useCallback(() => {
    sequenceRef.current += 1;
  }, []);

  useEffect(() => {
    invalidateLoads();
    setReviewState(null);
    setDecisionReview(null);
    setResubmitSource(null);
    setModalChannel("none");
    if (enabled) void loadReview();
    return () => {
      invalidateLoads();
    };
  }, [enabled, docId, ownerIdentity, loadReview, invalidateLoads]);

  useEffect(() => {
    if (!enabled) return;
    return subscribeDocumentReviewsChanged((event) => {
      if (
        event.workspaceId === owner.workspace.id &&
        (!event.docExternalId || event.docExternalId === docId)
      ) {
        void loadReview();
      }
    });
  }, [enabled, owner.workspace.id, docId, loadReview]);

  const taskFreshnessEnabled = Boolean(
    enabled && review && owner.server?.config$,
  );
  const reviewDestinationDatabaseId =
    review?.acceptedPlan.destinationDatabaseId ?? null;
  useTaskFreshness(
    owner,
    loadReview,
    (message) =>
      message.workspaceId === owner.workspace.id &&
      (!reviewDestinationDatabaseId ||
        message.databaseId === reviewDestinationDatabaseId),
    taskFreshnessEnabled,
  );

  // Revalidate on tab focus when useTaskFreshness is inactive (e.g. unreviewed docs discovering new runs).
  useEffect(() => {
    if (!enabled || taskFreshnessEnabled) return;
    const onVisible = () => {
      if (document.visibilityState === "visible") void loadReview();
    };
    window.addEventListener("focus", onVisible);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.removeEventListener("focus", onVisible);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [enabled, taskFreshnessEnabled, loadReview]);

  // Debounced refresh after local doc edits while a Pending review is active so SOURCE_CHANGED surfaces promptly.
  const isPending =
    review?.reviewState === DocumentReviewLifecycleState.Pending;
  useEffect(() => {
    if (!enabled || !isPending) return;
    let editTimer: ReturnType<typeof setTimeout> | undefined;
    const onDocUpdate = () => {
      if (editTimer) clearTimeout(editTimer);
      editTimer = setTimeout(() => {
        void loadReview();
      }, 2000);
    };
    page.spaceDoc?.on("update", onDocUpdate);
    return () => {
      if (editTimer) clearTimeout(editTimer);
      page.spaceDoc?.off("update", onDocUpdate);
    };
  }, [enabled, isPending, page, loadReview]);

  // Lazily resolve previous round snapshot for assigned reviewers on round >= 2.
  const prevRunId =
    isPending && review?.reviewerId === accountId
      ? (review.previousReviewRunId ?? null)
      : null;
  useEffect(() => {
    setPreviousSnapshotId(null);
    const server = owner.server;
    if (!prevRunId || !server || !accountId) return;
    let active = true;
    void server
      .gql({
        query: documentReviewQuery,
        variables: { workspaceId: owner.workspace.id, runId: prevRunId },
      })
      .then((res) => {
        if (
          !active ||
          server.account$.value?.id !== accountId ||
          res.currentUser?.id !== accountId ||
          res.workspace?.id !== owner.workspace.id
        ) {
          return;
        }
        setPreviousSnapshotId(
          res.workspace.documentReview?.reviewSnapshotId ?? null,
        );
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [prevRunId, owner.server, accountId, owner.workspace.id]);

  const requesterName = useMemberDisplayName(review?.requesterId, owner.server);
  const reviewerName = useMemberDisplayName(review?.reviewerId, owner.server);

  const bannerKind = useMemo(() => {
    if (!enabled || !review || !accountId) return null;
    if (review.reviewState === DocumentReviewLifecycleState.Pending) {
      return review.reviewerId === accountId
        ? ("reviewer-pending" as const)
        : ("author-pending" as const);
    }
    if (
      review.reviewState === DocumentReviewLifecycleState.Invalidated &&
      review.reasonCode === "DOCUMENT_REVIEW_SOURCE_CHANGED"
    ) {
      return "source-changed" as const;
    }
    if (
      review.reviewState === DocumentReviewLifecycleState.ChangesRequested &&
      (review.requesterId === accountId || Boolean(canEditDoc))
    ) {
      return "changes-requested" as const;
    }
    if (review.reviewState === DocumentReviewLifecycleState.Expired) {
      return "expired" as const;
    }
    return null;
  }, [enabled, review, accountId, canEditDoc]);

  const dismissKey =
    ownerIdentity && review
      ? `${ownerIdentity}:${docId}:${review.run.id}:${review.reviewState}`
      : null;
  const isDismissible =
    bannerKind === "source-changed" ||
    bannerKind === "changes-requested" ||
    bannerKind === "expired";
  const dismissed = Boolean(
    isDismissible && dismissKey && dismissedBannerKeys.has(dismissKey),
  );
  void dismissVersion;

  const showBanner = Boolean(bannerKind && review && !dismissed);
  if (!showBanner && modalChannel === "none") return null;

  const canRequestAgain = Boolean(
    review?.sourceAvailable && canCreate === true,
  );
  const deadlineFormatted = review
    ? formatDateTime(review.acceptedPlan.deadlineAt, t.language, {
        ...regional,
        timezone: review.acceptedPlan.deadlineTimeZone,
      })
    : "";
  const relativeDeadline = review
    ? formatRelativeDeadline(
        review.acceptedPlan.deadlineAt,
        t.language,
        clockNowMs,
      )
    : null;
  const combinedDeadline = relativeDeadline
    ? `${relativeDeadline} (${deadlineFormatted})`
    : deadlineFormatted;

  const isCalmAccent = bannerKind === "reviewer-pending";
  const openDecide = (target: DocumentReviewFragmentFragment) => {
    setDecisionReview(target);
    setModalChannel("decide");
  };
  const openResubmit = (source: DocumentReviewFragmentFragment) => {
    setResubmitSource(source);
    setModalChannel("resubmit");
  };
  const closeModals = (stillOpen: boolean) => {
    if (!stillOpen) {
      setModalChannel("none");
      setDecisionReview(null);
    }
  };
  const modalReturnFocus = modalChannel === "none";
  const activeDecisionReview = decisionReview ?? review;

  return (
    <>
      {showBanner && review && bannerKind ? (
        <>
          <Box
            role="status"
            w="100%"
            data-testid="document-review-banner"
            data-banner-kind={bannerKind}
            style={{
              background: isCalmAccent
                ? cssVar("backgroundProcessingColor")
                : cssVar("backgroundWarningColor"),
              color: cssVar("textPrimaryColor"),
              padding: "var(--mantine-spacing-xs) var(--mantine-spacing-md)",
            }}
          >
            <Group justify="space-between" align="center" gap="sm" wrap="wrap">
              <Group
                gap="xs"
                align="flex-start"
                wrap="nowrap"
                flex="1 1 auto"
                miw={0}
              >
                {isCalmAccent ? (
                  <FileClockIcon
                    aria-hidden
                    style={{ flex: "0 0 auto", marginTop: "0.15em" }}
                  />
                ) : (
                  <AlertTriangleIcon
                    aria-hidden
                    style={{ flex: "0 0 auto", marginTop: "0.15em" }}
                  />
                )}
                <Stack gap="2xs" flex="1 1 auto" miw={0}>
                  <MyoxusText
                    typographySlot="body-small"
                    tone="primary"
                    style={{ color: "inherit" }}
                  >
                    {bannerKind === "reviewer-pending"
                      ? t["com.myoxus.database.review.banner.reviewer-pending"](
                          {
                            requester: requesterName,
                            deadline: combinedDeadline,
                          },
                        )
                      : bannerKind === "author-pending"
                        ? t["com.myoxus.database.review.banner.author-pending"](
                            {
                              reviewer: reviewerName,
                              deadline: deadlineFormatted,
                            },
                          )
                        : bannerKind === "source-changed"
                          ? t[
                              "com.myoxus.database.review.banner.source-changed"
                            ]()
                          : bannerKind === "changes-requested"
                            ? t[
                                "com.myoxus.database.review.banner.changes-requested"
                              ]({ reviewer: reviewerName })
                            : t["com.myoxus.database.review.banner.expired"]()}
                  </MyoxusText>
                  {bannerKind === "reviewer-pending" && review.note ? (
                    <MyoxusText
                      typographySlot="caption"
                      tone="secondary"
                      lineClamp={1}
                      title={review.note}
                    >
                      {review.note}
                    </MyoxusText>
                  ) : null}
                  {bannerKind === "changes-requested" && review.reason ? (
                    <MyoxusText
                      typographySlot="caption"
                      tone="secondary"
                      lineClamp={1}
                      title={review.reason}
                    >
                      {review.reason}
                    </MyoxusText>
                  ) : null}
                </Stack>
              </Group>

              <Group
                gap="xs"
                wrap="wrap"
                align="center"
                style={{ flex: "0 0 auto" }}
              >
                {bannerKind === "reviewer-pending" ? (
                  <>
                    {previousSnapshotId ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        prefix={<HistoryIcon />}
                        data-testid="document-review-banner-diff-previous"
                        onClick={(event) =>
                          historyNav.open(
                            { snapshotId: previousSnapshotId },
                            event.currentTarget,
                            "changes",
                          )
                        }
                      >
                        {t[
                          "com.myoxus.database.review.decision.diff-since-previous"
                        ]()}
                      </Button>
                    ) : null}
                    <Button
                      ref={triggerRef}
                      type="button"
                      variant="primary"
                      size="sm"
                      data-testid="document-review-banner-decide"
                      onClick={() => openDecide(review)}
                    >
                      {t["com.myoxus.database.review.banner.decide"]()}
                    </Button>
                  </>
                ) : null}

                {bannerKind === "author-pending" ? (
                  <Button
                    ref={triggerRef}
                    type="button"
                    variant="secondary"
                    size="sm"
                    data-testid="document-review-banner-details"
                    onClick={() => openDecide(review)}
                  >
                    {t["com.myoxus.database.create.assistant.step.details"]()}
                  </Button>
                ) : null}

                {bannerKind === "source-changed" ? (
                  <>
                    {review.reviewSnapshotId ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        prefix={<HistoryIcon />}
                        data-testid="document-review-banner-view-changes"
                        onClick={(event) =>
                          historyNav.open(
                            { snapshotId: review.reviewSnapshotId! },
                            event.currentTarget,
                            "changes",
                          )
                        }
                      >
                        {t[
                          "com.myoxus.database.review.decision.view-changes"
                        ]()}
                      </Button>
                    ) : null}
                    {canRequestAgain ? (
                      <Button
                        ref={triggerRef}
                        type="button"
                        variant="primary"
                        size="sm"
                        prefix={<RefreshCwIcon />}
                        data-testid="document-review-banner-restart"
                        onClick={() => openResubmit(review)}
                      >
                        {t[
                          "com.myoxus.database.review.decision.restart-review"
                        ]()}
                      </Button>
                    ) : null}
                  </>
                ) : null}

                {bannerKind === "changes-requested" ? (
                  <>
                    {review.followUpTaskAvailable && review.followUpTaskId ? (
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        prefix={<ExternalLinkIcon />}
                        data-testid="document-review-banner-open-task"
                        onClick={() =>
                          workbench?.open(
                            `/tasks?${new URLSearchParams({
                              databaseId:
                                review.acceptedPlan.destinationDatabaseId,
                              rowId: review.followUpTaskId,
                            })}`,
                            { at: "tail" },
                          )
                        }
                      >
                        {t["com.myoxus.database.tasks.open-task"]()}
                      </Button>
                    ) : null}
                    {canRequestAgain ? (
                      <Button
                        ref={triggerRef}
                        type="button"
                        variant="primary"
                        size="sm"
                        prefix={<RefreshCwIcon />}
                        data-testid="document-review-banner-resubmit"
                        onClick={() => openResubmit(review)}
                      >
                        {t["com.myoxus.database.review.decision.resubmit"]()}
                      </Button>
                    ) : null}
                  </>
                ) : null}

                {bannerKind === "expired" && canRequestAgain ? (
                  <Button
                    ref={triggerRef}
                    type="button"
                    variant="primary"
                    size="sm"
                    prefix={<RefreshCwIcon />}
                    data-testid="document-review-banner-request-again"
                    onClick={() => openResubmit(review)}
                  >
                    {t["com.myoxus.database.review.banner.request-again"]()}
                  </Button>
                ) : null}

                {isDismissible && dismissKey ? (
                  <IconButton
                    variant="plain"
                    size="default"
                    aria-label={t["com.myoxus.peek-view-controls.close"]()}
                    data-testid="document-review-banner-dismiss"
                    onClick={() => {
                      dismissedBannerKeys.add(dismissKey);
                      setDismissVersion((v) => v + 1);
                    }}
                  >
                    <CloseIcon />
                  </IconButton>
                ) : null}
              </Group>
            </Group>
          </Box>
          <Divider />
        </>
      ) : null}

      <Modal
        open={modalChannel === "decide" && Boolean(activeDecisionReview)}
        onOpenChange={closeModals}
        title={t["com.myoxus.database.review.details"]()}
        width="lg"
        scrollable
        returnFocus={modalReturnFocus}
        returnFocusRef={modalReturnFocus ? triggerRef : undefined}
        contentOptions={{
          "data-testid": "document-review-banner-decision-modal",
        }}
      >
        {modalChannel === "decide" && activeDecisionReview ? (
          <DocumentReviewDecisionView
            runId={activeDecisionReview.run.id}
            initialReview={activeDecisionReview}
            variant="plain"
            showSource={false}
            onChanged={async () => {
              await loadReview();
            }}
            onOpenHistory={(selection, mode) => {
              setModalChannel("none");
              setDecisionReview(null);
              historyNav.open(
                {
                  snapshotId: selection.snapshotId,
                  ...(selection.versionId
                    ? { versionId: selection.versionId }
                    : {}),
                },
                triggerRef.current,
                mode,
              );
            }}
            onRequestResubmit={(source) => openResubmit(source)}
            onOpenShare={() => setModalChannel("share")}
          />
        ) : null}
      </Modal>

      <DocumentReviewRequestModal
        open={modalChannel === "resubmit" && Boolean(resubmitSource)}
        onOpenChange={closeModals}
        initialDocument={
          resubmitSource
            ? {
                id: resubmitSource.acceptedPlan.sourceDocumentId,
                externalId: docId,
                title: resubmitSource.documentTitle?.trim() || docTitle,
              }
            : { externalId: docId, title: docTitle }
        }
        lockDocument
        initialReviewerId={resubmitSource?.reviewerId ?? null}
        initialDestinationDatabaseId={
          resubmitSource?.acceptedPlan.destinationDatabaseId ?? null
        }
        initialNote={resubmitSource?.note ?? null}
        initialAutoTransitionStatus={resubmitSource?.autoTransitionStatus}
        initialAutoVersionOnApproval={resubmitSource?.autoVersionOnApproval}
        initialCreateHandoverTask={resubmitSource?.createHandoverTask}
        previousReviewRunId={resubmitSource?.run.id ?? null}
        onOpenShare={() => setModalChannel("share")}
        returnFocus={modalReturnFocus}
        returnFocusRef={modalReturnFocus ? triggerRef : undefined}
      />

      <Modal
        open={modalChannel === "share"}
        onOpenChange={closeModals}
        title={t["com.myoxus.share-menu.shareButton"]()}
        width="lg"
        returnFocus={modalReturnFocus}
        returnFocusRef={modalReturnFocus ? triggerRef : undefined}
        contentOptions={{
          "data-testid": "document-review-banner-share-dialog",
        }}
      >
        {modalChannel === "share" ? (
          <ShareMenuContent
            currentPage={page}
            onEnableServer={() =>
              migrateWorkspace(workspace, { openPageId: page.id })
            }
            workspaceMetadata={workspace.meta}
          />
        ) : null}
      </Modal>
    </>
  );
}
