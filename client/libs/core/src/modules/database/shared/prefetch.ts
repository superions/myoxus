// SPDX-License-Identifier: AGPL-3.0-or-later

import { GraphQLService } from "@myoxus/core/modules/server/services/graphql";
import {
  DatabaseInventorySort,
  DatabaseViewKind,
  databaseEffectiveViewStateQuery,
  databaseRowsQuery,
  databaseSchemaQuery,
  databaseViewQuery,
  databaseViewsQuery,
  databasesQuery,
  type GraphQLQuery,
  type QueryOptions,
} from "@myoxus/graphql";
import { useService } from "@myoxus/infra";
import { useCallback, useMemo } from "react";
import { unstable_serialize, useSWRConfig } from "swr";

import { WORKSPACE_DATABASE_PAGE_SIZE } from "../model";
import type { DatabaseView } from "../types";

const PREFETCH_COOLDOWN_MS = 5_000;

interface CachePrefetchState {
  inFlight: Set<string>;
  lastAttemptAt: Map<string, number>;
}

// Track deduplication and short cooldowns per SWR cache instance so isolated
// providers (including tests) never leak prefetch state across boundaries.
const prefetchStateByCache = new WeakMap<object, CachePrefetchState>();

function getCachePrefetchState(cache: object): CachePrefetchState {
  let state = prefetchStateByCache.get(cache);
  if (!state) {
    state = { inFlight: new Set(), lastAttemptAt: new Map() };
    prefetchStateByCache.set(cache, state);
  }
  return state;
}

function isScheduleViewKind(viewKind: DatabaseViewKind) {
  return (
    viewKind === DatabaseViewKind.Calendar ||
    viewKind === DatabaseViewKind.Gantt ||
    viewKind === DatabaseViewKind.Timeline
  );
}

/**
 * Returns SWR-cache-aware prefetchers targeting the active `<SWRConfig>`
 * provider's `["cloud", query.id, variables]` keys used by `useQuery`.
 * Errors are swallowed silently so failures surface only through the real page
 * error boundary on explicit navigation.
 */
export function useDatabasePrefetch() {
  const { cache, mutate } = useSWRConfig();
  const graphqlService = useService(GraphQLService);

  const warmQuery = useCallback(
    <Query extends GraphQLQuery>(options: QueryOptions<Query>) => {
      const key = ["cloud", options.query.id, options.variables] as const;
      const serialized = unstable_serialize(key);
      if (cache.get(serialized)?.data !== undefined) return;

      const state = getCachePrefetchState(cache);
      if (state.inFlight.has(serialized)) return;

      const now = Date.now();
      const previousAttempt = state.lastAttemptAt.get(serialized);
      if (
        previousAttempt !== undefined &&
        now - previousAttempt < PREFETCH_COOLDOWN_MS
      ) {
        return;
      }

      state.inFlight.add(serialized);
      state.lastAttemptAt.set(serialized, now);

      void (async () => {
        try {
          const data = await graphqlService.gql(options);
          // Populate the active SWR cache without triggering a duplicate fetch.
          await mutate(key, data, { revalidate: false });
        } catch {
          // Keep prefetch failures silent; real navigation surfaces errors.
        } finally {
          state.inFlight.delete(serialized);
        }
      })();
    },
    [cache, graphqlService, mutate],
  );

  const prefetchDatabaseView = useCallback(
    (
      workspaceId: string,
      databaseId: string,
      view: Pick<DatabaseView, "id" | "viewKind">,
    ) => {
      if (!workspaceId || !databaseId || !view.id) return;
      warmQuery({
        query: databaseViewQuery,
        variables: { workspaceId, databaseId, viewId: view.id },
      });
      warmQuery({
        query: databaseEffectiveViewStateQuery,
        variables: { workspaceId, databaseId, viewId: view.id },
      });
      if (!isScheduleViewKind(view.viewKind)) {
        warmQuery({
          query: databaseRowsQuery,
          variables: {
            workspaceId,
            databaseId,
            first: WORKSPACE_DATABASE_PAGE_SIZE,
            offset: 0,
            search: null,
            scheduleWindow: null,
            viewId: view.id,
          },
        });
      }
    },
    [warmQuery],
  );

  const prefetchDatabaseDetail = useCallback(
    (workspaceId: string, databaseId: string) => {
      if (!workspaceId || !databaseId) return;
      warmQuery({
        query: databaseSchemaQuery,
        variables: { workspaceId, databaseId },
      });
      warmQuery({
        query: databaseViewsQuery,
        variables: { workspaceId, databaseId },
      });
    },
    [warmQuery],
  );

  const prefetchDatabaseInventory = useCallback(
    (workspaceId: string) => {
      if (!workspaceId) return;
      warmQuery({
        query: databasesQuery,
        variables: {
          workspaceId,
          first: WORKSPACE_DATABASE_PAGE_SIZE,
          offset: 0,
          search: undefined,
          profileKind: undefined,
          databaseIds: undefined,
          sort: DatabaseInventorySort.UpdatedDesc,
        },
      });
    },
    [warmQuery],
  );

  return useMemo(
    () => ({
      prefetchDatabaseDetail,
      prefetchDatabaseInventory,
      prefetchDatabaseView,
    }),
    [prefetchDatabaseDetail, prefetchDatabaseInventory, prefetchDatabaseView],
  );
}
