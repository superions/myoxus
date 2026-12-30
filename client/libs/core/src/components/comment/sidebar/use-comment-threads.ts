// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard/use-guard";
import type { DocCommentEntity } from "@myoxus/core/modules/comment/entities/doc-comment";
import { CommentPanelService } from "@myoxus/core/modules/comment/services/comment-panel-service";
import { DocCommentManagerService } from "@myoxus/core/modules/comment/services/doc-comment-manager";
import type {
  CommentAnchorBridge,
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
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { copyTextToClipboard } from "@myoxus/core/utils/clipboard";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import { notify, useConfirmModal } from "@myoxus/ui-facade";
import type { DocMode } from "@virgultum/editor/model";
import type { DocSnapshot } from "@virgultum/editor/store";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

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

const getDraft = (e: DocCommentEntity, k: ActiveDraftKind) =>
  k === "edit"
    ? e.editingDraft$.value
    : k === "reply"
      ? e.pendingReply$.value
      : e.pendingComment$.value;

/** Projects document threads through sidebar filters in reverse-chronological order. */
export function selectVisibleThreads(
  threads: readonly DocComment[],
  flags: ThreadFilterFlags,
  uid: string | undefined,
  mode: DocMode,
): DocComment[] {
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
    .map((c) => {
      if (!flags.onlyMine || !uid || !c.replies?.length) return c;
      return {
        ...c,
        replies: c.replies.filter(
          (r) => r.user.id === uid || r.mentions.includes(uid),
        ),
      };
    })
    .sort((a, b) => b.createdAt - a.createdAt);
}

export interface UseCommentThreadsOptions {
  docId?: string;
  optionalAnchorBridge?: CommentAnchorBridge;
}

/** Owns comment entity lifecycle, permissions, filters, Escape dismissal, and mutations. */
export function useCommentThreads(options?: UseCommentThreadsOptions) {
  const t = useI18n();
  const doc = useServiceOptional(DocService)?.doc ?? null;
  const workspace = useService(WorkspaceService).workspace;
  const server = useService(ServerService).server;
  const auth = useService(AuthService);
  const manager = useService(DocCommentManagerService);
  const panel = useService(CommentPanelService);
  const editor = useServiceOptional(EditorService)?.editor;
  const workbench = useServiceOptional(WorkbenchService)?.workbench;
  const { openConfirmModal } = useConfirmModal();

  const optionalAnchorBridge = options?.optionalAnchorBridge;
  const hasModes = optionalAnchorBridge?.hasModes ?? true;
  const docId = options?.docId ?? doc?.id ?? "";
  const canCreateGuard = useGuard("Doc_Comments_Create", docId);
  const canDeleteGuard = useGuard("Doc_Comments_Delete", docId);
  const canResolveGuard = useGuard("Doc_Comments_Resolve", docId);
  const hasTargetDoc = Boolean(docId);
  const permissions = useMemo(
    () => ({
      canCreate: hasTargetDoc && canCreateGuard,
      canDelete: hasTargetDoc && canDeleteGuard,
      canResolve: hasTargetDoc && canResolveGuard,
    }),
    [canCreateGuard, canDeleteGuard, canResolveGuard, hasTargetDoc],
  );

  const [entity, setEntity] = useState<DocCommentEntity | null>(null);
  const [isMutating, setIsMutating] = useState(false);
  const mutatingRef = useRef(false);
  const [filters, setFilters] = useState<ThreadFilterFlags>({
    showResolved: false,
    onlyMine: false,
    onlyCurrentMode: false,
  });

  useEffect(() => {
    if (!docId) {
      setEntity(null);
      return;
    }
    const ref =
      doc && doc.id === docId
        ? manager.get(doc.virgultumDoc)
        : manager.get(docId);
    const cur = ref.obj;
    setEntity(cur);
    cur.start();
    const stop = panel.watchForPendingComments(cur);
    return () => {
      cur.highlightComment(null);
      stop();
      cur.stop();
      ref.release();
      setEntity(null);
    };
  }, [doc, docId, manager, panel]);

  const createCommentHook = optionalAnchorBridge?.createComment;
  useEffect(() => {
    if (!entity || !createCommentHook) return;
    entity.optionalCreateCommentHook = createCommentHook;
    return () => {
      if (entity.optionalCreateCommentHook === createCommentHook) {
        entity.optionalCreateCommentHook = undefined;
      }
    };
  }, [createCommentHook, entity]);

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
  const loading = useLiveData(entity?.loading$) ?? false;
  const pendingComment = useLiveData(entity?.pendingComment$) ?? null;
  const pendingReply = useLiveData(entity?.pendingReply$) ?? null;
  const editingDraft = useLiveData(entity?.editingDraft$) ?? null;
  const highlightedId = useLiveData(entity?.commentHighlighted$) ?? null;
  const liveMode: DocMode = useLiveData(entity?.docMode$) ?? "page";

  useEffect(() => {
    if (
      !entity ||
      (!pendingComment && !pendingReply && !editingDraft && !highlightedId)
    )
      return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.key !== "Escape") return;
      if (editingDraft) entity.dismissDraftEditing();
      else if (pendingReply) entity.dismissDraftReply();
      else if (pendingComment) entity.dismissDraftComment();
      if (highlightedId) entity.highlightComment(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [editingDraft, entity, highlightedId, pendingComment, pendingReply]);

  const effectiveFilters = useMemo(
    () => (hasModes ? filters : { ...filters, onlyCurrentMode: false }),
    [filters, hasModes],
  );

  const threads = useMemo(
    () =>
      selectVisibleThreads(rawThreads, effectiveFilters, account?.id, liveMode),
    [account?.id, effectiveFilters, liveMode, rawThreads],
  );

  const toggleFilter = useCallback(
    (key: ThreadFilterKey) => setFilters((p) => ({ ...p, [key]: !p[key] })),
    [],
  );

  const runMutation = useCallback(async (work: () => Promise<void> | void) => {
    if (mutatingRef.current) return;
    mutatingRef.current = true;
    setIsMutating(true);
    try {
      await work();
    } finally {
      mutatingRef.current = false;
      setIsMutating(false);
    }
  }, []);

  const actions = useMemo(
    () => ({
      focus: (thread: DocComment) => {
        if (optionalAnchorBridge?.focusThread) {
          optionalAnchorBridge.focusThread(thread);
          entity?.highlightComment(thread.id);
          return;
        }
        const mode = thread.content?.mode;
        if (doc && workbench) {
          workbench.openDoc(
            {
              docId: doc.id,
              mode,
              commentId: thread.id,
              refreshKey: `comment-${Date.now()}`,
            },
            { replaceHistory: true },
          );
        } else if (mode && mode !== liveMode) {
          editor?.setMode(mode);
        }
        entity?.highlightComment(thread.id);
      },
      copyLink: async (thread: DocComment) => {
        if (!docId) return;
        const base = server.baseUrl.endsWith("/")
          ? server.baseUrl
          : `${server.baseUrl}/`;
        const basename = workbench?.basename$.value;
        const basePath = (
          basename && basename !== "/" ? basename : `/workspace/${workspace.id}`
        )
          .replace(/^\/+/, "")
          .replace(/\/+$/, "");
        const url = new URL(`${basePath}/${docId}`, base);
        const q = toDocSearchParams(
          hasModes
            ? {
                mode: thread.content?.mode ?? liveMode,
                commentId: thread.id,
              }
            : {
                commentId: thread.id,
              },
        );
        if (q?.size) {
          url.search = q.toString();
        }
        const copied = await copyTextToClipboard(url.toString());
        if (copied) {
          notify.success({ title: t["Copied link to clipboard"]() });
        }
      },
      reply: async (thread: DocComment, replyTo?: DocCommentReply) => {
        if (!permissions.canCreate || thread.resolved || mutatingRef.current)
          return;
        entity?.dismissDraftEditing();
        await entity?.addReply(thread.id, replyTo);
      },
      edit: async (
        thread: DocComment,
        id: CommentId,
        kind: "comment" | "reply",
        snap: DocSnapshot,
        files: CommentAttachment[],
      ) => {
        if (!permissions.canCreate || thread.resolved || mutatingRef.current)
          return;
        entity?.dismissDraftReply();
        await entity?.startEdit(id, kind, snap, files);
      },
      commitComment: (id: CommentId) =>
        runMutation(() => entity?.commitComment(id)),
      commitReply: (id: CommentId) =>
        runMutation(() => entity?.commitReply(id)),
      commitEditing: () => runMutation(() => entity?.commitEditing()),
      resolve: (id: CommentId, resolved: boolean) => {
        if (!permissions.canResolve) return Promise.resolve();
        return runMutation(() => entity?.resolveComment(id, resolved));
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
        if (!entity || mutatingRef.current) return;
        const isReply = kind === "reply";
        const k = isReply ? "comment.reply" : "comment";
        openConfirmModal({
          title: t[`com.myoxus.${k}.delete.confirm.title`](),
          description: t[`com.myoxus.${k}.delete.confirm.description`](),
          confirmText: t["Delete"](),
          cancelText: t["Cancel"](),
          confirmButtonOptions: { variant: "error" },
          onConfirm: () =>
            runMutation(() =>
              isReply ? entity.deleteReply(id) : entity.deleteComment(id),
            ),
        });
      },
    }),
    [
      doc,
      docId,
      editor,
      entity,
      hasModes,
      liveMode,
      openConfirmModal,
      optionalAnchorBridge,
      permissions.canCreate,
      permissions.canResolve,
      runMutation,
      server.baseUrl,
      t,
      workbench,
      workspace.id,
    ],
  );

  return {
    entity,
    account,
    loading,
    isMutating,
    permissions,
    totalCount: rawThreads.length,
    threads,
    highlightedId,
    pendingComment,
    pendingReply,
    editingDraft,
    hasModes,
    filters: effectiveFilters,
    hasActiveFilter:
      filters.showResolved ||
      filters.onlyMine ||
      (hasModes && filters.onlyCurrentMode),
    toggleFilter,
    actions,
  };
}

export type CommentThreadsController = ReturnType<typeof useCommentThreads>;
