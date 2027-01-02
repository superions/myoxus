// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  CommentAttachment,
  DocComment,
  DocCommentContent,
  DocCommentReply,
} from "@myoxus/core/modules/comment/types";
import { i18nTime, useI18n } from "@myoxus/i18n";
import {
  CloseIcon,
  CommentIcon,
  DeleteIcon,
  DoneIcon,
  EditIcon,
  LinkIcon,
  MoreHorizontalIcon,
} from "@myoxus/icons/react";
import {
  Avatar,
  Button,
  Group,
  IconButton,
  Menu,
  MenuItem,
  MyoxusText,
  Stack,
  SurfaceListItem,
  TimelineList,
  TimelineListItem,
} from "@myoxus/ui-facade";
import type { Store } from "@virgultum/editor/store";
import { useEffect, useMemo, useRef, useState } from "react";

import { CommentEditor } from "../comment-editor";
import type {
  ActiveDraftKind,
  CommentThreadsController,
} from "./use-comment-threads";

const COLLAPSE_THRESHOLD = 4;
const fmtTime = (ts: number) =>
  i18nTime(ts, { relative: { max: [1, "day"], accuracy: "minute" } });

function resolveAuthorDisplayName(
  entry: Pick<DocComment | DocCommentReply, "user" | "externalAuthor">,
  t: ReturnType<typeof useI18n>,
): string {
  const externalName = entry.externalAuthor?.name?.trim();
  if (externalName) {
    return t["com.myoxus.text-doc.comment.external-author"]({
      name: externalName,
    });
  }
  return entry.user.name;
}

/** Unified composer for new threads, nested replies, and inline editing. */
export function ReplyComposer({
  kind,
  draft,
  author,
  controller,
  onCommit,
  onCancel,
}: {
  kind: ActiveDraftKind;
  draft: { doc: Store; attachments: CommentAttachment[]; preview?: string };
  author: { name: string; avatarUrl?: string | null };
  controller: CommentThreadsController;
  onCommit: () => Promise<void> | void;
  onCancel: () => void;
}) {
  const t = useI18n();
  const disabled = controller.isMutating;
  return (
    <Stack gap="xs" w="100%" data-myoxus-ui-role="comment-reply-composer">
      <Group justify="space-between" align="center" wrap="nowrap">
        <Group gap="xs" align="center" miw={0} wrap="nowrap">
          <Avatar
            size={22}
            url={author.avatarUrl ?? undefined}
            name={author.name}
          />
          <MyoxusText truncate typographySlot="body-small">
            {author.name}
          </MyoxusText>
        </Group>
        <IconButton
          size="xs"
          disabled={disabled}
          aria-label={t["Cancel"]()}
          icon={<CloseIcon />}
          onClick={(e) => {
            e.stopPropagation();
            if (!disabled) onCancel();
          }}
        />
      </Group>
      {draft.preview && (
        <MyoxusText tone="secondary" typographySlot="caption" lineClamp={2}>
          {draft.preview}
        </MyoxusText>
      )}
      <CommentEditor
        doc={draft.doc}
        autoFocus
        attachments={draft.attachments}
        onAttachmentsChange={(next) =>
          controller.actions.syncAttachments(kind, next)
        }
        uploadCommentAttachment={(id, file) =>
          controller.actions.upload(kind, id, file)
        }
        onCommit={() => {
          if (!disabled) void onCommit();
        }}
        onCancel={() => {
          if (!disabled) onCancel();
        }}
      />
    </Stack>
  );
}

function EntryActionMenu({
  kind,
  entry,
  thread,
  controller,
  testId,
  onOpenChange,
}: {
  kind: "comment" | "reply";
  entry: DocComment | DocCommentReply;
  thread: DocComment;
  controller: CommentThreadsController;
  testId?: string;
  onOpenChange?: (open: boolean) => void;
}) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const { account, actions, permissions, isMutating } = controller;
  const isExternal = entry.externalAuthor != null;
  const owned = Boolean(!isExternal && account && account.id === entry.user.id);
  const snap = entry.content?.snapshot;
  const replyTarget = kind === "reply" ? (entry as DocCommentReply) : undefined;

  const canReply = permissions.canCreate;
  // External Word comments & replies are immutable to preserve original authorship.
  const canEdit = Boolean(
    !isExternal && owned && permissions.canCreate && snap,
  );
  const canDelete = Boolean(
    (!isExternal && owned && permissions.canCreate) || permissions.canDelete,
  );
  const hasCopyLink = kind === "comment";
  if (!canReply && !hasCopyLink && !canEdit && !canDelete) return null;

  const handleOpenChange = (next: boolean) => {
    setOpen(next);
    onOpenChange?.(next);
  };

  const actionsLabel = t["com.myoxus.actions"]();
  const items = (
    <>
      {canReply && (
        <MenuItem
          disabled={isMutating || thread.resolved}
          prefixIcon={<CommentIcon />}
          onSelect={() => void actions.reply(thread, replyTarget)}
        >
          {t["com.myoxus.comment.reply"]()}
        </MenuItem>
      )}
      {hasCopyLink && (
        <MenuItem
          prefixIcon={<LinkIcon />}
          onSelect={() => void actions.copyLink(thread)}
        >
          {t["com.myoxus.comment.copy-link"]()}
        </MenuItem>
      )}
      {canEdit && snap && (
        <MenuItem
          disabled={isMutating || thread.resolved}
          prefixIcon={<EditIcon />}
          onSelect={() =>
            void actions.edit(
              thread,
              entry.id,
              kind,
              snap,
              entry.content?.attachments ?? [],
            )
          }
        >
          {t["Edit"]()}
        </MenuItem>
      )}
      {canDelete && (
        <MenuItem
          disabled={isMutating}
          type="danger"
          prefixIcon={<DeleteIcon />}
          onSelect={() => actions.confirmDelete(kind, entry.id)}
        >
          {t["Delete"]()}
        </MenuItem>
      )}
    </>
  );

  return (
    <Menu
      noPortal
      rootOptions={{ open, onOpenChange: handleOpenChange }}
      items={items}
    >
      <IconButton
        size="xs"
        aria-label={actionsLabel}
        tooltip={actionsLabel}
        tooltipOptions={{ opened: open ? false : undefined }}
        data-testid={testId}
        icon={<MoreHorizontalIcon />}
        onClick={(e) => e.stopPropagation()}
      />
    </Menu>
  );
}

/** Comment thread card with resolve toggle, action menu, and TimelineList replies. */
export function ThreadCard({
  thread,
  controller,
}: {
  thread: DocComment;
  controller: CommentThreadsController;
}) {
  const t = useI18n();
  const cardRef = useRef<HTMLElement>(null);
  const [collapsed, setCollapsed] = useState(
    (thread.replies?.length ?? 0) > COLLAPSE_THRESHOLD,
  );
  const [rootMenuOpen, setRootMenuOpen] = useState(false);

  const {
    entity,
    account,
    editingDraft,
    pendingReply,
    highlightedId,
    permissions,
    isMutating,
    actions,
  } = controller;

  const isEditingRoot =
    editingDraft?.type === "comment" && editingDraft.id === thread.id;
  const replyDraft =
    pendingReply?.commentId === thread.id ? pendingReply : null;

  const sortedReplies = useMemo(
    () => (thread.replies ?? []).toSorted((a, b) => a.createdAt - b.createdAt),
    [thread.replies],
  );
  const shouldCollapse = collapsed && sortedReplies.length > COLLAPSE_THRESHOLD;
  const hiddenCount = shouldCollapse ? sortedReplies.length - 3 : 0;

  // Enforce resolved threads as strictly read-only: dismiss any open reply/edit draft on resolve.
  useEffect(() => {
    if (!thread.resolved || !entity) return;
    if (replyDraft) {
      entity.dismissDraftReply();
    }
    if (
      editingDraft &&
      ((editingDraft.type === "comment" && editingDraft.id === thread.id) ||
        (editingDraft.type === "reply" &&
          sortedReplies.some((r) => r.id === editingDraft.id)))
    ) {
      entity.dismissDraftEditing();
    }
  }, [
    editingDraft,
    entity,
    replyDraft,
    sortedReplies,
    thread.id,
    thread.resolved,
  ]);

  const prevHighlightedIdRef = useRef(highlightedId);
  const replyDraftRef = useRef(replyDraft);
  replyDraftRef.current = replyDraft;
  const isEditingRootRef = useRef(isEditingRoot);
  isEditingRootRef.current = isEditingRoot;

  // Auto-open or dismiss the reply composer ONLY on highlightedId transitions
  // so clicking "Reply" on an unhighlighted thread stays open and cancelling
  // or editing on a highlighted thread never immediately re-spawns a reply draft.
  useEffect(() => {
    const prev = prevHighlightedIdRef.current;
    prevHighlightedIdRef.current = highlightedId;
    if (!entity || prev === highlightedId) return;
    if (highlightedId === thread.id) {
      if (
        cardRef.current &&
        !replyDraftRef.current &&
        !isEditingRootRef.current &&
        !thread.resolved &&
        permissions.canCreate
      ) {
        void entity.addReply(thread.id).catch(() => {});
      }
    } else if (prev === thread.id && replyDraftRef.current) {
      entity.dismissDraftReply();
    }
  }, [
    entity,
    highlightedId,
    permissions.canCreate,
    thread.id,
    thread.resolved,
  ]);

  const renderAuthor = (name: string, createdAt: number) => (
    <Group gap="xs" align="baseline" miw={0} wrap="nowrap">
      <MyoxusText truncate typographySlot="body-small">
        {name}
      </MyoxusText>
      <MyoxusText tone="secondary" typographySlot="caption">
        {fmtTime(createdAt)}
      </MyoxusText>
    </Group>
  );

  const renderBody = (
    editing: boolean,
    author: { name: string; avatarUrl?: string | null },
    content?: DocCommentContent,
  ) =>
    editing && editingDraft && !thread.resolved && permissions.canCreate ? (
      <ReplyComposer
        kind="edit"
        draft={editingDraft}
        author={author}
        controller={controller}
        onCommit={() => actions.commitEditing()}
        onCancel={() => entity?.dismissDraftEditing()}
      />
    ) : content?.snapshot ? (
      <CommentEditor
        readonly
        defaultSnapshot={content.snapshot}
        attachments={content.attachments}
      />
    ) : null;

  const renderReplyItem = (reply: DocCommentReply) => {
    const replyAuthorName = resolveAuthorDisplayName(reply, t);
    const isExternalReply = reply.externalAuthor != null;
    const replyAvatarName =
      reply.externalAuthor?.name?.trim() || reply.user.name;
    return (
      <TimelineListItem
        key={reply.id}
        bullet={
          <Avatar
            size={18}
            url={
              isExternalReply ? undefined : (reply.user.avatarUrl ?? undefined)
            }
            name={replyAvatarName}
          />
        }
        title={
          <Group
            justify="space-between"
            align="center"
            wrap="nowrap"
            data-external-author={isExternalReply ? "true" : undefined}
          >
            {renderAuthor(replyAuthorName, reply.createdAt)}
            <EntryActionMenu
              kind="reply"
              entry={reply}
              thread={thread}
              controller={controller}
              testId={`comment-reply-menu-${reply.id}`}
            />
          </Group>
        }
      >
        {renderBody(
          editingDraft?.type === "reply" && editingDraft.id === reply.id,
          {
            name: replyAuthorName,
            avatarUrl: isExternalReply ? undefined : reply.user.avatarUrl,
          },
          reply.content,
        )}
      </TimelineListItem>
    );
  };

  const threadAuthorName = resolveAuthorDisplayName(thread, t);
  const isExternalThread = thread.externalAuthor != null;
  const threadAvatarName =
    thread.externalAuthor?.name?.trim() || thread.user.name;

  const resolveLabel = thread.resolved
    ? t["com.myoxus.documentGraph.state.unresolved"]()
    : t["Complete"]();

  return (
    <SurfaceListItem
      ref={cardRef}
      appearance="card"
      component="article"
      density="compact"
      fullWidth
      interactive
      layout="column"
      muted={thread.resolved}
      selected={highlightedId === thread.id || rootMenuOpen}
      style={{ overflow: "visible" }}
      data-comment-id={thread.id}
      data-resolved={thread.resolved ? "true" : "false"}
      data-external-author={isExternalThread ? "true" : undefined}
      data-testid={`comment-thread-${thread.id}`}
      data-myoxus-ui-role="comment-thread-card"
      onClick={() => actions.focus(thread)}
    >
      <Group justify="space-between" align="center" wrap="nowrap" w="100%">
        <Group gap="xs" align="center" miw={0} wrap="nowrap">
          <Avatar
            size={22}
            url={
              isExternalThread
                ? undefined
                : (thread.user.avatarUrl ?? undefined)
            }
            name={threadAvatarName}
          />
          {renderAuthor(threadAuthorName, thread.createdAt)}
        </Group>
        <Group gap="2xs" wrap="nowrap">
          {permissions.canResolve ? (
            <IconButton
              size="xs"
              disabled={isMutating}
              variant={thread.resolved ? "primary" : "plain"}
              aria-pressed={thread.resolved}
              aria-label={resolveLabel}
              tooltip={resolveLabel}
              data-testid={`comment-resolve-${thread.id}`}
              icon={<DoneIcon />}
              onClick={(e) => {
                e.stopPropagation();
                void actions.resolve(thread.id, !thread.resolved);
              }}
            />
          ) : null}
          <EntryActionMenu
            kind="comment"
            entry={thread}
            thread={thread}
            controller={controller}
            testId={`comment-menu-${thread.id}`}
            onOpenChange={setRootMenuOpen}
          />
        </Group>
      </Group>

      {thread.content?.preview && (
        <MyoxusText tone="secondary" typographySlot="caption" lineClamp={2}>
          {thread.content.preview}
        </MyoxusText>
      )}

      {renderBody(isEditingRoot, thread.user, thread.content)}

      {sortedReplies.length > 0 && (
        <Stack gap="xs" w="100%" pt="xs">
          {shouldCollapse ? (
            <>
              <TimelineList>{renderReplyItem(sortedReplies[0]!)}</TimelineList>
              <Button
                variant="plain"
                size="compact-xs"
                onClick={(e) => {
                  e.stopPropagation();
                  setCollapsed(false);
                }}
              >
                {t["com.myoxus.comment.reply.show-more"]({
                  count: String(hiddenCount),
                })}
              </Button>
              <TimelineList>
                {sortedReplies.slice(-2).map(renderReplyItem)}
              </TimelineList>
            </>
          ) : (
            <TimelineList>{sortedReplies.map(renderReplyItem)}</TimelineList>
          )}
        </Stack>
      )}

      {permissions.canCreate && !thread.resolved ? (
        replyDraft && account ? (
          <ReplyComposer
            kind="reply"
            draft={replyDraft}
            author={account}
            controller={controller}
            onCommit={() => actions.commitReply(replyDraft.id)}
            onCancel={() => entity?.dismissDraftReply()}
          />
        ) : !isEditingRoot ? (
          <Button
            variant="plain"
            size="compact-xs"
            disabled={isMutating}
            prefix={<CommentIcon />}
            data-testid={`comment-reply-trigger-${thread.id}`}
            onClick={(e) => {
              e.stopPropagation();
              void actions.reply(thread);
            }}
          >
            {t["com.myoxus.comment.reply"]()}
          </Button>
        ) : null
      ) : null}
    </SurfaceListItem>
  );
}
