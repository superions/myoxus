import {
  Entity,
  generateFractionalIndexingKeyBetween,
  type LiveData,
} from "@myoxus/infra";

import type { FavoriteSupportTypeUnion } from "../constant";
import type { FavoriteRecord, FavoriteStore } from "../stores/favorite";

export class FavoriteList extends Entity {
  list$ = this.store.watchFavorites();
  sortedList$ = this.list$.map((v) =>
    v.sort((a, b) => (a.index > b.index ? 1 : -1)),
  );
  isLoading$ = this.store.watchIsLoading();
  private readonly isFavoriteSelectors = new Map<string, LiveData<boolean>>();

  constructor(private readonly store: FavoriteStore) {
    super();
  }

  /**
   * get favorite record by type and id
   */
  favorite$(type: FavoriteSupportTypeUnion, id: string) {
    return this.store.watchFavorite(type, id);
  }

  /**
   * Cached boolean favorite selector derived from `list$`.
   * Reusing a stable LiveData reference avoids per-render RxJS re-subscription
   * churn in sidebar trees and list rows.
   */
  isFavorite$(type: FavoriteSupportTypeUnion, id: string) {
    const key = `${type}:${id}`;
    let selector = this.isFavoriteSelectors.get(key);
    if (!selector) {
      selector = this.list$.selector((records) =>
        records.some((record) => record.type === type && record.id === id),
      );
      this.isFavoriteSelectors.set(key, selector);
    }
    return selector;
  }

  add(
    type: FavoriteSupportTypeUnion,
    id: string,
    index: string = this.indexAt("before"),
  ) {
    return this.store.addFavorite(type, id, index);
  }

  toggle(
    type: FavoriteSupportTypeUnion,
    id: string,
    index: string = this.indexAt("before"),
  ) {
    if (this.favorite$(type, id).value) {
      return this.remove(type, id);
    } else {
      return this.add(type, id, index);
    }
  }

  remove(type: FavoriteSupportTypeUnion, id: string) {
    return this.store.removeFavorite(type, id);
  }

  reorder(type: FavoriteSupportTypeUnion, id: string, index: string) {
    return this.store.reorderFavorite(type, id, index);
  }

  indexAt(
    at: "before" | "after",
    targetRecord?: {
      type: FavoriteSupportTypeUnion;
      id: string;
    },
  ) {
    if (!targetRecord) {
      if (at === "before") {
        const first = this.sortedList$.value.at(0);
        return generateFractionalIndexingKeyBetween(null, first?.index || null);
      } else {
        const last = this.sortedList$.value.at(-1);
        return generateFractionalIndexingKeyBetween(last?.index || null, null);
      }
    } else {
      const sortedChildren = this.sortedList$.value;
      const targetIndex = sortedChildren.findIndex(
        (node) =>
          node.id === targetRecord.id && node.type === targetRecord.type,
      );
      if (targetIndex === -1) {
        throw new Error("Target favorite record not found");
      }
      const target = sortedChildren[targetIndex];
      const before: FavoriteRecord | null =
        sortedChildren[targetIndex - 1] || null;
      const after: FavoriteRecord | null =
        sortedChildren[targetIndex + 1] || null;
      if (at === "before") {
        return generateFractionalIndexingKeyBetween(
          before?.index || null,
          target.index,
        );
      } else {
        return generateFractionalIndexingKeyBetween(
          target.index,
          after?.index || null,
        );
      }
    }
  }
}
