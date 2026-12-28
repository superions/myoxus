// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Shared typed GraphQL client helpers for server-owned document review
 * discovery and pre-flight diagnostics (`DRV10-03`+).
 *
 * Every helper verifies that the returned session user and workspace still
 * match the caller's bound identity before exposing payload data.
 */
import type { Server } from "@myoxus/core/modules/server/entities/server";
import {
  documentReviewPreflightQuery,
  documentReviewsForDocumentQuery,
  documentReviewsQuery,
  type DocumentReviewConnectionFragmentFragment,
  type DocumentReviewListFilterInput,
  type DocumentReviewPreflightFragmentFragment,
} from "@myoxus/graphql";

export interface DocumentReviewClientOwner {
  server: Server;
  accountId: string;
  workspaceId: string;
}

function assertWorkspaceResponse<T extends { id: string }>(
  owner: DocumentReviewClientOwner,
  currentUserId: string | null | undefined,
  workspace: T | null | undefined,
): T {
  if (
    !workspace ||
    currentUserId !== owner.accountId ||
    workspace.id !== owner.workspaceId
  ) {
    throw new Error("Review owner unavailable");
  }
  return workspace;
}

export async function fetchDocumentReviewPreflight(
  owner: DocumentReviewClientOwner,
  docId: string,
  reviewerId?: string | null,
): Promise<DocumentReviewPreflightFragmentFragment> {
  const response = await owner.server.gql({
    query: documentReviewPreflightQuery,
    variables: {
      workspaceId: owner.workspaceId,
      docId,
      reviewerId: reviewerId ?? null,
    },
  });
  return assertWorkspaceResponse(
    owner,
    response.currentUser?.id,
    response.workspace,
  ).documentReviewPreflight;
}

export async function fetchDocumentReviewsForDocument(
  owner: DocumentReviewClientOwner,
  docId: string,
  options?: { limit?: number; offset?: number },
): Promise<DocumentReviewConnectionFragmentFragment> {
  const response = await owner.server.gql({
    query: documentReviewsForDocumentQuery,
    variables: {
      workspaceId: owner.workspaceId,
      docId,
      limit: options?.limit ?? null,
      offset: options?.offset ?? null,
    },
  });
  return assertWorkspaceResponse(
    owner,
    response.currentUser?.id,
    response.workspace,
  ).documentReviewsForDocument;
}

export async function fetchDocumentReviews(
  owner: DocumentReviewClientOwner,
  filter?: DocumentReviewListFilterInput | null,
  options?: { limit?: number; offset?: number },
): Promise<DocumentReviewConnectionFragmentFragment> {
  const response = await owner.server.gql({
    query: documentReviewsQuery,
    variables: {
      workspaceId: owner.workspaceId,
      filter: filter ?? null,
      limit: options?.limit ?? null,
      offset: options?.offset ?? null,
    },
  });
  return assertWorkspaceResponse(
    owner,
    response.currentUser?.id,
    response.workspace,
  ).documentReviews;
}

type DocumentReviewChangeListener = (event: {
  workspaceId: string;
  docExternalId?: string;
}) => void;

const reviewChangeListeners = new Set<DocumentReviewChangeListener>();

/** Notify document-scoped review surfaces (banner, DocInfo panel, sidebar card) after review mutations. */
export function notifyDocumentReviewsChanged(
  workspaceId: string,
  docExternalId?: string,
) {
  for (const listener of reviewChangeListeners) {
    listener({ workspaceId, docExternalId });
  }
}

export function subscribeDocumentReviewsChanged(
  listener: DocumentReviewChangeListener,
): () => void {
  reviewChangeListeners.add(listener);
  return () => {
    reviewChangeListeners.delete(listener);
  };
}
