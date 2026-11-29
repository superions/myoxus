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
import { useState } from "react";

import { CommentEditor } from "../comment-editor";
import type {
  ActiveDraftKind,
  CommentThreadsController,
} from "./use-comment-threads";

const MAX_COLLAPSED = 2;
const fmtTime = (ts: number) =>
  i18nTime(ts, { relative: { max: [1, "day"], accuracy: "minute" } });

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
          aria-label={t["Cancel"]()}
          icon={<CloseIcon />}
          onClick={(e) => {
            e.stopPropagation();
            onCancel();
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
        onCommit={() => void onCommit()}
        onCancel={onCancel}
      />
    </Stack>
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
  const [expanded, setExpanded] = useState(false);

  const { entity, account, editingDraft, pendingReply, actions } = controller;
  const isEditingRoot =
    editingDraft?.type === "comment" && editingDraft.id === thread.id;
  const replyDraft =
    pendingReply?.commentId === thread.id ? pendingReply : null;
  const replies = thread.replies ?? [];
  const hidden =
    !expanded && replies.length > MAX_COLLAPSED
      ? replies.length - MAX_COLLAPSED
      : 0;
  const visibleReplies = hidden > 0 ? replies.slice(hidden) : replies;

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
    editing && editingDraft ? (
      <ReplyComposer
        kind="edit"
        draft={editingDraft}
        author={author}
        controller={controller}
        onCommit={() => entity?.commitEditing()}
        onCancel={() => entity?.dismissDraftEditing()}
      />
    ) : content?.snapshot ? (
      <CommentEditor
        readonly
        defaultSnapshot={content.snapshot}
        attachments={content.attachments}
      />
    ) : null;

  const renderMenu = (
    kind: "comment" | "reply",
    entry: DocComment | DocCommentReply,
    testId?: string,
  ) => {
    const owned = account?.id === entry.user.id;
    const snap = entry.content?.snapshot;
    const replyTarget =
      kind === "reply" ? (entry as DocCommentReply) : undefined;
    const items = (
      <>
        <MenuItem
          prefixIcon={<CommentIcon />}
          onSelect={() => void actions.reply(thread.id, replyTarget)}
        >
          {t["com.myoxus.comment.reply"]()}
        </MenuItem>
        {kind === "comment" && (
          <MenuItem
            prefixIcon={<LinkIcon />}
            onSelect={() => void actions.copyLink(thread)}
          >
            {t["com.myoxus.comment.copy-link"]()}
          </MenuItem>
        )}
        {owned && snap && (
          <MenuItem
            prefixIcon={<EditIcon />}
            onSelect={() =>
              void actions.edit(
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
        {owned && (
          <MenuItem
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
      <Menu items={items}>
        <IconButton
          size="xs"
          aria-label={t["com.myoxus.comment.comments"]()}
          data-testid={testId}
          icon={<MoreHorizontalIcon />}
          onClick={(e) => e.stopPropagation()}
        />
      </Menu>
    );
  };

  return (
    <SurfaceListItem
      appearance="card"
      component="article"
      density="compact"
      fullWidth
      interactive
      layout="column"
      muted={thread.resolved}
      selected={controller.highlightedId === thread.id}
      data-testid={`comment-thread-${thread.id}`}
      data-myoxus-ui-role="comment-thread-card"
      onClick={() => actions.focus(thread)}
    >
      <Group justify="space-between" align="center" wrap="nowrap" w="100%">
        <Group gap="xs" align="center" miw={0} wrap="nowrap">
          <Avatar
            size={22}
            url={thread.user.avatarUrl ?? undefined}
            name={thread.user.name}
          />
          {renderAuthor(thread.user.name, thread.createdAt)}
        </Group>
        <Group gap="2xs" wrap="nowrap">
          <IconButton
            size="xs"
            variant={thread.resolved ? "primary" : "plain"}
            aria-pressed={thread.resolved}
            aria-label={t["com.myoxus.comment.filter.show-resolved"]()}
            data-testid={`comment-resolve-${thread.id}`}
            icon={<DoneIcon />}
            onClick={(e) => {
              e.stopPropagation();
              void entity?.resolveComment(thread.id, !thread.resolved);
            }}
          />
          {renderMenu("comment", thread, `comment-menu-${thread.id}`)}
        </Group>
      </Group>

      {thread.content?.preview && (
        <MyoxusText tone="secondary" typographySlot="caption" lineClamp={2}>
          {thread.content.preview}
        </MyoxusText>
      )}

      {renderBody(isEditingRoot, thread.user, thread.content)}

      {replies.length > 0 && (
        <Stack gap="xs" w="100%" pt="xs">
          {hidden > 0 && (
            <Button
              variant="plain"
              size="compact-xs"
              onClick={(e) => {
                e.stopPropagation();
                setExpanded(true);
              }}
            >
              {t["com.myoxus.comment.reply.show-more"]({
                count: String(hidden),
              })}
            </Button>
          )}
          <TimelineList>
            {visibleReplies.map((reply) => (
              <TimelineListItem
                key={reply.id}
                bullet={
                  <Avatar
                    size={18}
                    url={reply.user.avatarUrl ?? undefined}
                    name={reply.user.name}
                  />
                }
                title={
                  <Group justify="space-between" align="center" wrap="nowrap">
                    {renderAuthor(reply.user.name, reply.createdAt)}
                    {renderMenu("reply", reply)}
                  </Group>
                }
              >
                {renderBody(
                  editingDraft?.type === "reply" &&
                    editingDraft.id === reply.id,
                  reply.user,
                  reply.content,
                )}
              </TimelineListItem>
            ))}
          </TimelineList>
        </Stack>
      )}

      {replyDraft && account ? (
        <ReplyComposer
          kind="reply"
          draft={replyDraft}
          author={account}
          controller={controller}
          onCommit={() => entity?.commitReply(replyDraft.id)}
          onCancel={() => entity?.dismissDraftReply()}
        />
      ) : !isEditingRoot ? (
        <Button
          variant="plain"
          size="compact-xs"
          prefix={<CommentIcon />}
          data-testid={`comment-reply-trigger-${thread.id}`}
          onClick={(e) => {
            e.stopPropagation();
            void actions.reply(thread.id);
          }}
        >
          {t["com.myoxus.comment.reply"]()}
        </Button>
      ) : null}
    </SurfaceListItem>
  );
}
