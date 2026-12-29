// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useRegionalPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import {
  historySearch,
  type HistoryMode,
} from "@myoxus/core/modules/doc-versioning/history-navigation";
import { formatRegionalDateTime } from "@myoxus/core/modules/i18n";
import { GuardService } from "@myoxus/core/modules/permissions";
import { PublicUserService } from "@myoxus/core/modules/server";
import {
  WorkbenchLink,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import {
  DocumentReviewLifecycleState,
  DocumentReviewListRole,
  type DocumentReviewFragmentFragment,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { ExternalLinkIcon, FileClockIcon } from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  Box,
  Button,
  EmptyState,
  Group,
  ListPaginationBar,
  ListViewToolbar,
  Loading,
  Modal,
  MyoxusSegmentedControl,
  MyoxusText,
  Notice,
  SearchInput,
  Stack,
  SurfaceList,
  SurfaceListItem,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { classifyDatabaseError } from "../route-state";
import { useTaskIdentity } from "../tasks/use-workspace-tasks";
import {
  DocumentReviewDecisionView,
  documentReviewStateLabel,
  documentReviewStateTone,
} from "./document-review";
import {
  fetchDocumentReviews,
  subscribeDocumentReviewsChanged,
} from "./document-review-client";
import { DocumentReviewRequestModal } from "./document-review-request-modal";

const PAGE_SIZE = 20;
const MAX_SEARCH_LENGTH = 256;

type HubStateFilter = "open" | "attention" | "completed" | "all";
type HubModalChannel = "none" | "decide" | "resubmit";

function statesForFilter(
  filter: HubStateFilter,
): DocumentReviewLifecycleState[] | undefined {
  switch (filter) {
    case "open":
      return [DocumentReviewLifecycleState.Pending];
    case "attention":
      return [
        DocumentReviewLifecycleState.ChangesRequested,
        DocumentReviewLifecycleState.Invalidated,
        DocumentReviewLifecycleState.Expired,
        DocumentReviewLifecycleState.Failed,
      ];
    case "completed":
      return [
        DocumentReviewLifecycleState.Approved,
        DocumentReviewLifecycleState.Stopped,
      ];
    case "all":
      return undefined;
  }
}

function HubMemberName({ userId }: { userId: string | null | undefined }) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const publicUsers = owner.server?.scope.getOptional(PublicUserService);
  const profile$ = useMemo(
    () => (userId ? publicUsers?.publicUser$(userId) : undefined),
    [publicUsers, userId],
  );
  const profile = useLiveData(profile$);
  useEffect(() => {
    if (userId && !profile) publicUsers?.revalidate(userId);
  }, [userId, profile, publicUsers]);

  if (!userId) return t["Unknown User"]();
  if (profile?.removed) return t["Unknown User"]();
  if (profile?.name) return profile.name;
  return t["Member"]();
}

/**
 * Lightweight live counter for reviews awaiting the current user's decision,
 * used by the `/tasks` header `ViewSwitcher` badge. Tagged by owner identity so
 * workspace/account switches never flash stale counts.
 */
export function usePendingDocumentReviewCount(enabled: boolean): number {
  const owner = useTaskIdentity();
  const accountId = owner.account?.id ?? null;
  const ownerIdentity = owner.identity ?? null;
  const serverReady = Boolean(
    enabled &&
    ownerIdentity &&
    owner.server &&
    accountId &&
    owner.availability.status === "available",
  );
  const [countState, setCountState] = useState<{
    identity: string;
    count: number;
  } | null>(null);
  const aliveRef = useRef(true);
  const sequenceRef = useRef(0);
  const invalidate = useCallback(() => {
    sequenceRef.current += 1;
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  const loadCount = useCallback(async () => {
    if (!serverReady || !owner.server || !accountId || !ownerIdentity) {
      setCountState(null);
      return;
    }
    const epoch = ++sequenceRef.current;
    try {
      const result = await fetchDocumentReviews(
        { server: owner.server, accountId, workspaceId: owner.workspace.id },
        {
          role: DocumentReviewListRole.AssignedToMe,
          states: [DocumentReviewLifecycleState.Pending],
        },
        { limit: 1, offset: 0 },
      );
      if (
        !aliveRef.current ||
        epoch !== sequenceRef.current ||
        owner.server.account$.value?.id !== accountId
      ) {
        return;
      }
      setCountState({ identity: ownerIdentity, count: result.totalCount });
    } catch {
      if (
        aliveRef.current &&
        epoch === sequenceRef.current &&
        owner.server.account$.value?.id === accountId
      ) {
        setCountState({ identity: ownerIdentity, count: 0 });
      }
    }
  }, [serverReady, owner.server, owner.workspace.id, accountId, ownerIdentity]);

  useEffect(() => {
    invalidate();
    void loadCount();
    return () => {
      invalidate();
    };
  }, [loadCount, invalidate]);

  useEffect(() => {
    if (!owner.server || !accountId) return;
    const sub = owner.server.account$.subscribe((nextAccount) => {
      if (nextAccount?.id !== accountId) {
        invalidate();
        setCountState(null);
      }
    });
    return () => sub.unsubscribe();
  }, [owner.server, accountId, invalidate]);

  useEffect(() => {
    if (!serverReady) return;
    return subscribeDocumentReviewsChanged((event) => {
      if (event.workspaceId === owner.workspace.id) {
        void loadCount();
      }
    });
  }, [serverReady, owner.workspace.id, loadCount]);

  return serverReady && countState?.identity === ownerIdentity
    ? countState.count
    : 0;
}

export interface DocumentReviewHubProps {
  onOpenTask?: (databaseId: string, rowId: string) => void;
  onRequestNewReview?: () => void;
}

/**
 * Workspace-scoped formal Document Review Hub rendered inside `/tasks?view=reviews`
 * (`DRV10-11`). Backed by server `documentReviews(filter, limit, offset)` and
 * fenced to the active server/account/workspace identity.
 */
export function DocumentReviewHub(props: DocumentReviewHubProps) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const guardService = useServiceOptional(GuardService);
  if (
    owner.availability.status !== "available" ||
    !owner.server ||
    !owner.account ||
    !owner.identity ||
    !guardService
  ) {
    return (
      <EmptyState
        icon={<FileClockIcon />}
        title={t["com.myoxus.database.server-backed-only.title"]()}
      />
    );
  }
  return <DocumentReviewHubOwner key={owner.identity} {...props} />;
}

function DocumentReviewHubOwner({
  onOpenTask,
  onRequestNewReview,
}: DocumentReviewHubProps) {
  const t = useI18n();
  const owner = useTaskIdentity();
  const regional = useRegionalPreferences();
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const canCreateDoc = useGuard("Workspace_CreateDoc", undefined, {
    revalidate: "if-missing",
  });
  const canViewAll = useGuard("Workspace_Properties_Update", undefined, {
    revalidate: "if-missing",
  });
  const accountId = owner.account?.id ?? null;
  const serverReady = Boolean(
    owner.server && accountId && owner.availability.status === "available",
  );

  const [role, setRole] = useState<DocumentReviewListRole>(
    DocumentReviewListRole.AssignedToMe,
  );
  const [stateFilter, setStateFilter] = useState<HubStateFilter>("open");
  const [searchText, setSearchText] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const [items, setItems] = useState<DocumentReviewFragmentFragment[]>([]);
  const [totalCount, setTotalCount] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [errorKind, setErrorKind] = useState<string | null>(null);
  const [clockNowMs, setClockNowMs] = useState(() => Date.now());

  const [modalChannel, setModalChannel] = useState<HubModalChannel>("none");
  const [decisionReview, setDecisionReview] =
    useState<DocumentReviewFragmentFragment | null>(null);
  const [resubmitSource, setResubmitSource] =
    useState<DocumentReviewFragmentFragment | null>(null);
  const [suppressDecisionReturnFocus, setSuppressDecisionReturnFocus] =
    useState(false);
  const [suppressResubmitReturnFocus, setSuppressResubmitReturnFocus] =
    useState(false);
  const triggerRef = useRef<HTMLElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const aliveRef = useRef(true);
  const sequenceRef = useRef(0);
  const loadingFreshRef = useRef(false);
  const loadingMoreRef = useRef(false);
  const invalidate = useCallback(() => {
    sequenceRef.current += 1;
    loadingFreshRef.current = false;
    loadingMoreRef.current = false;
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      setDebouncedSearch(searchText.trim().slice(0, MAX_SEARCH_LENGTH));
    }, 220);
    return () => window.clearTimeout(timer);
  }, [searchText]);

  const effectiveRole =
    role === DocumentReviewListRole.All && !canViewAll
      ? DocumentReviewListRole.AssignedToMe
      : role;

  const loadPage = useCallback(
    async ({ append = false, offset = 0 } = {}) => {
      if (!serverReady || !owner.server || !accountId) {
        setLoading(false);
        return;
      }
      if (append && (loadingFreshRef.current || loadingMoreRef.current)) {
        return;
      }
      const epoch = ++sequenceRef.current;
      if (append) {
        loadingMoreRef.current = true;
        setLoadingMore(true);
      } else {
        loadingFreshRef.current = true;
        loadingMoreRef.current = false;
        setLoading(true);
        setLoadingMore(false);
      }
      setErrorKind(null);
      try {
        const result = await fetchDocumentReviews(
          { server: owner.server, accountId, workspaceId: owner.workspace.id },
          {
            role: effectiveRole,
            states: statesForFilter(stateFilter),
            search: debouncedSearch || undefined,
          },
          { limit: PAGE_SIZE, offset },
        );
        if (
          !aliveRef.current ||
          epoch !== sequenceRef.current ||
          owner.server.account$.value?.id !== accountId
        ) {
          return;
        }
        setItems((previous) => {
          if (!append) return result.items;
          const seen = new Set(previous.map((item) => item.run.id));
          const fresh = result.items.filter((item) => !seen.has(item.run.id));
          return [...previous, ...fresh];
        });
        setTotalCount(result.totalCount);
        setHasMore(result.hasMore);
        setClockNowMs(Date.now());
      } catch (error) {
        if (
          !aliveRef.current ||
          epoch !== sequenceRef.current ||
          owner.server.account$.value?.id !== accountId
        ) {
          return;
        }
        const kind = classifyDatabaseError(error);
        if (!append && ["forbidden", "missing"].includes(kind)) {
          setItems([]);
          setTotalCount(0);
          setHasMore(false);
        }
        setErrorKind(kind);
      } finally {
        if (
          aliveRef.current &&
          epoch === sequenceRef.current &&
          owner.server.account$.value?.id === accountId
        ) {
          loadingFreshRef.current = false;
          loadingMoreRef.current = false;
          setLoading(false);
          setLoadingMore(false);
        }
      }
    },
    [
      serverReady,
      owner.server,
      owner.workspace.id,
      accountId,
      effectiveRole,
      stateFilter,
      debouncedSearch,
    ],
  );

  useEffect(() => {
    invalidate();
    setItems([]);
    setTotalCount(0);
    setHasMore(false);
    void loadPage({ append: false, offset: 0 });
    return () => {
      invalidate();
    };
  }, [loadPage, invalidate]);

  useEffect(() => {
    if (!owner.server || !accountId) return;
    const sub = owner.server.account$.subscribe((nextAccount) => {
      if (nextAccount?.id !== accountId) {
        invalidate();
        setItems([]);
        setTotalCount(0);
        setHasMore(false);
        setSuppressDecisionReturnFocus(true);
        setSuppressResubmitReturnFocus(true);
        setModalChannel("none");
        setDecisionReview(null);
        setResubmitSource(null);
      }
    });
    return () => sub.unsubscribe();
  }, [owner.server, accountId, invalidate]);

  useEffect(() => {
    if (!serverReady) return;
    return subscribeDocumentReviewsChanged((event) => {
      if (event.workspaceId === owner.workspace.id) {
        void loadPage({ append: false, offset: 0 });
      }
    });
  }, [serverReady, owner.workspace.id, loadPage]);

  useEffect(() => {
    if (modalChannel === "none" || !workbench) return;
    const origin = workbench.location$.value;
    const sub = workbench.location$.subscribe((location) => {
      if (
        location.pathname !== origin.pathname ||
        location.search !== origin.search
      ) {
        setSuppressDecisionReturnFocus(true);
        setSuppressResubmitReturnFocus(true);
        setModalChannel("none");
        setDecisionReview(null);
        setResubmitSource(null);
      }
    });
    return () => sub.unsubscribe();
  }, [modalChannel, workbench]);

  const restoreFocusFallback = useCallback(() => {
    if (!triggerRef.current?.isConnected) {
      requestAnimationFrame(() => searchInputRef.current?.focus());
    }
  }, []);

  const closeDecisionModal = useCallback((open: boolean) => {
    if (!open) {
      setModalChannel("none");
      setDecisionReview(null);
    }
  }, []);

  const closeResubmitModal = useCallback((open: boolean) => {
    if (!open) {
      setModalChannel("none");
      setResubmitSource(null);
    }
  }, []);

  const openDecisionModal = (
    review: DocumentReviewFragmentFragment,
    trigger: HTMLElement | null,
  ) => {
    triggerRef.current = trigger;
    setResubmitSource(null);
    setSuppressDecisionReturnFocus(false);
    setDecisionReview(review);
    setModalChannel("decide");
  };

  const openResubmitModal = (
    review: DocumentReviewFragmentFragment,
    trigger: HTMLElement | null,
  ) => {
    if (trigger) triggerRef.current = trigger;
    if (modalChannel === "decide") {
      setSuppressDecisionReturnFocus(true);
    }
    setDecisionReview(null);
    setSuppressResubmitReturnFocus(false);
    setResubmitSource(review);
    setModalChannel("resubmit");
  };

  const openDoc = (externalId: string) => {
    workbench?.open(`/${externalId}`, { at: "active" });
  };

  const openHistory = (
    externalId: string,
    selection: { snapshotId: string; versionId?: string | null },
    mode: HistoryMode,
  ) => {
    setSuppressDecisionReturnFocus(true);
    setModalChannel("none");
    setDecisionReview(null);
    const search = historySearch("", {
      selection: {
        snapshotId: selection.snapshotId,
        ...(selection.versionId ? { versionId: selection.versionId } : {}),
      },
      mode,
    });
    workbench?.open(`/${externalId}${search}`, { at: "active" });
  };

  const roleChoices = useMemo(() => {
    const base = [
      {
        value: DocumentReviewListRole.AssignedToMe,
        label: t["com.myoxus.database.review.hub.role.assigned"](),
        testId: "reviews-role-assigned",
      },
      {
        value: DocumentReviewListRole.RequestedByMe,
        label: t["com.myoxus.database.review.hub.role.requested"](),
        testId: "reviews-role-requested",
      },
    ];
    if (canViewAll) {
      base.push({
        value: DocumentReviewListRole.All,
        label: t["com.myoxus.database.filter.all"](),
        testId: "reviews-role-all",
      });
    }
    return base;
  }, [canViewAll, t]);

  const stateChoices = useMemo(
    () => [
      {
        value: "open",
        label: t["com.myoxus.database.review.hub.state.open"](),
        testId: "reviews-state-open",
      },
      {
        value: "attention",
        label: t["com.myoxus.database.review.hub.state.attention"](),
        testId: "reviews-state-attention",
      },
      {
        value: "completed",
        label: t["com.myoxus.common.status.completed"](),
        testId: "reviews-state-completed",
      },
      {
        value: "all",
        label: t["com.myoxus.database.filter.all"](),
        testId: "reviews-state-all",
      },
    ],
    [t],
  );

  const hasFilters =
    stateFilter !== "open" ||
    effectiveRole !== DocumentReviewListRole.AssignedToMe ||
    searchText.trim().length > 0;
  const searchPending =
    searchText.trim().slice(0, MAX_SEARCH_LENGTH) !== debouncedSearch;

  const resetFilters = () => {
    setRole(DocumentReviewListRole.AssignedToMe);
    setStateFilter("open");
    setSearchText("");
    setDebouncedSearch("");
  };

  return (
    <Stack gap="md" data-testid="document-review-hub">
      <ListViewToolbar
        data-testid="document-review-hub-toolbar"
        scope={
          <MyoxusSegmentedControl
            layout="inline"
            testId="reviews-role-segmented"
            aria-label={t["com.myoxus.database.review.hub.title"]()}
            value={effectiveRole}
            data={roleChoices}
            onChange={(value) => setRole(value as DocumentReviewListRole)}
          />
        }
        search={
          <SearchInput
            ref={searchInputRef}
            aria-label={t[
              "com.myoxus.database.review.hub.search-placeholder"
            ]()}
            placeholder={t[
              "com.myoxus.database.review.hub.search-placeholder"
            ]()}
            maxLength={MAX_SEARCH_LENGTH}
            value={searchText}
            onChange={(value) =>
              setSearchText(value.slice(0, MAX_SEARCH_LENGTH))
            }
            data-testid="reviews-search-input"
          />
        }
        filters={
          <MyoxusSegmentedControl
            layout="inline"
            size="xs"
            testId="reviews-state-segmented"
            aria-label={t.Status()}
            value={stateFilter}
            data={stateChoices}
            onChange={(value) => setStateFilter(value as HubStateFilter)}
          />
        }
      />

      {errorKind ? (
        <Notice
          tone="warning"
          title={
            errorKind === "forbidden"
              ? t["com.myoxus.database.review.hub.forbidden"]()
              : errorKind === "offline"
                ? t["com.myoxus.database.review.menu.offline-unavailable"]()
                : t["com.myoxus.database.review.hub.load-failed"]()
          }
        >
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => void loadPage({ append: false, offset: 0 })}
          >
            {t.Retry()}
          </Button>
        </Notice>
      ) : null}

      {loading && items.length === 0 ? (
        <Loading />
      ) : items.length === 0 ? (
        errorKind ? null : (
          <EmptyState
            icon={<FileClockIcon />}
            title={t["com.myoxus.database.review.hub.empty-title"]()}
            description={t[
              "com.myoxus.database.review.hub.empty-description"
            ]()}
            cta={
              <Group gap="xs" wrap="wrap" justify="center">
                {hasFilters ? (
                  <Button
                    type="button"
                    variant="secondary"
                    onClick={resetFilters}
                  >
                    {t["com.myoxus.database.view.clear-filters"]()}
                  </Button>
                ) : null}
                {canCreateDoc && onRequestNewReview ? (
                  <Button
                    type="button"
                    variant="primary"
                    onClick={onRequestNewReview}
                  >
                    {t["com.myoxus.database.review.request.submit"]()}
                  </Button>
                ) : null}
              </Group>
            }
          />
        )
      ) : (
        <Stack gap="sm" aria-busy={loading || undefined}>
          <MyoxusText tone="secondary" typographySlot="body-small">
            {totalCount === 1
              ? t["com.myoxus.database.review.hub.count_one"]({
                  count: totalCount,
                })
              : t["com.myoxus.database.review.hub.count_other"]({
                  count: totalCount,
                })}
          </MyoxusText>

          <SurfaceList
            label={t["com.myoxus.database.review.hub.title"]()}
            data-testid="document-review-hub-list"
          >
            {items.map((item) => {
              const docTitle = item.documentTitle?.trim() || t["Untitled"]();
              const isPending =
                item.reviewState === DocumentReviewLifecycleState.Pending;
              const canDecide = Boolean(
                isPending && (item.canApprove || item.canRequestChanges),
              );
              const canResubmit = Boolean(
                canCreateDoc &&
                item.sourceAvailable &&
                ((item.reviewState ===
                  DocumentReviewLifecycleState.ChangesRequested &&
                  item.requesterId === accountId) ||
                  item.reviewState ===
                    DocumentReviewLifecycleState.Invalidated ||
                  item.reviewState === DocumentReviewLifecycleState.Expired),
              );
              const deadlineMs = Date.parse(item.acceptedPlan.deadlineAt);
              const remainingMs = Number.isFinite(deadlineMs)
                ? deadlineMs - clockNowMs
                : null;
              const deadlineTone =
                isPending && remainingMs !== null
                  ? remainingMs <= 0
                    ? ("error" as const)
                    : remainingMs <= 24 * 60 * 60 * 1000
                      ? ("warning" as const)
                      : ("neutral" as const)
                  : ("neutral" as const);
              const formattedDeadline = formatRegionalDateTime(
                item.acceptedPlan.deadlineAt,
                {
                  ...regional,
                  timezone: item.acceptedPlan.deadlineTimeZone,
                },
              );
              return (
                <SurfaceListItem
                  key={item.run.id}
                  appearance="row"
                  layout="row"
                  alignItems="flex-start"
                  justifyContent="space-between"
                  data-testid={`document-review-hub-row-${item.run.id}`}
                >
                  <Stack gap="2xs" flex={1} miw={0}>
                    <Group gap="xs" wrap="wrap" align="center">
                      <Box miw={0} flex="0 1 auto">
                        {item.sourceAvailable ? (
                          <WorkbenchLink
                            to={`/${item.acceptedPlan.sourceExternalId}`}
                          >
                            <MyoxusText
                              component="span"
                              lineClamp={1}
                              title={docTitle}
                            >
                              {docTitle}
                            </MyoxusText>
                          </WorkbenchLink>
                        ) : (
                          <MyoxusText
                            component="span"
                            tone="secondary"
                            lineClamp={1}
                            title={docTitle}
                          >
                            {docTitle}
                          </MyoxusText>
                        )}
                      </Box>
                      <Badge
                        fixed
                        tone={documentReviewStateTone(item.reviewState)}
                      >
                        {documentReviewStateLabel(t, item.reviewState)}
                      </Badge>
                      {item.previousReviewRunId ? (
                        <Badge fixed tone="neutral">
                          {t["com.myoxus.database.review.hub.followup-round"]()}
                        </Badge>
                      ) : null}
                    </Group>
                    <Group gap="xs" wrap="wrap" align="center">
                      <MyoxusText tone="secondary" typographySlot="body-small">
                        <HubMemberName userId={item.requesterId} /> →{" "}
                        <HubMemberName userId={item.reviewerId} />
                      </MyoxusText>
                      <Badge fixed tone={deadlineTone}>
                        {isPending && remainingMs !== null && remainingMs <= 0
                          ? `${t["com.myoxus.database.review.decision.overdue"]()} · ${formattedDeadline}`
                          : formattedDeadline}
                      </Badge>
                    </Group>
                    {item.reason || item.note ? (
                      <MyoxusText
                        tone="secondary"
                        typographySlot="body-small"
                        lineClamp={1}
                      >
                        {item.reason || item.note}
                      </MyoxusText>
                    ) : null}
                  </Stack>

                  <Group gap="xs" wrap="wrap" align="center" justify="flex-end">
                    {canDecide ? (
                      <Button
                        type="button"
                        variant="primary"
                        size="xs"
                        data-testid={`review-hub-decide-${item.run.id}`}
                        onClick={(event) =>
                          openDecisionModal(item, event.currentTarget)
                        }
                      >
                        {t["com.myoxus.database.review.banner.decide"]()}
                      </Button>
                    ) : canResubmit ? (
                      <>
                        <Button
                          type="button"
                          variant="primary"
                          size="xs"
                          data-testid={`review-hub-resubmit-${item.run.id}`}
                          onClick={(event) =>
                            openResubmitModal(item, event.currentTarget)
                          }
                        >
                          {item.reviewState ===
                          DocumentReviewLifecycleState.ChangesRequested
                            ? t[
                                "com.myoxus.database.review.decision.resubmit"
                              ]()
                            : t[
                                "com.myoxus.database.review.decision.restart-review"
                              ]()}
                        </Button>
                        <Button
                          type="button"
                          variant="secondary"
                          size="xs"
                          onClick={(event) =>
                            openDecisionModal(item, event.currentTarget)
                          }
                        >
                          {t[
                            "com.myoxus.database.create.assistant.step.details"
                          ]()}
                        </Button>
                      </>
                    ) : (
                      <Button
                        type="button"
                        variant="secondary"
                        size="xs"
                        data-testid={`review-hub-details-${item.run.id}`}
                        onClick={(event) =>
                          openDecisionModal(item, event.currentTarget)
                        }
                      >
                        {t[
                          "com.myoxus.database.create.assistant.step.details"
                        ]()}
                      </Button>
                    )}
                    {item.sourceAvailable ? (
                      <Button
                        type="button"
                        variant="plain"
                        size="xs"
                        prefix={<ExternalLinkIcon />}
                        onClick={() =>
                          openDoc(item.acceptedPlan.sourceExternalId)
                        }
                      >
                        {t["com.myoxus.database.document_link.open"]()}
                      </Button>
                    ) : null}
                  </Group>
                </SurfaceListItem>
              );
            })}
          </SurfaceList>

          {hasMore && !loading && !searchPending && !errorKind ? (
            <ListPaginationBar
              mode="loadMore"
              hasMore={hasMore}
              loading={loadingMore}
              loadMoreLabel={
                loadingMore
                  ? t.Loading()
                  : t["com.myoxus.database.review.hub.load-more"]()
              }
              onLoadMore={() =>
                void loadPage({ append: true, offset: items.length })
              }
            />
          ) : null}
        </Stack>
      )}

      <Modal
        open={modalChannel === "decide" && Boolean(decisionReview)}
        onOpenChange={closeDecisionModal}
        onExitTransitionEnd={() => {
          if (!suppressDecisionReturnFocus && modalChannel === "none") {
            restoreFocusFallback();
          }
        }}
        title={
          decisionReview?.documentTitle?.trim() ||
          t["com.myoxus.database.review.details"]()
        }
        width="lg"
        scrollable
        returnFocus={!suppressDecisionReturnFocus}
        returnFocusRef={!suppressDecisionReturnFocus ? triggerRef : undefined}
        contentOptions={{ "data-testid": "review-hub-decision-modal" }}
      >
        {modalChannel === "decide" && decisionReview ? (
          <DocumentReviewDecisionView
            runId={decisionReview.run.id}
            initialReview={decisionReview}
            variant="plain"
            onChanged={async () => {
              // DocumentReviewDecisionView already emits notifyDocumentReviewsChanged,
              // which triggers our subscription reload without duplicating requests.
            }}
            onOpenDoc={(targetDocId) => {
              setSuppressDecisionReturnFocus(true);
              setModalChannel("none");
              setDecisionReview(null);
              openDoc(targetDocId);
            }}
            onOpenTask={
              onOpenTask
                ? (databaseId, rowId) => {
                    setSuppressDecisionReturnFocus(true);
                    setModalChannel("none");
                    setDecisionReview(null);
                    onOpenTask(databaseId, rowId);
                  }
                : undefined
            }
            onOpenHistory={(selection, mode) =>
              openHistory(
                decisionReview.acceptedPlan.sourceExternalId,
                selection,
                mode,
              )
            }
            onRequestResubmit={(source) => openResubmitModal(source, null)}
          />
        ) : null}
      </Modal>

      <DocumentReviewRequestModal
        open={modalChannel === "resubmit" && Boolean(resubmitSource)}
        onOpenChange={closeResubmitModal}
        onExitTransitionEnd={() => {
          if (!suppressResubmitReturnFocus && modalChannel === "none") {
            restoreFocusFallback();
          }
        }}
        initialDocument={
          resubmitSource
            ? {
                id: resubmitSource.acceptedPlan.sourceDocumentId,
                externalId: resubmitSource.acceptedPlan.sourceExternalId,
                title: resubmitSource.documentTitle?.trim() || t["Untitled"](),
              }
            : null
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
        returnFocus={!suppressResubmitReturnFocus}
        returnFocusRef={!suppressResubmitReturnFocus ? triggerRef : undefined}
      />
    </Stack>
  );
}
