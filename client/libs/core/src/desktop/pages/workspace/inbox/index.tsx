// SPDX-License-Identifier: AGPL-3.0-or-later

import { NotificationList } from "@myoxus/core/components/notification";
import {
  NotificationCountService,
  NotificationService,
} from "@myoxus/core/modules/notification";
import {
  ViewBody,
  ViewHeader,
  ViewIcon,
  ViewTitle,
  WorkbenchService,
} from "@myoxus/core/modules/workbench";
import { UserFriendlyError } from "@myoxus/error";
import { useI18n } from "@myoxus/i18n";
import { CheckIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Button,
  ListViewToolbar,
  MyoxusSegmentedControl,
  MyoxusText,
  notify,
  PageContentRail,
  SearchInput,
  Select,
  Stack,
  WorkbenchHeaderFrame,
  WorkbenchHeaderTitle,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useSearchParams } from "react-router";

import {
  type InboxReadScope,
  type InboxTypeScope,
  inboxWorkbenchPath,
  normalizeInboxSearch,
  normalizeTypeScope,
  toInboxFeedFilter,
} from "./model";

export const InboxPage = () => {
  const t = useI18n();
  const notificationService = useService(NotificationService);
  const workbench = useService(WorkbenchService).workbench;
  const notificationCount = useLiveData(
    useService(NotificationCountService).count$,
  );
  const [searchParams] = useSearchParams();
  const {
    read: readScope,
    type: typeScope,
    canonicalSearch,
  } = normalizeInboxSearch(searchParams);
  const filter = useMemo(
    () => toInboxFeedFilter(readScope, typeScope),
    [readScope, typeScope],
  );
  const feed = useMemo(
    () => notificationService.createFeed(filter),
    [filter, notificationService],
  );
  const isLoading = useLiveData(feed.isLoading$);
  const hasMore = useLiveData(feed.hasMore$);
  const [searchQuery, setSearchQuery] = useState("");

  useEffect(() => {
    if (searchParams.toString() === canonicalSearch) return;
    workbench.open(`/inbox?${canonicalSearch}`, {
      at: "active",
      replaceHistory: true,
    });
  }, [canonicalSearch, searchParams, workbench]);

  const updateScope = useCallback(
    (nextRead: InboxReadScope, nextType: InboxTypeScope) => {
      workbench.open(inboxWorkbenchPath(nextRead, nextType), {
        at: "active",
      });
    },
    [workbench],
  );

  const markAllRead = useCallback(() => {
    feed.readAllNotifications().catch((error) => {
      notify.error(UserFriendlyError.fromAny(error));
    });
  }, [feed]);

  const typeOptions = [
    { value: "all", label: t["com.myoxus.notification.filter.all"]() },
    {
      value: "document-changes",
      label: t["com.myoxus.notification.filter.document-changes"](),
    },
    {
      value: "mentions",
      label: t["com.myoxus.notification.filter.mentions"](),
    },
    {
      value: "comments",
      label: t["com.myoxus.comment.comments"](),
    },
    {
      value: "invites",
      label: t["com.myoxus.notification.filter.invites"](),
    },
    {
      value: "reminders",
      label: t["com.myoxus.notification.filter.reminders"](),
    },
  ];

  return (
    <>
      <ViewTitle title={t["com.myoxus.rootAppSidebar.notifications"]()} />
      <ViewIcon icon="inbox" />
      <ViewHeader>
        <WorkbenchHeaderFrame
          data-myoxus-ui-role="inbox-header-frame"
          title={
            <WorkbenchHeaderTitle data-myoxus-ui-role="inbox-header-title">
              {t["com.myoxus.rootAppSidebar.notifications"]()}
            </WorkbenchHeaderTitle>
          }
          right={
            typeScope === "all" ? (
              <Button
                variant="secondary"
                prefix={<CheckIcon />}
                disabled={isLoading || notificationCount === 0}
                onClick={markAllRead}
              >
                {t["com.myoxus.notification.mark-all-read"]()}
              </Button>
            ) : undefined
          }
        />
      </ViewHeader>
      <ViewBody>
        <PageContentRail
          fill
          scroll
          spacious
          width="wide"
          data-myoxus-ui-role="inbox-content-rail"
        >
          <Stack gap="lg" w="100%" data-myoxus-ui-role="inbox-route">
            <ListViewToolbar
              search={
                <SearchInput
                  aria-label={t["com.myoxus.common.search"]()}
                  data-myoxus-ui-role="inbox-search"
                  onChange={setSearchQuery}
                  placeholder={t["com.myoxus.common.search"]()}
                  value={searchQuery}
                />
              }
              scope={
                <MyoxusSegmentedControl
                  aria-label={t["com.myoxus.notification.filter.read-scope"]()}
                  layout="inline"
                  value={readScope}
                  data={[
                    {
                      value: "unread",
                      label: t["com.myoxus.notification.filter.unread"](),
                    },
                    {
                      value: "all",
                      label: t["com.myoxus.notification.filter.history"](),
                    },
                  ]}
                  onChange={(value) =>
                    updateScope(value as InboxReadScope, typeScope)
                  }
                  data-myoxus-ui-role="inbox-read-filter"
                />
              }
              filters={
                <Select
                  contentSized
                  aria-label={t["com.myoxus.notification.filter.type"]()}
                  value={typeScope}
                  data={typeOptions}
                  onChange={(value) =>
                    updateScope(readScope, normalizeTypeScope(value))
                  }
                  data-myoxus-ui-role="inbox-type-filter"
                />
              }
              meta={
                hasMore && searchQuery.trim().length > 0 ? (
                  <MyoxusText tone="secondary" typographySlot="caption">
                    {t["com.myoxus.common.list.loaded-items-filter-hint"]()}
                  </MyoxusText>
                ) : undefined
              }
            />

            <NotificationList
              feed={feed}
              grouped
              mode="route"
              onClearSearch={() => setSearchQuery("")}
              searchQuery={searchQuery}
              showHeader={false}
            />
          </Stack>
        </PageContentRail>
      </ViewBody>
    </>
  );
};

export const Component = InboxPage;
