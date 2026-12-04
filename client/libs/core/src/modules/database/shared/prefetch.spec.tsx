// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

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
} from "@myoxus/graphql";
import { Framework, FrameworkRoot } from "@myoxus/infra";
import { cleanup, render, waitFor } from "@testing-library/react";
import { SWRConfig, unstable_serialize } from "swr";
import { afterEach, describe, expect, test, vi } from "vitest";

import { WORKSPACE_DATABASE_PAGE_SIZE } from "../model";
import { useDatabasePrefetch } from "./prefetch";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function renderPrefetchHarness(
  gql: (options: {
    query: { id: string };
    variables?: unknown;
  }) => Promise<unknown>,
  cache = new Map(),
) {
  let api!: ReturnType<typeof useDatabasePrefetch>;
  const framework = new Framework();
  framework.service(GraphQLService, { gql } as unknown as GraphQLService);

  function Probe() {
    api = useDatabasePrefetch();
    return null;
  }

  render(
    <SWRConfig value={{ provider: () => cache, dedupingInterval: 0 }}>
      <FrameworkRoot framework={framework.provider()}>
        <Probe />
      </FrameworkRoot>
    </SWRConfig>,
  );

  return { api, cache };
}

describe("useDatabasePrefetch", () => {
  test("warms exact SWR cache keys for views, details, and inventory while skipping schedule rows", async () => {
    const gql = vi.fn(async (options: { query: { id: string } }) => ({
      warmed: options.query.id,
    }));
    const { api, cache } = renderPrefetchHarness(gql);

    api.prefetchDatabaseView("ws-1", "db-1", {
      id: "view-table",
      viewKind: DatabaseViewKind.Table,
    });
    api.prefetchDatabaseView("ws-1", "db-1", {
      id: "view-calendar",
      viewKind: DatabaseViewKind.Calendar,
    });
    api.prefetchDatabaseDetail("ws-1", "db-1");
    api.prefetchDatabaseInventory("ws-1");

    await waitFor(() => expect(gql).toHaveBeenCalledTimes(8));

    expect(
      cache.get(
        unstable_serialize([
          "cloud",
          databaseViewQuery.id,
          { workspaceId: "ws-1", databaseId: "db-1", viewId: "view-table" },
        ]),
      )?.data,
    ).toEqual({ warmed: databaseViewQuery.id });
    expect(
      cache.get(
        unstable_serialize([
          "cloud",
          databaseEffectiveViewStateQuery.id,
          { workspaceId: "ws-1", databaseId: "db-1", viewId: "view-table" },
        ]),
      )?.data,
    ).toEqual({ warmed: databaseEffectiveViewStateQuery.id });
    expect(
      cache.get(
        unstable_serialize([
          "cloud",
          databaseRowsQuery.id,
          {
            workspaceId: "ws-1",
            databaseId: "db-1",
            first: WORKSPACE_DATABASE_PAGE_SIZE,
            offset: 0,
            search: null,
            scheduleWindow: null,
            viewId: "view-table",
          },
        ]),
      )?.data,
    ).toEqual({ warmed: databaseRowsQuery.id });
    expect(
      cache.get(
        unstable_serialize([
          "cloud",
          databaseRowsQuery.id,
          {
            workspaceId: "ws-1",
            databaseId: "db-1",
            first: WORKSPACE_DATABASE_PAGE_SIZE,
            offset: 0,
            search: null,
            scheduleWindow: null,
            viewId: "view-calendar",
          },
        ]),
      ),
    ).toBeUndefined();
    expect(
      cache.get(
        unstable_serialize([
          "cloud",
          databaseSchemaQuery.id,
          { workspaceId: "ws-1", databaseId: "db-1" },
        ]),
      )?.data,
    ).toEqual({ warmed: databaseSchemaQuery.id });
    expect(
      cache.get(
        unstable_serialize([
          "cloud",
          databaseViewsQuery.id,
          { workspaceId: "ws-1", databaseId: "db-1" },
        ]),
      )?.data,
    ).toEqual({ warmed: databaseViewsQuery.id });
    expect(
      cache.get(
        unstable_serialize([
          "cloud",
          databasesQuery.id,
          {
            workspaceId: "ws-1",
            first: WORKSPACE_DATABASE_PAGE_SIZE,
            offset: 0,
            search: undefined,
            profileKind: undefined,
            databaseIds: undefined,
            sort: DatabaseInventorySort.UpdatedDesc,
          },
        ]),
      )?.data,
    ).toEqual({ warmed: databasesQuery.id });
  });

  test("deduplicates in-flight and warm cache entries and swallows prefetch errors silently", async () => {
    let resolveSchema: ((value: unknown) => void) | undefined;
    const gql = vi.fn(
      (options: { query: { id: string } }) =>
        new Promise((resolve, reject) => {
          if (options.query.id === databaseSchemaQuery.id) {
            resolveSchema = resolve;
            return;
          }
          reject(new Error("transient network error"));
        }),
    );
    const { api, cache } = renderPrefetchHarness(gql);

    // Trigger twice immediately while first request is still in flight.
    api.prefetchDatabaseDetail("ws-1", "db-1");
    api.prefetchDatabaseDetail("ws-1", "db-1");

    expect(gql).toHaveBeenCalledTimes(2);

    resolveSchema?.({ workspace: { database: { id: "db-1" } } });
    await waitFor(() =>
      expect(
        cache.get(
          unstable_serialize([
            "cloud",
            databaseSchemaQuery.id,
            { workspaceId: "ws-1", databaseId: "db-1" },
          ]),
        )?.data,
      ).toEqual({ workspace: { database: { id: "db-1" } } }),
    );

    // Failed views query must not write error/stale cache data, and cooldown prevents immediate retry spam.
    expect(
      cache.get(
        unstable_serialize([
          "cloud",
          databaseViewsQuery.id,
          { workspaceId: "ws-1", databaseId: "db-1" },
        ]),
      )?.data,
    ).toBeUndefined();

    api.prefetchDatabaseDetail("ws-1", "db-1");
    expect(gql).toHaveBeenCalledTimes(2);
  });
});
