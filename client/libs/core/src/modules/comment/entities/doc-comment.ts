import { CommentChangeActionType } from "@myoxus/graphql";
import {
  effect,
  Entity,
  fromPromise,
  LiveData,
  onComplete,
  onStart,
} from "@myoxus/infra";
import { track } from "@myoxus/track";
import { commentsInStore } from "@virgultum/editor/inlines/comment";
import type {
  BaseSelection,
  DocSnapshot,
  Store,
} from "@virgultum/editor/store";
import { nanoid } from "nanoid";
import {
  catchError,
  filter,
  first,
  of,
  Subject,
  type Subscription,
  switchMap,
  tap,
  timer,
} from "rxjs";

import { isDocumentNotFoundError } from "../../doc/errors";
import type { DocumentLifecycleStore } from "../../doc/stores/document-lifecycle";
import { type DocDisplayMetaService } from "../../doc-display-meta";
import { GlobalContextService } from "../../global-context";
import type { SnapshotHelper } from "../services/snapshot-helper";
import type {
  CommentAttachment,
  CommentId,
  CreateCommentHook,
  DocComment,
  DocCommentChangeListResult,
  DocCommentContent,
  DocCommentListResult,
  DocCommentReply,
  PendingComment,
  TextDocCommentAnchor,
} from "../types";
import { DocCommentStore } from "./doc-comment-store";
import { findMentions } from "./utils";

type DisposeCallback = () => void;

type EditingDraft = {
  id: CommentId;
  type: "comment" | "reply";
  doc: Store;
  attachments: CommentAttachment[];
};

export class DocCommentEntity extends Entity<{
  docId: string;
}> {
  constructor(
    private readonly snapshotHelper: SnapshotHelper,
    private readonly docDisplayMetaService: DocDisplayMetaService,
    private readonly documentLifecycle: DocumentLifecycleStore,
  ) {
    super();
    this.lifecycleSubscription = this.documentLifecycle
      .state$(this.props.docId)
      .subscribe((state) => {
        if (state !== "available") {
          this.terminal = true;
          this.pausePolling();
          this.comments$.setValue([]);
          this.startCursor = undefined;
          this.loading$.setValue(false);
        } else if (this.terminal) {
          this.terminal = false;
          if (this.activePollingRefs > 0) {
            this.resumePolling();
          }
        }
      });
  }
  private readonly store = this.framework.createEntity(DocCommentStore, {
    docId: this.props.docId,
    getDocMode: () =>
      this.docMode$.value === "edgeless" ? "edgeless" : "page",
    getDocTitle: () => {
      return this.docDisplayMetaService.title$(this.props.docId).value;
    },
  });

  loading$ = new LiveData<boolean>(false);
  comments$ = new LiveData<DocComment[]>([]);

  commentsInEditor$ = new LiveData<string[]>([]);

  // Only one pending comment at a time (for new comments)
  readonly pendingComment$ = new LiveData<PendingComment | null>(null);

  // Only one pending reply at a time
  readonly pendingReply$ = new LiveData<PendingComment | null>(null);

  // Draft state for editing existing comment or reply (only one at a time)
  readonly editingDraft$ = new LiveData<EditingDraft | null>(null);

  private readonly commentAdded$ = new Subject<{
    id: CommentId;
    selections: BaseSelection[];
  }>();
  private readonly commentResolved$ = new Subject<CommentId>();
  private readonly commentDeleted$ = new Subject<CommentId>();
  private readonly requestedHighlight$ = new LiveData<CommentId | null>(null);
  // Inbox links identify the actual reply. The sidebar selects its containing
  // thread, including when the comment list arrives after the navigation.
  readonly commentHighlighted$ = LiveData.computed((get) => {
    const id = get(this.requestedHighlight$);
    if (!id) return null;
    return (
      get(this.comments$).find(
        (comment) =>
          comment.id === id ||
          comment.replies?.some((reply) => reply.id === id),
      )?.id ?? id
    );
  });

  private pollingDisposable?: DisposeCallback;
  private activePollingRefs = 0;
  private lifecycleSubscription?: Subscription;
  private terminal = false;
  private startCursor?: string;

  async addComment(
    selections?: BaseSelection[],
    preview?: string,
    customAnchor?: unknown,
  ): Promise<string> {
    // check if there is a pending comment, reuse it
    let pendingComment = this.pendingComment$.value;
    const doc =
      pendingComment?.doc ?? (await this.snapshotHelper.createStore());
    if (!doc) {
      throw new Error("Failed to create doc");
    }
    const id = nanoid();
    pendingComment = {
      id,
      doc,
      preview,
      selections,
      customAnchor,
      attachments: [],
    };

    // Replace any existing pending comment (only one at a time)
    this.pendingComment$.setValue(pendingComment);
    return id;
  }

  /**
   * Add a reply to a comment.
   * If reply is provided, the content should @mention the user who is replying to
   * (skipping synthetic external Word authors that have no workspace account).
   */
  async addReply(commentId: string, reply?: DocCommentReply): Promise<string> {
    // check if there is a pending reply, reuse it
    let pendingReply = this.pendingReply$.value;
    const doc = pendingReply?.doc ?? (await this.snapshotHelper.createStore());
    if (!doc) {
      throw new Error("Failed to create doc");
    }
    const mention: string | undefined =
      reply && reply.externalAuthor == null ? reply.user.id : undefined;
    if (mention) {
      // insert mention at the end of the paragraph
      const paragraph = doc.getModelsByFlavour("myoxus:paragraph").at(-1);
      if (paragraph) {
        paragraph.text?.insert(" ", paragraph.text.length, {
          mention: {
            member: mention,
          },
        });
      }
    }
    const id = nanoid();
    pendingReply = {
      id,
      doc,
      commentId,
      attachments: [],
    };
    // Replace any existing pending reply (only one at a time)
    this.pendingReply$.setValue(pendingReply);
    return id;
  }

  dismissDraftComment(): void {
    this.pendingComment$.setValue(null);
  }

  dismissDraftReply(): void {
    this.pendingReply$.setValue(null);
  }

  /**
   * Start editing an existing comment or reply.
   * This will dismiss any previous editing draft so that only one can exist.
   */
  async startEdit(
    id: CommentId,
    type: "comment" | "reply",
    snapshot: DocSnapshot,
    attachments: CommentAttachment[],
  ): Promise<void> {
    const doc = await this.snapshotHelper.createStore(snapshot);
    if (!doc) {
      throw new Error("Failed to create doc for editing");
    }
    this.editingDraft$.setValue({ id, type, doc, attachments });
  }

  /** Commit current editing draft (if any) */
  async commitEditing(): Promise<void> {
    const draft = this.editingDraft$.value;
    if (!draft) return;

    const snapshot = this.snapshotHelper.getSnapshot(draft.doc);
    if (!snapshot) {
      throw new Error("Failed to get snapshot");
    }

    if (draft.type === "comment") {
      await this.updateComment(draft.id, {
        snapshot,
        attachments: draft.attachments,
      });
    } else {
      await this.updateReply(draft.id, {
        snapshot,
        attachments: draft.attachments,
      });
    }
    track.$.commentPanel.$.editComment({
      type: draft.type === "comment" ? "root" : "node",
    });
    this.editingDraft$.setValue(null);
    this.revalidate();
  }

  /** Dismiss current editing draft without saving */
  dismissDraftEditing(): void {
    this.editingDraft$.setValue(null);
  }

  get docMode$() {
    return this.framework.get(GlobalContextService).globalContext.docMode.$;
  }

  async createTextDocComment(input: {
    content: DocCommentContent;
    anchor: TextDocCommentAnchor;
    mentions?: string[];
  }): Promise<DocComment> {
    return this.store.createTextDocComment(input);
  }

  async commitComment(
    id: string,
    createCommentOverride?: CreateCommentHook,
  ): Promise<void> {
    const pendingComment = this.pendingComment$.value;
    if (!pendingComment || pendingComment.id !== id) {
      console.warn("Pending comment not found:", id);
      return;
    }
    const { doc, preview, attachments, customAnchor } = pendingComment;
    const snapshot = this.snapshotHelper.getSnapshot(doc);
    if (!snapshot) {
      throw new Error("Failed to get snapshot");
    }
    const mentions = findMentions(snapshot.blocks);
    const createHook = createCommentOverride ?? this.optionalCreateCommentHook;
    const content: DocCommentContent = {
      snapshot,
      preview,
      mode: createHook ? undefined : (this.docMode$.value ?? "page"),
      attachments,
    };
    const comment = createHook
      ? await createHook({
          content,
          mentions,
          customAnchor,
        })
      : await this.store.createComment({
          content,
          mentions,
        });
    const currentComments = this.comments$.value;
    this.comments$.setValue([...currentComments, comment]);
    this.commentAdded$.next({
      id: comment.id,
      selections: pendingComment.selections || [],
    });
    // for block's preview, it will be something like <Paragraph>
    // extract the block type from the preview
    const blockType = preview?.match(/<([^>]+)>/)?.[1];
    track.$.commentPanel.$.createComment({
      type: "root",
      withAttachment: (attachments?.length ?? 0) > 0,
      withMention: mentions.length > 0,
      category: blockType
        ? blockType
        : (this.docMode$.value ?? "page") === "page"
          ? "Page"
          : "Note",
    });
    this.pendingComment$.setValue(null);
    this.revalidate();
  }

  async commitReply(id: string): Promise<void> {
    const pendingReply = this.pendingReply$.value;
    if (!pendingReply || pendingReply.id !== id) {
      console.warn("Pending reply not found:", id);
      return;
    }
    const { doc, attachments } = pendingReply;
    const snapshot = this.snapshotHelper.getSnapshot(doc);
    if (!snapshot) {
      throw new Error("Failed to get snapshot");
    }

    if (!pendingReply.commentId) {
      throw new Error("Pending reply has no commentId");
    }

    const mentions = findMentions(snapshot.blocks);
    const reply = await this.store.createReply(pendingReply.commentId, {
      content: {
        snapshot,
        attachments,
      },
      mentions,
    });
    const currentComments = this.comments$.value;
    const updatedComments = currentComments.map((comment) =>
      comment.id === pendingReply.commentId
        ? { ...comment, replies: [...(comment.replies || []), reply] }
        : comment,
    );
    this.comments$.setValue(updatedComments);
    track.$.commentPanel.$.createComment({
      type: "node",
      withAttachment: (attachments?.length ?? 0) > 0,
      withMention: mentions.length > 0,
      category: (this.docMode$.value ?? "page") === "page" ? "Page" : "Note",
    });
    this.pendingReply$.setValue(null);
    this.revalidate();
  }

  async deleteComment(id: string): Promise<void> {
    await this.store.deleteComment(id);
    const currentComments = this.comments$.value;
    this.comments$.setValue(currentComments.filter((c) => c.id !== id));
    track.$.commentPanel.$.deleteComment({ type: "root" });
    this.commentDeleted$.next(id);
    this.revalidate();
  }

  async deleteReply(replyId: string): Promise<void> {
    await this.store.deleteReply(replyId);
    const currentComments = this.comments$.value;
    const updatedComments = currentComments.map((comment) => {
      return {
        ...comment,
        replies: comment.replies?.filter((r) => r.id !== replyId),
      };
    });
    this.comments$.setValue(updatedComments);
    track.$.commentPanel.$.deleteComment({ type: "node" });
    this.revalidate();
  }

  /**
   * Upload an attachment file for the draft/editing comment/reply.
   * @param file File to upload
   * @returns
   */
  uploadCommentAttachment = async (
    id: string,
    file: File,
    pending: PendingComment | EditingDraft,
  ): Promise<string> => {
    // check if the given pending comment is the same as the current comment or reply
    const isPendingComment = pending.id === this.pendingComment$.value?.id;
    const isPendingReply = pending.id === this.pendingReply$.value?.id;
    const isEditingDraft = pending.id === this.editingDraft$.value?.id;
    if (!isPendingComment && !isPendingReply && !isEditingDraft) {
      throw new Error("Pending comment/reply not found");
    }
    const url = await this.store.uploadCommentAttachment(file);

    // todo: should be immutable
    pending.attachments.push({
      id,
      url,
      filename: file.name,
      mimeType: file.type,
      size: file.size,
    });

    if (isPendingComment) {
      this.pendingComment$.setValue(pending as PendingComment);
    } else if (isPendingReply) {
      this.pendingReply$.setValue(pending as PendingComment);
    } else if (isEditingDraft) {
      this.editingDraft$.setValue(pending as EditingDraft);
    }
    return url;
  };

  async updateComment(id: string, content: DocCommentContent): Promise<void> {
    await this.store.updateComment(id, { content });
    const currentComments = this.comments$.value;
    const updatedComments = currentComments.map((comment) =>
      comment.id === id ? { ...comment, content } : comment,
    );
    this.comments$.setValue(updatedComments);
    this.revalidate();
  }

  async updateReply(id: string, content: DocCommentContent): Promise<void> {
    await this.store.updateReply(id, { content });
    const currentComments = this.comments$.value;
    const updatedComments = currentComments.map((comment) =>
      comment.id === id ? { ...comment, content } : comment,
    );
    this.comments$.setValue(updatedComments);
    this.revalidate();
  }

  updatePendingComment(id: string, patch: Partial<PendingComment>): void {
    const pendingComment = this.pendingComment$.value;
    if (!pendingComment || pendingComment.id !== id) {
      throw new Error("Pending comment not found");
    }
    this.pendingComment$.setValue({ ...pendingComment, ...patch });
  }

  updatePendingReply(id: string, patch: Partial<PendingComment>): void {
    const pendingReply = this.pendingReply$.value;
    if (!pendingReply || pendingReply.id !== id) {
      throw new Error("Pending reply not found");
    }
    this.pendingReply$.setValue({ ...pendingReply, ...patch });
  }

  updateEditingDraft(id: string, patch: Partial<EditingDraft>): void {
    const draft = this.editingDraft$.value;
    if (!draft || draft.id !== id) {
      throw new Error("Editing draft not found");
    }
    this.editingDraft$.setValue({ ...draft, ...patch });
  }

  async resolveComment(id: CommentId, resolved: boolean): Promise<void> {
    try {
      await this.store.resolveComment(id, resolved);

      // Update local state
      const currentComments = this.comments$.value;
      const updatedComments = currentComments.map((comment) =>
        comment.id === id ? { ...comment, resolved } : comment,
      );
      this.comments$.setValue(updatedComments);

      this.commentResolved$.next(id);
      track.$.commentPanel.$.resolveComment({
        type: resolved ? "on" : "off",
      });
      this.revalidate();
    } catch (error) {
      console.error("Failed to resolve comment:", error);
      throw error;
    }
  }

  highlightComment(id: CommentId | null): void {
    this.requestedHighlight$.next(id);
  }

  async getComments(
    type: "resolved" | "unresolved" | "all" = "all",
  ): Promise<CommentId[]> {
    return new Promise<CommentId[]>((resolve) => {
      this.revalidate();
      this.loading$
        .pipe(
          filter((loading) => !loading),
          first(),
        )
        .subscribe(() => {
          resolve(
            this.comments$.value
              .filter((comment) =>
                type === "all"
                  ? true
                  : type === "resolved"
                    ? comment.resolved
                    : !comment.resolved,
              )
              .map((comment) => comment.id),
          );
        });
    });
  }

  onCommentAdded(
    callback: (id: CommentId, selections: BaseSelection[]) => void,
  ): DisposeCallback {
    const subscription = this.commentAdded$.subscribe(({ id, selections }) =>
      callback(id, selections),
    );
    return () => subscription.unsubscribe();
  }

  onCommentResolved(callback: (id: CommentId) => void): DisposeCallback {
    const subscription = this.commentResolved$.subscribe(callback);
    return () => subscription.unsubscribe();
  }

  onCommentDeleted(callback: (id: CommentId) => void): DisposeCallback {
    const subscription = this.commentDeleted$.subscribe(callback);
    return () => subscription.unsubscribe();
  }

  onCommentHighlighted(
    callback: (id: CommentId | null) => void,
  ): DisposeCallback {
    const subscription = this.commentHighlighted$.subscribe(callback);
    return () => subscription.unsubscribe();
  }

  // Start ref-counted polling every 10s so concurrent hosts (e.g. an
  // always-mounted TextDocCommentsSidecard + open CommentSidebar or Split View
  // panes) share one polling loop without one unmount killing live updates.
  start(): void {
    this.activePollingRefs += 1;
    if (this.activePollingRefs === 1 || !this.pollingDisposable) {
      this.resumePolling();
    } else if (this.documentLifecycle.isAvailable(this.props.docId)) {
      this.revalidate();
    }
  }

  private resumePolling(): void {
    this.pausePolling();
    if (!this.documentLifecycle.isAvailable(this.props.docId)) {
      return;
    }

    // Initial load
    this.revalidate();
    this.revalidateCommentsInEditor();

    // Set up polling every 10 seconds
    const polling$ = timer(10000, 10000).pipe(
      switchMap(() => {
        // If we have comments, fetch changes; otherwise fetch all
        if (this.comments$.value.length > 0) {
          return fromPromise(async (attemptSignal) => {
            const res = await this.store.listCommentChanges({
              after: this.startCursor,
              signal: this.documentLifecycle.requestSignal(
                this.props.docId,
                attemptSignal,
              ),
            });
            return res;
          }).pipe(
            tap((result) => {
              if (result) {
                this.handleCommentChanges(result);
                this.startCursor = result.endCursor;
              }
            }),
            catchError((error) => {
              if (this.handleTerminalError(error)) {
                return of(null);
              }
              console.error("Failed to fetch comment changes:", error);
              return of(null);
            }),
          );
        } else {
          return fromPromise(async (attemptSignal) => {
            const allComments: DocComment[] = [];
            let cursor = "";
            let firstResult: DocCommentListResult | null = null;

            // Fetch all pages of comments
            while (true) {
              const result = await this.store.listComments({
                after: cursor,
                signal: this.documentLifecycle.requestSignal(
                  this.props.docId,
                  attemptSignal,
                ),
              });
              if (!firstResult) {
                firstResult = result;
                // Store the startCursor from the first page for future polling
                this.startCursor = result.startCursor;
              }
              allComments.push(...result.comments);
              cursor = result.endCursor;
              if (!result.hasNextPage) {
                break;
              }
            }

            // Update state with all comments
            this.comments$.setValue(allComments);

            return allComments;
          }).pipe(
            tap(() => this.revalidateCommentsInEditor()),
            catchError((error) => {
              if (this.handleTerminalError(error)) {
                return of(null);
              }
              console.error("Failed to fetch comments:", error);
              return of(null);
            }),
          );
        }
      }),
    );

    const subscription = polling$.subscribe();
    this.pollingDisposable = () => subscription.unsubscribe();
  }

  private pausePolling(): void {
    if (this.pollingDisposable) {
      this.pollingDisposable();
      this.pollingDisposable = undefined;
    }
  }

  stop(): void {
    if (this.activePollingRefs > 0) {
      this.activePollingRefs -= 1;
    }
    if (this.activePollingRefs === 0) {
      this.pausePolling();
    }
  }

  private handleCommentChanges(result: DocCommentChangeListResult): void {
    const { changes } = result;
    if (!changes || changes.length === 0) {
      return;
    }

    const currentComments = [...this.comments$.value];
    let commentsUpdated = false;

    for (const change of changes) {
      const { id, action, comment, commentId } = change;

      if (commentId) {
        // This is a reply change - handle separately
        const reply = {
          ...comment,
          id: id,
          commentId: commentId,
        };
        this.handleReplyChange(currentComments, action, reply, commentId);
        commentsUpdated = true;
      } else {
        // This is a top-level comment change
        switch (action) {
          case CommentChangeActionType.Update: {
            // Update existing comment or add new comment if it doesn't exist
            const updateIndex = currentComments.findIndex((c) => c.id === id);
            if (updateIndex !== -1) {
              // Update existing comment while preserving external/Word attribution
              // when edit-history change items omit top-level metadata fields.
              const prev = currentComments[updateIndex]!;
              currentComments[updateIndex] = {
                ...comment,
                externalAuthor: comment.externalAuthor ?? prev.externalAuthor,
                textDocDurableId:
                  comment.textDocDurableId ?? prev.textDocDurableId,
              };
              commentsUpdated = true;
            } else {
              // Add new comment if it doesn't exist (create event)
              currentComments.push(comment);
              commentsUpdated = true;
            }
            break;
          }

          case CommentChangeActionType.Delete: {
            // Remove comment
            const deleteIndex = currentComments.findIndex((c) => c.id === id);
            if (deleteIndex !== -1) {
              currentComments.splice(deleteIndex, 1);
              commentsUpdated = true;
            }
            break;
          }

          default:
            console.warn("Unknown comment change action:", action);
        }
      }
    }

    // Update the comments list if any changes were made
    if (commentsUpdated) {
      this.comments$.setValue(currentComments);
    }
  }

  private handleReplyChange(
    currentComments: DocComment[],
    action: CommentChangeActionType,
    reply: DocCommentReply,
    parentCommentId: string,
  ): void {
    const parentIndex = currentComments.findIndex(
      (c) => c.id === parentCommentId,
    );
    if (parentIndex === -1) {
      console.warn("Parent comment not found for reply:", parentCommentId);
      return;
    }

    const parentComment = currentComments[parentIndex];
    const replies = [...(parentComment.replies || [])];

    switch (action) {
      case CommentChangeActionType.Update: {
        // Update existing reply or add new reply if it doesn't exist
        const updateIndex = replies.findIndex((r) => r.id === reply.id);
        if (updateIndex !== -1) {
          // Update existing reply while preserving external/Word attribution.
          const prevReply = replies[updateIndex]!;
          replies[updateIndex] = {
            ...reply,
            externalAuthor: reply.externalAuthor ?? prevReply.externalAuthor,
            textDocDurableId:
              reply.textDocDurableId ?? prevReply.textDocDurableId,
          };
          currentComments[parentIndex] = { ...parentComment, replies };
        } else {
          // Add new reply if it doesn't exist (create event)
          replies.push(reply);
          currentComments[parentIndex] = { ...parentComment, replies };
        }
        break;
      }

      case CommentChangeActionType.Delete: {
        // Remove reply
        const deleteIndex = replies.findIndex((r) => r.id === reply.id);
        if (deleteIndex !== -1) {
          replies.splice(deleteIndex, 1);
          currentComments[parentIndex] = { ...parentComment, replies };
        }
        break;
      }

      default:
        console.warn("Unknown reply change action:", action);
    }
  }

  revalidate = effect(
    switchMap(() => {
      return fromPromise(async (attemptSignal) => {
        const allComments: DocComment[] = [];
        let cursor = "";
        let firstResult: DocCommentListResult | null = null;
        this.revalidateCommentsInEditor();
        // Fetch all pages of comments
        while (true) {
          const result = await this.store.listComments({
            after: cursor,
            signal: this.documentLifecycle.requestSignal(
              this.props.docId,
              attemptSignal,
            ),
          });
          if (!firstResult) {
            firstResult = result;
            // Store the startCursor from the first page for polling
            this.startCursor = result.startCursor;
          }
          allComments.push(...result.comments);
          cursor = result.endCursor;
          if (!result.hasNextPage) {
            break;
          }
        }

        return allComments;
      }).pipe(
        tap((allComments) => {
          this.revalidateCommentsInEditor();
          // Update state with all comments
          this.comments$.setValue(allComments);
        }),
        onStart(() => this.loading$.setValue(true)),
        onComplete(() => this.loading$.setValue(false)),
        catchError((error) => {
          if (this.handleTerminalError(error)) {
            return of([]);
          }
          console.error("Failed to fetch comments:", error);
          this.loading$.setValue(false);
          return of([]);
        }),
      );
    }),
  );

  private readonly revalidateCommentsInEditor = () => {
    this.commentsInEditor$.setValue(
      this.documentStore ? commentsInStore(this.documentStore) : [],
    );
  };

  private handleTerminalError(error: unknown): boolean {
    if (isDocumentNotFoundError(error)) {
      this.documentLifecycle.markNotFound(this.props.docId);
    }
    return !this.documentLifecycle.isAvailable(this.props.docId);
  }

  documentStore?: Store;
  optionalCreateCommentHook?: CreateCommentHook;

  override dispose(): void {
    this.activePollingRefs = 0;
    this.pausePolling();
    this.revalidate.unsubscribe();
    this.lifecycleSubscription?.unsubscribe();
    this.commentAdded$.complete();
    this.commentResolved$.complete();
    this.commentDeleted$.complete();
    this.commentHighlighted$.complete();
    super.dispose();
  }
}
