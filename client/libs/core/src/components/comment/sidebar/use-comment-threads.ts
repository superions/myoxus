// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DocCommentEntity } from "@myoxus/core/modules/comment/entities/doc-comment";
import { CommentPanelService } from "@myoxus/core/modules/comment/services/comment-panel-service";
import { DocCommentManagerService } from "@myoxus/core/modules/comment/services/doc-comment-manager";
import type {
  CommentAttachment,
  CommentId,
  DocComment,
  DocCommentReply,
} from "@myoxus/core/modules/comment/types";
import { DocService } from "@myoxus/core/modules/doc";
import { EditorService } from "@myoxus/core/modules/editor";
import { toDocSearchParams } from "@myoxus/core/modules/navigation";
import { ServerService } from "@myoxus/core/modules/server";
import { AuthService } from "@myoxus/core/modules/server/services/auth";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { notify, useConfirmModal } from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import type { DocSnapshot } from "@virgultum/editor/store";
import { useCallback, useEffect, useMemo, useState } from "react";

export type ThreadFilterKey = "showResolved" | "onlyMine" | "onlyCurrentMode";
export type ThreadFilterFlags = Record<ThreadFilterKey, boolean>;
export type ActiveDraftKind = "comment" | "reply" | "edit";

export const THREAD_FILTER_SPECS = [
  { key: "showResolved", labelKey: "com.myoxus.comment.filter.show-resolved" },
  { key: "onlyMine", labelKey: "com.myoxus.comment.filter.only-my-replies" },
  {
    key: "onlyCurrentMode",
    labelKey: "com.myoxus.comment.filter.only-current-mode",
  },
] as const;

const EMPTY_THREADS: DocComment[] = [];
const EMPTY_ANCHORS: string[] = [];

const getDraft = (e: DocCommentEntity, k: ActiveDraftKind) =>
  k === "edit"
    ? e.editingDraft$.value
    : k === "reply"
      ? e.pendingReply$.value
      : e.pendingComment$.value;

/** Projects document threads through sidebar filters in inline anchor order. */
export function selectVisibleThreads(
  threads: readonly DocComment[],
  flags: ThreadFilterFlags,
  uid: string | undefined,
  mode: DocMode,
  anchors: readonly string[],
): DocComment[] {
  const rank = new Map(anchors.map((id, i) => [id, i]));
  const mine = (c: DocComment) =>
    !uid ||
    c.user.id === uid ||
    c.mentions.includes(uid) ||
    Boolean(
      c.replies?.some((r) => r.user.id === uid || r.mentions.includes(uid)),
    );
  return threads
    .filter(
      (c) =>
        (flags.showResolved || !c.resolved) &&
        (!flags.onlyMine || mine(c)) &&
        (!flags.onlyCurrentMode || !c.content?.mode || c.content.mode === mode),
    )
    .sort(
      (a, b) =>
        (rank.get(a.id) ?? 1e9) - (rank.get(b.id) ?? 1e9) ||
        a.createdAt - b.createdAt,
    );
}

/** Owns comment entity lifecycle, filters, Escape dismissal, and mutations. */
export function useCommentThreads() {
  const t = useI18n();
  const doc = useService(DocService).doc;
  const workspace = useService(WorkspaceService).workspace;
  const server = useService(ServerService).server;
  const auth = useService(AuthService);
  const manager = useService(DocCommentManagerService);
  const panel = useService(CommentPanelService);
  const editor = useServiceOptional(EditorService)?.editor;
  const { openConfirmModal } = useConfirmModal();

  const [entity, setEntity] = useState<DocCommentEntity | null>(null);
  const [filters, setFilters] = useState<ThreadFilterFlags>({
    showResolved: false,
    onlyMine: false,
    onlyCurrentMode: false,
  });

  useEffect(() => {
    const ref = manager.get(doc.virgultumDoc);
    const cur = ref.obj;
    setEntity(cur);
    cur.start();
    const stop = panel.watchForPendingComments(cur);
    return () => {
      stop();
      cur.stop();
      ref.release();
      setEntity(null);
    };
  }, [doc, manager, panel]);

  const rawAccount = useLiveData(auth.session.account$);
  const account = useMemo(
    () =>
      rawAccount && {
        id: rawAccount.id,
        name: rawAccount.label || rawAccount.email || "",
        avatarUrl: rawAccount.avatar,
      },
    [rawAccount],
  );

  const rawThreads = useLiveData(entity?.comments$) ?? EMPTY_THREADS;
  const anchors = useLiveData(entity?.commentsInEditor$) ?? EMPTY_ANCHORS;
  const loading = useLiveData(entity?.loading$) ?? false;
  const pendingComment = useLiveData(entity?.pendingComment$) ?? null;
  const pendingReply = useLiveData(entity?.pendingReply$) ?? null;
  const editingDraft = useLiveData(entity?.editingDraft$) ?? null;
  const highlightedId = useLiveData(entity?.commentHighlighted$) ?? null;
  const liveMode: DocMode = useLiveData(entity?.docMode$) ?? "page";

  useEffect(() => {
    if (!entity || (!pendingComment && !pendingReply && !editingDraft)) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (editingDraft) entity.dismissDraftEditing();
      else if (pendingReply) entity.dismissDraftReply();
      else if (pendingComment) entity.dismissDraftComment();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [editingDraft, entity, pendingComment, pendingReply]);

  const threads = useMemo(
    () =>
      selectVisibleThreads(rawThreads, filters, account?.id, liveMode, anchors),
    [account?.id, anchors, filters, liveMode, rawThreads],
  );

  const toggleFilter = useCallback(
    (key: ThreadFilterKey) => setFilters((p) => ({ ...p, [key]: !p[key] })),
    [],
  );

  const actions = useMemo(
    () => ({
      focus: (thread: DocComment) => {
        const mode = thread.content?.mode;
        if (mode && mode !== liveMode) editor?.setMode(mode);
        entity?.highlightComment(thread.id);
      },
      copyLink: async (thread: DocComment) => {
        const q = toDocSearchParams({
          mode: thread.content?.mode ?? liveMode,
          commentId: thread.id,
        });
        await navigator.clipboard.writeText(
          `${server.baseUrl}/workspace/${workspace.id}/${doc.id}${q ? `?${q}` : ""}`,
        );
        notify.success({ title: t["Copied link to clipboard"]() });
      },
      reply: async (threadId: CommentId, replyTo?: DocCommentReply) => {
        entity?.dismissDraftEditing();
        await entity?.addReply(threadId, replyTo);
      },
      edit: async (
        id: CommentId,
        kind: "comment" | "reply",
        snap: DocSnapshot,
        files: CommentAttachment[],
      ) => {
        entity?.dismissDraftReply();
        await entity?.startEdit(id, kind, snap, files);
      },
      upload: async (kind: ActiveDraftKind, id: string, file: File) => {
        const draft = entity ? getDraft(entity, kind) : null;
        if (!entity || !draft) throw new Error("No active comment draft");
        return entity.uploadCommentAttachment(id, file, draft);
      },
      syncAttachments: (kind: ActiveDraftKind, list: CommentAttachment[]) => {
        const draft = entity ? getDraft(entity, kind) : null;
        if (!entity || !draft) return;
        const patch = {
          attachments: list.map(({ id, url, filename, mimeType, size }) => ({
            id,
            url,
            filename,
            mimeType,
            size,
          })),
        };
        if (kind === "edit") entity.updateEditingDraft(draft.id, patch);
        else if (kind === "reply") entity.updatePendingReply(draft.id, patch);
        else entity.updatePendingComment(draft.id, patch);
      },
      confirmDelete: (kind: "comment" | "reply", id: CommentId) => {
        if (!entity) return;
        const isReply = kind === "reply";
        const k = isReply ? "comment.reply" : "comment";
        openConfirmModal({
          title: t[`com.myoxus.${k}.delete.confirm.title`](),
          description: t[`com.myoxus.${k}.delete.confirm.description`](),
          confirmText: t["Delete"](),
          cancelText: t["Cancel"](),
          confirmButtonOptions: { variant: "error" },
          onConfirm: () =>
            isReply ? entity.deleteReply(id) : entity.deleteComment(id),
        });
      },
    }),
    [
      doc.id,
      editor,
      entity,
      liveMode,
      openConfirmModal,
      server.baseUrl,
      t,
      workspace.id,
    ],
  );

  return {
    entity,
    account,
    loading,
    threads,
    highlightedId,
    pendingComment,
    pendingReply,
    editingDraft,
    filters,
    hasActiveFilter:
      filters.showResolved || filters.onlyMine || filters.onlyCurrentMode,
    toggleFilter,
    actions,
  };
}

export type CommentThreadsController = ReturnType<typeof useCommentThreads>;
