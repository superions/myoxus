// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useRegionalFormatters } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useNavigateHelper } from "@myoxus/core/components/hooks/use-navigate-helper";
import {
  type Notification,
  type NotificationFeed,
  NotificationService,
} from "@myoxus/core/modules/notification";
import { WorkspaceListService } from "@myoxus/core/modules/workspace";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import {
  CheckIcon,
  MoreHorizontalIcon,
  NotificationIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { track } from "@myoxus/track";
import {
  Badge,
  Box,
  Button,
  Card,
  Center,
  Divider,
  EmptyState,
  Group,
  IconButton,
  ListPaginationBar,
  Menu,
  MenuItem,
  MyoxusText,
  MyoxusTitle,
  NotificationPanelEmpty,
  NotificationPanelFooter,
  NotificationPanelHeader,
  NotificationPanelHeaderTitle,
  NotificationPanelItemSkeleton,
  NotificationPanelLoadMoreIndicator,
  NotificationPanelRoot,
  NotificationPanelScrollRoot,
  NotificationPanelViewport,
  NotificationUnreadDot,
  notify,
  observeIntersection,
  Skeleton,
  Stack,
  SurfaceList,
  SurfaceListAction,
  SurfaceListItem,
} from "@myoxus/ui-facade";
import {
  Fragment,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  extractNotificationWorkspaceId,
  type NotificationRenderContext,
  resolveNotificationDescriptor,
} from "./notification-renderers";

export interface NotificationEmptyStateOverrides {
  emptyTitle?: ReactNode;
  emptyDescription?: ReactNode;
  emptyIcon?: ReactNode;
}

export interface NotificationListProps extends NotificationEmptyStateOverrides {
  feed?: NotificationFeed;
  mode?: "embedded" | "preview" | "route";
  grouped?: boolean;
  limit?: number;
  searchQuery?: string;
  onClearSearch?: () => void;
  showHeader?: boolean;
  showWorkspaceContext?: boolean;
  onOpenInbox?: () => void;
}

function collectSearchableStrings(
  value: unknown,
  out: string[],
  depth = 0,
): void {
  if (depth > 3 || value == null) return;
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (trimmed) out.push(trimmed);
    return;
  }
  if (Array.isArray(value)) {
    for (const item of value) {
      collectSearchableStrings(item, out, depth + 1);
    }
    return;
  }
  if (typeof value === "object") {
    for (const [key, entry] of Object.entries(value)) {
      if (key === "id" || key.endsWith("Id") || key.endsWith("Url")) continue;
      collectSearchableStrings(entry, out, depth + 1);
    }
  }
}

function matchesNotificationQuery(
  item: Notification,
  needle: string,
  workspaceLabel?: string,
): boolean {
  const parts: string[] = [];
  if (workspaceLabel) parts.push(workspaceLabel);
  collectSearchableStrings(item.body, parts);
  return parts.join(" ").toLocaleLowerCase().includes(needle);
}

interface DayBucket {
  key: string;
  label: string;
  items: Notification[];
}

function formatDayKey(value: Date, locale: string, timeZone: string): string {
  return new Intl.DateTimeFormat(locale, {
    day: "2-digit",
    month: "2-digit",
    timeZone,
    year: "numeric",
  }).format(value);
}

function groupNotificationsByDay(
  items: readonly Notification[],
  locale: string,
  timeZone: string,
  todayLabel: string,
  yesterdayLabel: string,
  formatDate: (value: string) => string,
): DayBucket[] {
  const now = new Date();
  const yesterday = new Date(now.getTime() - 24 * 60 * 60 * 1000);
  const todayKey = formatDayKey(now, locale, timeZone);
  const yesterdayKey = formatDayKey(yesterday, locale, timeZone);

  const buckets: DayBucket[] = [];
  const byKey = new Map<string, DayBucket>();

  for (const item of items) {
    const parsed = new Date(item.createdAt);
    const key = Number.isNaN(parsed.getTime())
      ? "unknown"
      : formatDayKey(parsed, locale, timeZone);
    let bucket = byKey.get(key);
    if (!bucket) {
      const label =
        key === todayKey
          ? todayLabel
          : key === yesterdayKey
            ? yesterdayLabel
            : formatDate(item.createdAt);
      bucket = { items: [], key, label };
      byKey.set(key, bucket);
      buckets.push(bucket);
    }
    bucket.items.push(item);
  }
  return buckets;
}

function NotificationRowSkeleton() {
  return (
    <SurfaceListItem appearance="row" layout="row">
      <Skeleton height="2rem" variant="circular" width="2rem" />
      <Stack flex={1} gap="xs" miw={0}>
        <Skeleton height="0.875rem" variant="text" width="85%" />
        <Skeleton height="0.75rem" variant="text" width="40%" />
      </Stack>
    </SurfaceListItem>
  );
}

function NotificationRow({
  ctx,
  notification,
  workspaceLabel,
}: {
  notification: Notification;
  ctx: NotificationRenderContext;
  workspaceLabel?: string;
}) {
  const descriptor = resolveNotificationDescriptor(notification, ctx);
  const [busy, setBusy] = useState(false);
  const [inlineError, setInlineError] = useState<string | null>(null);

  const handleActivate = useCallback(async () => {
    if (!descriptor.onActivate || busy) return;
    setBusy(true);
    setInlineError(null);
    try {
      const err = await descriptor.onActivate();
      if (err) setInlineError(err);
    } finally {
      setBusy(false);
    }
  }, [busy, descriptor]);

  const handleDismiss = useCallback(
    (event: React.MouseEvent) => {
      event.stopPropagation();
      track.$.sidebar.notifications.clickNotification({
        item: "dismiss",
        type: notification.type,
      });
      void ctx.markRead(notification.id);
    },
    [ctx, notification.id, notification.type],
  );

  const isUnread = !notification.read;

  const metaLine = (
    <Group align="center" gap="xs" wrap="wrap">
      {isUnread ? <NotificationUnreadDot /> : null}
      <MyoxusText tone="secondary" typographySlot="caption">
        {descriptor.timestamp}
      </MyoxusText>
      {workspaceLabel ? <Badge>{workspaceLabel}</Badge> : null}
    </Group>
  );

  const bodyStack = (
    <Stack flex={1} gap="2xs" miw={0}>
      <MyoxusText typographySlot="body">{descriptor.message}</MyoxusText>
      {metaLine}
      {inlineError ? (
        <MyoxusText tone="danger" typographySlot="caption">
          {inlineError}
        </MyoxusText>
      ) : null}
    </Stack>
  );

  return (
    <SurfaceListItem
      alignItems="flex-start"
      appearance="row"
      data-myoxus-ui-role="notification-item"
      data-notification-id={notification.id}
      data-notification-read={notification.read ? "true" : "false"}
      interactive={Boolean(descriptor.onActivate)}
      layout="row"
      muted={notification.read}
    >
      {descriptor.onActivate ? (
        <SurfaceListAction
          alignItems="flex-start"
          aria-label={descriptor.actionAriaLabel}
          disabled={busy}
          onClick={() => void handleActivate()}
        >
          {descriptor.leading}
          {bodyStack}
        </SurfaceListAction>
      ) : (
        <Group align="flex-start" flex={1} gap="sm" miw={0} wrap="nowrap">
          {descriptor.leading}
          <Stack flex={1} gap="xs" miw={0}>
            {bodyStack}
            {descriptor.controls}
          </Stack>
        </Group>
      )}
      {isUnread ? (
        <IconButton
          aria-label={ctx.i18n["com.myoxus.notification.mark-read"]()}
          data-myoxus-ui-role="button:notification-mark-read"
          icon={<CheckIcon />}
          onClick={handleDismiss}
          variant="plain"
        />
      ) : null}
    </SurfaceListItem>
  );
}

/**
 * Unified declarative notification feed used across the sidebar popover
 * (`preview`), `/inbox` route (`route`), and home dashboard (`embedded`).
 */
export function NotificationList({
  emptyDescription,
  emptyIcon,
  emptyTitle,
  feed,
  grouped = false,
  limit,
  mode = "preview",
  onClearSearch,
  onOpenInbox,
  searchQuery = "",
  showHeader = true,
  showWorkspaceContext = false,
}: NotificationListProps) {
  const i18n = useI18n();
  const formatters = useRegionalFormatters();
  const navigate = useNavigateHelper();
  const notificationService = useService(NotificationService);
  const workspaceListService = useService(WorkspaceListService);
  const workspaces = useLiveData(workspaceListService.list.workspaces$);

  const ownedFeed = useMemo(
    () => feed ?? notificationService.createFeed({ includeRead: false }),
    [feed, notificationService],
  );

  useLayoutEffect(() => {
    const release = ownedFeed.retain();
    void ownedFeed.initialize();
    return release;
  }, [ownedFeed]);

  const notifications = useLiveData(ownedFeed.notifications$);
  const isLoading = useLiveData(ownedFeed.isLoading$);
  const error = useLiveData(ownedFeed.error$);
  const hasMore = useLiveData(ownedFeed.hasMore$);
  const normalizedSearch = searchQuery.trim().toLocaleLowerCase();
  const hasActiveSearch = normalizedSearch.length > 0;

  const workspaceNamesById = useMemo(
    () => new Map(workspaces.map((ws) => [ws.id, ws.name])),
    [workspaces],
  );

  const resolveWorkspaceLabel = useCallback(
    (item: Notification): string | undefined => {
      if (!showWorkspaceContext) return undefined;
      const body = item.body as Record<string, unknown> | null;
      const embeddedName =
        body &&
        typeof body.workspace === "object" &&
        body.workspace !== null &&
        typeof (body.workspace as Record<string, unknown>).name === "string"
          ? ((body.workspace as Record<string, unknown>).name as string)
          : undefined;
      const wsId = extractNotificationWorkspaceId(item);
      if (!wsId) return embeddedName;
      return (
        embeddedName ??
        workspaceNamesById.get(wsId) ??
        i18n["com.myoxus.inactive-workspace"]()
      );
    },
    [i18n, showWorkspaceContext, workspaceNamesById],
  );

  const visibleNotifications = useMemo(() => {
    const base = limit != null ? notifications.slice(0, limit) : notifications;
    if (!hasActiveSearch) return base;
    return base.filter((item) =>
      matchesNotificationQuery(
        item,
        normalizedSearch,
        resolveWorkspaceLabel(item),
      ),
    );
  }, [
    hasActiveSearch,
    limit,
    normalizedSearch,
    notifications,
    resolveWorkspaceLabel,
  ]);

  const markRead = useCallback(
    async (id: string) => {
      try {
        await ownedFeed.readNotification(id);
      } catch (err) {
        notify.error(UserFriendlyError.fromAny(err));
      }
    },
    [ownedFeed],
  );

  const handleMarkAllRead = useCallback(async () => {
    try {
      await ownedFeed.readAllNotifications();
    } catch (err) {
      notify.error(UserFriendlyError.fromAny(err));
    }
  }, [ownedFeed]);

  const renderContext = useMemo<NotificationRenderContext>(
    () => ({
      formatters,
      i18n,
      markRead,
      navigate,
      notifications: notificationService,
    }),
    [formatters, i18n, markRead, navigate, notificationService],
  );

  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const loadMoreEnabled = limit == null && hasMore && !error;
  const autoLoadEnabled = loadMoreEnabled && !hasActiveSearch;

  useEffect(() => {
    const node = sentinelRef.current;
    if (!node || !autoLoadEnabled) return;
    return observeIntersection(node, (entry) => {
      if (entry.isIntersecting) {
        void ownedFeed.loadMore();
      }
    });
  }, [autoLoadEnabled, ownedFeed]);

  const dayBuckets = useMemo(
    () =>
      grouped
        ? groupNotificationsByDay(
            visibleNotifications,
            formatters.preferences.locale,
            formatters.preferences.timezone,
            i18n["com.myoxus.today"](),
            i18n["com.myoxus.yesterday"](),
            formatters.formatDate,
          )
        : null,
    [
      formatters.formatDate,
      formatters.preferences.locale,
      formatters.preferences.timezone,
      grouped,
      i18n,
      visibleNotifications,
    ],
  );

  const renderItems = (items: readonly Notification[]) => {
    const list = (
      <SurfaceList gap="2xs">
        {items.map((item, index) => (
          <Fragment key={item.id}>
            {index > 0 ? <Divider size="thinner" /> : null}
            <NotificationRow
              ctx={renderContext}
              notification={item}
              workspaceLabel={resolveWorkspaceLabel(item)}
            />
          </Fragment>
        ))}
      </SurfaceList>
    );
    return mode === "route" ? (
      <Card withBorder padding="sm">
        {list}
      </Card>
    ) : (
      list
    );
  };

  const errorBlock = error ? (
    <Group justify="space-between" p="sm">
      <MyoxusText tone="secondary" typographySlot="caption">
        {i18n["com.myoxus.notification.load-error"]()}
      </MyoxusText>
      <Button onClick={() => void ownedFeed.refresh()} variant="plain">
        {i18n["Retry"]()}
      </Button>
    </Group>
  ) : null;

  const loadMoreBar = loadMoreEnabled ? (
    <ListPaginationBar
      mode="loadMore"
      hasMore={hasMore}
      loading={isLoading}
      loadMoreLabel={i18n[
        "com.myoxus.history.confirm-restore-modal.load-more"
      ]()}
      onLoadMore={() => void ownedFeed.loadMore()}
    />
  ) : null;

  let body: ReactNode;
  if (notifications.length === 0 && isLoading) {
    body =
      mode === "preview" ? (
        <Stack gap="xs" px="sm">
          <NotificationPanelItemSkeleton />
          <NotificationPanelItemSkeleton />
          <NotificationPanelItemSkeleton />
        </Stack>
      ) : (
        <SurfaceList>
          <NotificationRowSkeleton />
          <NotificationRowSkeleton />
          <NotificationRowSkeleton />
        </SurfaceList>
      );
  } else if (notifications.length === 0 && error) {
    body = errorBlock;
  } else if (visibleNotifications.length === 0 && hasActiveSearch) {
    body = (
      <Stack gap="md">
        <EmptyState
          cta={
            onClearSearch ? (
              <Button onClick={onClearSearch} variant="secondary">
                {i18n["com.myoxus.database.view.clear-search"]()}
              </Button>
            ) : undefined
          }
          description={i18n[
            "com.myoxus.database.index.no-results-description"
          ]()}
          media={emptyIcon ?? <NotificationIcon />}
          title={i18n["com.myoxus.cmdk.no-results"]()}
        />
        {loadMoreBar}
      </Stack>
    );
  } else if (visibleNotifications.length === 0) {
    body =
      mode === "preview" ? (
        <NotificationPanelEmpty
          description={
            emptyDescription ??
            i18n["com.myoxus.notification.empty.description"]()
          }
          icon={emptyIcon ?? <NotificationIcon />}
          title={emptyTitle ?? i18n["com.myoxus.notification.empty"]()}
        />
      ) : mode === "embedded" ? (
        <Center flex={1}>
          <Box data-myoxus-ui-role="empty-state" py="sm" ta="center">
            <MyoxusText typographySlot="nav">
              {emptyTitle ?? i18n["com.myoxus.notification.empty"]()}
            </MyoxusText>
            <MyoxusText mt="xs" tone="secondary" typographySlot="body-small">
              {emptyDescription ??
                i18n["com.myoxus.notification.empty.description"]()}
            </MyoxusText>
          </Box>
        </Center>
      ) : (
        <EmptyState
          description={
            emptyDescription ??
            i18n["com.myoxus.notification.empty.description"]()
          }
          media={emptyIcon ?? <NotificationIcon />}
          title={emptyTitle ?? i18n["com.myoxus.notification.empty"]()}
        />
      );
  } else {
    body = (
      <Stack gap="md" px={mode === "preview" ? "xs" : undefined}>
        {dayBuckets
          ? dayBuckets.map((bucket) => (
              <Stack key={bucket.key} gap="xs">
                <MyoxusText tone="secondary" typographySlot="caption">
                  {bucket.label}
                </MyoxusText>
                {renderItems(bucket.items)}
              </Stack>
            ))
          : renderItems(visibleNotifications)}
        {errorBlock}
        {mode === "route" || hasActiveSearch ? (
          loadMoreBar
        ) : autoLoadEnabled ? (
          mode === "preview" ? (
            <NotificationPanelLoadMoreIndicator ref={sentinelRef}>
              {i18n["com.myoxus.notification.loading-more"]()}
            </NotificationPanelLoadMoreIndicator>
          ) : (
            <Box ref={sentinelRef} py="xs" ta="center">
              <MyoxusText tone="secondary" typographySlot="caption">
                {i18n["com.myoxus.notification.loading-more"]()}
              </MyoxusText>
            </Box>
          )
        ) : null}
        {mode === "route" && autoLoadEnabled ? (
          <Box ref={sentinelRef} aria-hidden="true" />
        ) : null}
      </Stack>
    );
  }

  const headerActions =
    visibleNotifications.length > 0 ? (
      <Menu
        items={
          <MenuItem
            onClick={() => void handleMarkAllRead()}
            prefixIcon={<CheckIcon />}
          >
            {i18n["com.myoxus.notification.mark-all-read"]()}
          </MenuItem>
        }
      >
        <IconButton
          aria-label={i18n["com.myoxus.common.open-menu"]()}
          icon={<MoreHorizontalIcon />}
          variant="plain"
        />
      </Menu>
    ) : null;

  const headerNode = showHeader ? (
    <>
      <Group justify="space-between" px="sm" py="xs">
        <MyoxusTitle order={4} typographySlot="h4">
          {i18n["com.myoxus.rootAppSidebar.notifications"]()}
        </MyoxusTitle>
        {headerActions}
      </Group>
      <Divider size="thinner" />
    </>
  ) : null;

  const footerNode = onOpenInbox ? (
    <>
      <Divider size="thinner" />
      <Group justify="flex-end" px="sm" py="xs">
        <Button onClick={onOpenInbox} variant="plain">
          {i18n["com.myoxus.notification.open-inbox"]()}
        </Button>
      </Group>
    </>
  ) : null;

  if (mode === "embedded") {
    return (
      <Stack
        data-myoxus-ui-role="notification-list-embedded"
        flex={1}
        gap="sm"
        mih={0}
      >
        {headerNode}
        {body}
        {footerNode}
      </Stack>
    );
  }

  if (mode === "route") {
    return (
      <Stack data-myoxus-ui-role="notification-list-route" gap="md">
        {headerNode}
        {body}
        {footerNode}
      </Stack>
    );
  }

  return (
    <NotificationPanelRoot mode="preview">
      {showHeader ? (
        <NotificationPanelHeader>
          <NotificationPanelHeaderTitle>
            {i18n["com.myoxus.rootAppSidebar.notifications"]()}
          </NotificationPanelHeaderTitle>
          {headerActions}
        </NotificationPanelHeader>
      ) : null}
      <NotificationPanelScrollRoot>
        <NotificationPanelViewport>{body}</NotificationPanelViewport>
      </NotificationPanelScrollRoot>
      {onOpenInbox ? (
        <NotificationPanelFooter>
          <Button onClick={onOpenInbox} variant="plain">
            {i18n["com.myoxus.notification.open-inbox"]()}
          </Button>
        </NotificationPanelFooter>
      ) : null}
    </NotificationPanelRoot>
  );
}
