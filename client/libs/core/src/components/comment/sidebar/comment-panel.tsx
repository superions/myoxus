// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { CommentIcon, FilterIcon } from "@myoxus/icons/react";
import {
  Center,
  EmptyState,
  Group,
  IconButton,
  Loading,
  Menu,
  MenuItem,
  MyoxusText,
  ShellPanelScroll,
  Stack,
  SurfaceList,
  SurfaceListItem,
} from "@myoxus/ui-facade";

import { ReplyComposer, ThreadCard } from "./thread-card";
import { THREAD_FILTER_SPECS, useCommentThreads } from "./use-comment-threads";

/** Unified right-sidebar comment panel built on @myoxus/ui-facade primitives. */
export function CommentSidebar() {
  const t = useI18n();
  const controller = useCommentThreads();
  const { pendingComment, account, loading, threads, entity } = controller;
  const empty = threads.length === 0 && !pendingComment;

  return (
    <Stack gap="xs" h="100%" data-myoxus-ui-role="comment-sidebar-root">
      <Group justify="space-between" align="center" wrap="nowrap">
        <MyoxusText
          tone="secondary"
          typographySlot="dense-label"
          data-myoxus-ui-role="comment-sidebar-title"
        >
          {t["com.myoxus.comment.comments"]()}
        </MyoxusText>
        <Menu
          items={THREAD_FILTER_SPECS.map((spec) => (
            <MenuItem
              key={spec.key}
              checked={controller.filters[spec.key]}
              onSelect={() => controller.toggleFilter(spec.key)}
            >
              {t[spec.labelKey]()}
            </MenuItem>
          ))}
        >
          <IconButton
            size="xs"
            variant={controller.hasActiveFilter ? "primary" : "plain"}
            aria-label={t["com.myoxus.comment.comments"]()}
            data-testid="comment-filter-trigger"
            icon={<FilterIcon />}
          />
        </Menu>
      </Group>

      <ShellPanelScroll>
        <Stack gap="sm" pb="md">
          {pendingComment && account && (
            <SurfaceListItem
              appearance="card"
              component="article"
              density="compact"
              fullWidth
              layout="column"
              selected
              data-myoxus-ui-role="comment-pending-card"
            >
              <ReplyComposer
                kind="comment"
                draft={pendingComment}
                author={account}
                controller={controller}
                onCommit={() => entity?.commitComment(pendingComment.id)}
                onCancel={() => entity?.dismissDraftComment()}
              />
            </SurfaceListItem>
          )}

          {empty && loading ? (
            <Center py="xl" data-myoxus-ui-role="comment-sidebar-loading">
              <Loading />
            </Center>
          ) : empty ? (
            <EmptyState
              media={<CommentIcon />}
              title={t["com.myoxus.comment.no-comments"]()}
              data-myoxus-ui-role="comment-sidebar-empty"
            />
          ) : (
            <SurfaceList
              label={t["com.myoxus.comment.comments"]()}
              data-myoxus-ui-role="comment-thread-list"
            >
              {threads.map((thread) => (
                <ThreadCard
                  key={thread.id}
                  thread={thread}
                  controller={controller}
                />
              ))}
            </SurfaceList>
          )}
        </Stack>
      </ShellPanelScroll>
    </Stack>
  );
}
