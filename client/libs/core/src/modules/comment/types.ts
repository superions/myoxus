import type { CommentChangeActionType, PublicUserType } from "@myoxus/graphql";
import type { DocMode } from "@virgultum/editor/model";
import type {
  BaseSelection,
  DocSnapshot,
  Store,
} from "@virgultum/editor/store";

export type CommentId = string;

export type CommentAttachment = {
  id: string;
  url?: string; // attachment may not be uploaded yet
  filename?: string;
  mimeType?: string;
  size?: number; // in bytes
};

export interface ExternalCommentAuthor {
  name: string;
  initials?: string | null;
  email?: string | null;
  source?: string | null;
}

export interface TextDocCommentAnchor {
  readonly storyId: string;
  readonly paraId: string;
  readonly startRelPos: number;
  readonly endRelPos: number;
  readonly quote?: string;
}

export interface BaseComment {
  id: CommentId;
  content?: DocCommentContent;
  createdAt: number;
  updatedAt: number;
  user: PublicUserType;
  externalAuthor?: ExternalCommentAuthor | null;
  textDocDurableId?: string | null;
}

export interface DocComment extends BaseComment {
  resolved: boolean;
  mentions: string[];
  replies?: DocCommentReply[];
}

export type PendingComment = {
  id: CommentId;
  doc: Store;
  preview?: string;
  selections?: BaseSelection[];
  customAnchor?: unknown;
  commentId?: CommentId; // only for replies, points to the parent comment
  attachments: CommentAttachment[];
};

export interface CreateCommentHookInput {
  content: DocCommentContent;
  mentions: string[];
  customAnchor?: unknown;
}

export type CreateCommentHook = (
  input: CreateCommentHookInput,
) => Promise<DocComment>;

export interface CommentAnchorBridge {
  focusThread?: (thread: DocComment) => void;
  createComment?: CreateCommentHook;
  hasModes?: boolean;
}

export interface DocCommentReply extends BaseComment {
  commentId: CommentId;
  mentions: string[];
}

export type DocCommentContent = {
  snapshot: DocSnapshot; // virgultum snapshot
  attachments?: CommentAttachment[];
  mode?: DocMode;
  preview?: string; // text preview of the target
};

export interface DocCommentListResult {
  comments: DocComment[];
  hasNextPage: boolean;
  startCursor: string;
  endCursor: string;
}

export interface DocCommentChange {
  action: CommentChangeActionType;
  comment: DocComment;
  id: CommentId; // the id of the comment or reply
  commentId?: CommentId; // a change with comment id is a reply
}

export type DocCommentChangeListResult = {
  changes: DocCommentChange[];
  startCursor: string;
  endCursor: string;
  hasNextPage: boolean;
};
