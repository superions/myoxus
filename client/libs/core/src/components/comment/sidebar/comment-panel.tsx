// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { CommentAnchorBridge } from "@myoxus/core/modules/comment/types";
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
  ShellPanelScroll,
  Stack,
  SurfaceList,
  SurfaceListItem,
} from "@myoxus/ui-facade";
import { type MouseEvent, type ReactNode, useCallback, useState } from "react";

import { ReplyComposer, ThreadCard } from "./thread-card";
import { THREAD_FILTER_SPECS, useCommentThreads } from "./use-comment-threads";

export interface CommentSidebarProps {
  docId?: string;
  optionalAnchorBridge?: CommentAnchorBridge;
  headerAction?: ReactNode;
}

/** Unified right-sidebar comment panel built on @myoxus/ui-facade primitives. */
export function CommentSidebar(props?: CommentSidebarProps) {
  const t = useI18n();
  const controller = useCommentThreads(
    props?.docId || props?.optionalAnchorBridge
      ? {
          docId: props.docId,
          optionalAnchorBridge: props.optionalAnchorBridge,
        }
      : undefined,
  );
  const [filterMenuOpen, setFilterMenuOpen] = useState(false);
  const {
    pendingComment,
    account,
    loading,
    threads,
    entity,
    permissions,
    totalCount,
    hasActiveFilter,
    actions,
  } = controller;

  const handleContainerClick = useCallback(
    (event: MouseEvent<HTMLDivElement>) => {
      if (!entity) return;
      const target = event.target as HTMLElement | null;
      if (!target?.closest("[data-comment-id]")) {
        entity.highlightComment(null);
        entity.dismissDraftEditing();
      }
      if (
        entity.pendingComment$.value &&
        !target?.closest("[data-pending-comment]") &&
        !target?.closest("[data-comment-header-action]")
      ) {
        entity.dismissDraftComment();
      }
    },
    [entity],
  );

  if (!entity) return null;

  const showPending = Boolean(
    pendingComment && account && permissions.canCreate,
  );
  const empty = threads.length === 0 && !showPending;
  const showFilter = totalCount > 0 || hasActiveFilter;
  const headerAction = props?.headerAction;
  const filterLabel = t["com.myoxus.filter"]();

  return (
    <Stack
      gap="xs"
      h="100%"
      data-myoxus-ui-role="comment-sidebar-root"
      onClick={handleContainerClick}
    >
      {headerAction || showFilter ? (
        <Group
          justify={headerAction ? "space-between" : "flex-end"}
          align="center"
          wrap="nowrap"
          data-comment-header-action={headerAction ? "true" : undefined}
        >
          {headerAction ?? null}
          {showFilter ? (
            <Menu
              noPortal
              rootOptions={{
                modal: false,
                open: filterMenuOpen,
                onOpenChange: setFilterMenuOpen,
              }}
              items={THREAD_FILTER_SPECS.filter(
                (spec) => controller.hasModes || spec.key !== "onlyCurrentMode",
              ).map((spec) => (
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
                variant={hasActiveFilter ? "primary" : "plain"}
                aria-label={filterLabel}
                tooltip={filterLabel}
                tooltipOptions={{ opened: filterMenuOpen ? false : undefined }}
                data-testid="comment-filter-trigger"
                icon={<FilterIcon />}
                onClick={(e) => e.stopPropagation()}
              />
            </Menu>
          ) : null}
        </Group>
      ) : null}

      <ShellPanelScroll>
        <Stack gap="sm" pb="md">
          {showPending && pendingComment && account && (
            <SurfaceListItem
              appearance="card"
              component="article"
              density="compact"
              fullWidth
              layout="column"
              selected
              data-pending-comment="true"
              data-myoxus-ui-role="comment-pending-card"
            >
              <ReplyComposer
                kind="comment"
                draft={pendingComment}
                author={account}
                controller={controller}
                onCommit={() => actions.commitComment(pendingComment.id)}
                onCancel={() => entity.dismissDraftComment()}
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
