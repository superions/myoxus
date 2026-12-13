// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  WorkspaceContentResourceKindType,
  type WorkspaceOverviewQuery,
} from "@myoxus/graphql";
import type { Doc as YDoc } from "yjs";

const WORKSPACE_ROOT_TYPE = "workspace-root";

export type LocalOverviewFolderRow = {
  id: string;
  parentId: string | null;
  type: string;
  data: string;
  index?: string;
  targetWorkspaceId?: string | null;
  overviewDocId?: string | null;
};

export type LocalOverviewDocMeta = {
  id: string;
  title: string;
  createdAt?: number;
  updatedAt?: number;
  trash?: boolean;
  docKind: string;
};

export type OverviewPageData = NonNullable<
  NonNullable<WorkspaceOverviewQuery["workspace"]>["overview"]
>;

/** Read `rootOverviewDocId` from `workspace.rootYDoc.getMap("meta")`. */
export function readRootOverviewDocId(rootYDoc: YDoc): string | null {
  const value = rootYDoc.getMap("meta").get("rootOverviewDocId");
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

/** Write or clear `rootOverviewDocId` on `workspace.rootYDoc.getMap("meta")` (Local Electron only). */
export function writeLocalRootOverviewDocId(
  rootYDoc: YDoc,
  docId: string | null,
): void {
  rootYDoc.transact(() => {
    const meta = rootYDoc.getMap("meta");
    if (docId) {
      meta.set("rootOverviewDocId", docId);
    } else {
      meta.delete("rootOverviewDocId");
    }
  });
}

/**
 * Pure local resolver for workspace/folder overview pages over `FolderStore`
 * rows, `rootOverviewDocId`, and local document metadata.
 *
 * Used for Local Electron workspaces (`flavour === "local"`) and as the
 * Cloud-Offline fallback when the GraphQL overview endpoint is unreachable.
 *
 * Returns `null` when a requested `folderId` does not resolve to a live folder
 * (or structural workspace root) after `FolderStore` hydration.
 */
export function resolveLocalFolderOverview({
  workspaceId,
  folderId,
  rows,
  rootOverviewDocId,
  docs,
  canEditOverview,
  offset = 0,
  limit = 50,
}: {
  workspaceId: string;
  folderId: string | null;
  rows: readonly LocalOverviewFolderRow[];
  rootOverviewDocId: string | null;
  docs: readonly LocalOverviewDocMeta[];
  canEditOverview: boolean;
  offset?: number;
  limit?: number;
}): OverviewPageData | null {
  const byId = new Map<string, LocalOverviewFolderRow>();
  let structuralRootId: string | null = null;
  for (const row of rows) {
    byId.set(row.id, row);
    if (
      row.type === WORKSPACE_ROOT_TYPE &&
      !row.parentId &&
      !structuralRootId
    ) {
      structuralRootId = row.id;
    }
  }

  // Canonicalize an Extract-retained structural `workspace-root` folder ID to root scope.
  const effectiveFolderId =
    folderId && folderId === structuralRootId ? null : folderId;

  let currentFolder: { id: string; name: string } | null = null;
  const breadcrumbs: Array<{ id: string; name: string }> = [];
  let overviewDocId: string | null = rootOverviewDocId;

  if (effectiveFolderId !== null) {
    const target = byId.get(effectiveFolderId);
    if (!target || target.type !== "folder") {
      return null;
    }
    currentFolder = { id: target.id, name: target.data };
    overviewDocId =
      typeof target.overviewDocId === "string" &&
      target.overviewDocId.trim().length > 0
        ? target.overviewDocId
        : null;

    // Walk ancestors with an explicit cycle guard, stopping at `workspace-root` or root.
    const visited = new Set<string>();
    let cursor: string | null = target.id;
    while (cursor) {
      if (visited.has(cursor)) {
        break;
      }
      visited.add(cursor);
      const node = byId.get(cursor);
      if (!node || node.type === WORKSPACE_ROOT_TYPE) {
        break;
      }
      if (node.type !== "folder") {
        break;
      }
      breadcrumbs.unshift({ id: node.id, name: node.data });
      cursor = node.parentId ?? null;
    }
  }

  const childParentId =
    effectiveFolderId !== null ? effectiveFolderId : structuralRootId;
  const children = rows
    .filter(
      (row) =>
        row.type === "folder" && (row.parentId ?? null) === childParentId,
    )
    .sort((left, right) => {
      const idx = (left.index ?? "").localeCompare(right.index ?? "");
      if (idx !== 0) return idx;
      return (
        left.data.localeCompare(right.data) || left.id.localeCompare(right.id)
      );
    })
    .map((row) => ({ id: row.id, name: row.data }));

  const docsById = new Map<string, LocalOverviewDocMeta>();
  for (const doc of docs) {
    docsById.set(doc.id, doc);
  }

  let introduction: OverviewPageData["introduction"] = null;
  if (overviewDocId) {
    const meta = docsById.get(overviewDocId);
    if (!meta || !meta.trash) {
      introduction = {
        resource: {
          workspaceId,
          kind: WorkspaceContentResourceKindType.Document,
          id: overviewDocId,
        },
        title: meta?.title ?? "",
        updatedAt: meta?.updatedAt
          ? new Date(meta.updatedAt).toISOString()
          : new Date(0).toISOString(),
        canEdit: canEditOverview,
        published: false,
      };
    }
  }

  let eligibleDocs: LocalOverviewDocMeta[];
  if (effectiveFolderId !== null) {
    const linkedDocIds = new Set<string>();
    for (const row of rows) {
      if (
        row.type === "doc" &&
        row.parentId === effectiveFolderId &&
        (!row.targetWorkspaceId || row.targetWorkspaceId === workspaceId) &&
        row.data
      ) {
        linkedDocIds.add(row.data);
      }
    }
    eligibleDocs = Array.from(linkedDocIds)
      .map((id) => docsById.get(id))
      .filter((doc): doc is LocalOverviewDocMeta =>
        Boolean(doc && !doc.trash && doc.docKind === "content"),
      );
  } else {
    eligibleDocs = docs.filter(
      (doc) => !doc.trash && doc.docKind === "content",
    );
  }

  eligibleDocs.sort((left, right) => {
    const titleCmp = (left.title || "").localeCompare(right.title || "");
    if (titleCmp !== 0) return titleCmp;
    return left.id.localeCompare(right.id);
  });

  const safeLimit = Math.max(1, Math.min(limit, 50));
  const safeOffset = offset >= 0 && offset < eligibleDocs.length ? offset : 0;
  const slice = eligibleDocs.slice(safeOffset, safeOffset + safeLimit);

  return {
    folder: currentFolder,
    breadcrumbs,
    children,
    introduction,
    introductionUnavailable: false,
    incomplete: false,
    registerPresentation: null,
    documentCount: eligibleDocs.length,
    limit: safeLimit,
    offset: safeOffset,
    hasMore: safeOffset + slice.length < eligibleDocs.length,
    documents: slice.map((doc) => ({
      resource: {
        workspaceId,
        kind: WorkspaceContentResourceKindType.Document,
        id: doc.id,
      },
      title: doc.title,
      updatedAt: doc.updatedAt
        ? new Date(doc.updatedAt).toISOString()
        : new Date(0).toISOString(),
      createdAt: doc.createdAt ? new Date(doc.createdAt).toISOString() : null,
      createdByName: null,
      canEdit: canEditOverview,
      tags: [],
      metadata: null,
      metadataLabels: null,
    })),
  };
}

/**
 * Find the `/overview` route path that owns an `overview` document ID,
 * returning `/overview?folder=<id>` when bound to a live folder row or
 * `/overview` when bound to the workspace root (or fallback).
 */
export function resolveOverviewRouteForDocId(
  docId: string,
  rows: readonly LocalOverviewFolderRow[],
): string {
  for (const row of rows) {
    if (row.type === "folder" && row.overviewDocId === docId) {
      return `/overview?${new URLSearchParams({ folder: row.id }).toString()}`;
    }
  }
  return "/overview";
}
