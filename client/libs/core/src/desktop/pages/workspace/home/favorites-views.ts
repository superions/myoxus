// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { FavoriteSupportTypeUnion } from "@myoxus/core/modules/favorite";
import type { WorkspaceDashboardFavoritesSort } from "@myoxus/core/modules/server";

export interface DashboardFavoriteEntry {
  readonly id: string;
  readonly index: string;
  readonly type: FavoriteSupportTypeUnion;
}

export interface DashboardFavoriteDocSource {
  readonly id: string;
  readonly title: string;
  readonly trash: boolean;
  readonly createDate?: number;
  readonly updatedDate?: number;
}

export interface DashboardFavoriteDatabaseSource {
  readonly id: string;
  readonly title: string;
  readonly updatedAt?: string;
}

export interface DashboardFavoriteCollectionSource {
  readonly id: string;
  readonly name: string;
}

export interface DashboardFavoriteTagSource {
  readonly id: string;
  readonly name: string;
  readonly archived?: boolean;
  readonly updatedDate?: Date | number;
}

export interface DashboardFavoriteFolderSource {
  readonly id: string;
  readonly name: string;
}

export interface DashboardFavoriteSources {
  readonly docs: ReadonlyMap<string, DashboardFavoriteDocSource>;
  readonly databases: ReadonlyMap<string, DashboardFavoriteDatabaseSource>;
  readonly collections: ReadonlyMap<string, DashboardFavoriteCollectionSource>;
  readonly tags: ReadonlyMap<string, DashboardFavoriteTagSource>;
  readonly folders: ReadonlyMap<string, DashboardFavoriteFolderSource>;
}

export interface DashboardFavoriteItem {
  readonly id: string;
  readonly type: FavoriteSupportTypeUnion;
  readonly title: string;
  readonly route: string;
  readonly favoriteIndex: string;
  readonly timestamp: number | null;
}

function normalizeTimestamp(
  value: Date | number | string | undefined,
): number | null {
  if (value == null) return null;
  if (value instanceof Date) {
    const ms = value.getTime();
    return Number.isFinite(ms) ? ms : null;
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : null;
  }
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
}

function compareStringOrder(left: string, right: string): number {
  if (left < right) return -1;
  if (left > right) return 1;
  return 0;
}

function compareByIdentity(
  left: DashboardFavoriteItem,
  right: DashboardFavoriteItem,
): number {
  return (
    compareStringOrder(left.type, right.type) ||
    compareStringOrder(left.id, right.id)
  );
}

/**
 * Pure projection and deterministic 4-mode comparator for Workspace Home
 * Favorites. Resolves personal workspace favorites across documents, databases,
 * collections, tags, and folders while excluding trashed documents and archived
 * tags.
 */
export function projectDashboardFavorites(
  favorites: readonly DashboardFavoriteEntry[],
  sources: DashboardFavoriteSources,
  {
    locale,
    sort,
    untitled,
  }: {
    locale?: string;
    sort: WorkspaceDashboardFavoritesSort;
    untitled: string;
  },
): DashboardFavoriteItem[] {
  const items: DashboardFavoriteItem[] = [];

  for (const favorite of favorites) {
    if (favorite.type === "doc") {
      const doc = sources.docs.get(favorite.id);
      if (!doc || doc.trash) continue;
      items.push({
        favoriteIndex: favorite.index,
        id: doc.id,
        route: `/${encodeURIComponent(doc.id)}`,
        timestamp: normalizeTimestamp(doc.updatedDate ?? doc.createDate),
        title: doc.title.trim() || untitled,
        type: "doc",
      });
    } else if (favorite.type === "database") {
      const database = sources.databases.get(favorite.id);
      if (!database) continue;
      items.push({
        favoriteIndex: favorite.index,
        id: database.id,
        route: `/databases/${encodeURIComponent(database.id)}`,
        timestamp: normalizeTimestamp(database.updatedAt),
        title: database.title.trim() || untitled,
        type: "database",
      });
    } else if (favorite.type === "collection") {
      const collection = sources.collections.get(favorite.id);
      if (!collection) continue;
      const search = new URLSearchParams({ collection: collection.id });
      items.push({
        favoriteIndex: favorite.index,
        id: collection.id,
        route: `/all?${search.toString()}`,
        timestamp: null,
        title: collection.name.trim() || untitled,
        type: "collection",
      });
    } else if (favorite.type === "tag") {
      const tag = sources.tags.get(favorite.id);
      if (!tag || tag.archived) continue;
      items.push({
        favoriteIndex: favorite.index,
        id: tag.id,
        route: `/tag/${encodeURIComponent(tag.id)}`,
        timestamp: normalizeTimestamp(tag.updatedDate),
        title: tag.name.trim() || untitled,
        type: "tag",
      });
    } else if (favorite.type === "folder") {
      const folder = sources.folders.get(favorite.id);
      if (!folder) continue;
      const search = new URLSearchParams({ folder: folder.id });
      items.push({
        favoriteIndex: favorite.index,
        id: folder.id,
        route: `/overview?${search.toString()}`,
        timestamp: null,
        title: folder.name.trim() || untitled,
        type: "folder",
      });
    }
  }

  if (sort === "title-asc" || sort === "title-desc") {
    const collator = new Intl.Collator(locale, {
      numeric: true,
      sensitivity: "base",
    });
    const direction = sort === "title-asc" ? 1 : -1;
    return items.sort(
      (left, right) =>
        direction *
        (collator.compare(left.title, right.title) ||
          compareByIdentity(left, right)),
    );
  }

  const newest = sort === "newest";
  return items.sort((left, right) => {
    const leftHasTime = left.timestamp != null;
    const rightHasTime = right.timestamp != null;
    if (leftHasTime !== rightHasTime) {
      return leftHasTime ? -1 : 1;
    }
    if (leftHasTime && rightHasTime && left.timestamp !== right.timestamp) {
      return newest
        ? right.timestamp! - left.timestamp!
        : left.timestamp! - right.timestamp!;
    }
    const indexOrder = compareStringOrder(
      left.favoriteIndex,
      right.favoriteIndex,
    );
    if (indexOrder !== 0) {
      return newest ? indexOrder : -indexOrder;
    }
    const identityOrder = compareByIdentity(left, right);
    return newest ? identityOrder : -identityOrder;
  });
}
