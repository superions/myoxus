// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { fuzzyMatchText } from "@myoxus/core/utils/fuzzy-match";

export type OrganizeTreeSortMode =
  "manual" | "name-asc" | "name-desc" | "updated-desc" | "created-desc";

export interface SortableTreeChildMeta {
  readonly id: string;
  readonly isFolder: boolean;
  readonly name: string;
  readonly updatedAt?: number;
  readonly createdAt?: number;
}

/**
 * Sorts folder children according to the selected sidebar sort mode.
 * In `manual` mode the caller's fractional-index order is preserved untouched.
 * In all other modes folders are grouped before non-folder items for clear
 * file-explorer scanning.
 */
export function sortOrganizeItems<T>(
  items: readonly T[],
  mode: OrganizeTreeSortMode,
  getMeta: (item: T) => SortableTreeChildMeta,
): T[] {
  if (mode === "manual" || items.length <= 1) {
    return [...items];
  }
  const decorated = items.map((item, originalIndex) => ({
    item,
    meta: getMeta(item),
    originalIndex,
  }));
  decorated.sort((left, right) => {
    if (left.meta.isFolder !== right.meta.isFolder) {
      return left.meta.isFolder ? -1 : 1;
    }
    if (left.meta.isFolder && right.meta.isFolder) {
      const cmp = left.meta.name.localeCompare(right.meta.name, undefined, {
        numeric: true,
        sensitivity: "base",
      });
      return mode === "name-desc" ? -cmp : cmp;
    }
    switch (mode) {
      case "name-asc":
        return (
          left.meta.name.localeCompare(right.meta.name, undefined, {
            numeric: true,
            sensitivity: "base",
          }) || left.originalIndex - right.originalIndex
        );
      case "name-desc":
        return (
          right.meta.name.localeCompare(left.meta.name, undefined, {
            numeric: true,
            sensitivity: "base",
          }) || left.originalIndex - right.originalIndex
        );
      case "updated-desc":
        return (
          (right.meta.updatedAt ?? 0) - (left.meta.updatedAt ?? 0) ||
          left.meta.name.localeCompare(right.meta.name, undefined, {
            numeric: true,
            sensitivity: "base",
          })
        );
      case "created-desc":
        return (
          (right.meta.createdAt ?? 0) - (left.meta.createdAt ?? 0) ||
          left.meta.name.localeCompare(right.meta.name, undefined, {
            numeric: true,
            sensitivity: "base",
          })
        );
      default:
        return left.originalIndex - right.originalIndex;
    }
  });
  return decorated.map((entry) => entry.item);
}

export interface FolderRowSnapshot {
  readonly id: string;
  readonly parentId: string | null;
  readonly type: string;
  readonly data: string;
  readonly targetWorkspaceId?: string | null;
}

export interface TreeFilterVisibility {
  readonly visibleFolderIds: ReadonlySet<string>;
  readonly directMatchedFolderIds: ReadonlySet<string>;
  readonly matchedNodeIds: ReadonlySet<string>;
}

/**
 * Computes which folders and leaf entries stay visible for a sidebar filter
 * query. A folder stays visible if its own name matches OR any descendant row
 * matches; matching folders also reveal their direct descendants so searching a
 * folder name lets users browse its contents immediately.
 */
export function computeTreeFilterVisibility(
  rows: readonly FolderRowSnapshot[],
  query: string,
  resolveEntryLabel: (row: FolderRowSnapshot) => string,
): TreeFilterVisibility {
  const trimmed = query.trim();
  const visibleFolderIds = new Set<string>();
  const directMatchedFolderIds = new Set<string>();
  const matchedNodeIds = new Set<string>();
  if (!trimmed) {
    return { visibleFolderIds, directMatchedFolderIds, matchedNodeIds };
  }

  const rowById = new Map<string, FolderRowSnapshot>();
  for (const row of rows) {
    rowById.set(row.id, row);
  }

  const markAncestorsVisible = (startParentId: string | null) => {
    let cursor = startParentId;
    const visited = new Set<string>();
    while (cursor && !visited.has(cursor)) {
      visited.add(cursor);
      const parent = rowById.get(cursor);
      if (!parent) break;
      if (parent.type === "folder") {
        visibleFolderIds.add(parent.id);
      }
      cursor = parent.parentId;
    }
  };

  for (const row of rows) {
    if (row.type === "folder") {
      if (fuzzyMatchText(row.data, trimmed).matched) {
        directMatchedFolderIds.add(row.id);
        visibleFolderIds.add(row.id);
        markAncestorsVisible(row.parentId);
      }
    } else if (row.type !== "workspace-root") {
      const label = resolveEntryLabel(row);
      if (label && fuzzyMatchText(label, trimmed).matched) {
        matchedNodeIds.add(row.id);
        markAncestorsVisible(row.parentId);
      }
    }
  }

  // If a folder matched directly, keep its subtree visible so browsing inside it works.
  if (directMatchedFolderIds.size > 0) {
    const hasMatchedAncestor = (startParentId: string | null): boolean => {
      let cursor = startParentId;
      const visited = new Set<string>();
      while (cursor && !visited.has(cursor)) {
        visited.add(cursor);
        if (directMatchedFolderIds.has(cursor)) return true;
        cursor = rowById.get(cursor)?.parentId ?? null;
      }
      return false;
    };
    for (const row of rows) {
      if (hasMatchedAncestor(row.parentId)) {
        if (row.type === "folder") visibleFolderIds.add(row.id);
        else matchedNodeIds.add(row.id);
      }
    }
  }

  return { visibleFolderIds, directMatchedFolderIds, matchedNodeIds };
}
