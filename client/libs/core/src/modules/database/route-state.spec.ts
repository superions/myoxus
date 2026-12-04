// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import {
  classifyDatabaseError,
  databaseRoute,
  getDatabaseDetailRouteStatus,
  getDatabaseIndexRouteStatus,
  getDatabaseUnavailableWorkspaceRouteStatus,
  resolveDatabaseDetailSnapshot,
} from "./route-state";

describe("database route state", () => {
  test("delegates default-View selection when creation omits a view id", () => {
    expect(databaseRoute("database-created")).toBe(
      "/databases/database-created",
    );
    expect(databaseRoute("database-created", null)).toBe(
      "/databases/database-created",
    );
    expect(databaseRoute("database-created", "view-table")).toBe(
      "/databases/database-created?viewId=view-table",
    );
  });

  test("classifies stable server error codes before rendering generic route fallbacks", () => {
    expect(
      classifyDatabaseError({
        extensions: { code: "MIX_DATABASE_FORBIDDEN" },
      }),
    ).toBe("forbidden");
    expect(
      classifyDatabaseError(
        new Error("server returned MIX_DATABASE_NOT_FOUND"),
      ),
    ).toBe("missing");
    expect(classifyDatabaseError(new Error("network failed"))).toBe(
      "unavailable",
    );
  });

  test("index route separates loading, unavailable workspace and ready data", () => {
    expect(
      getDatabaseIndexRouteStatus({
        dataLoaded: false,
        hasWorkspace: false,
        isLoading: true,
      }),
    ).toBe("loading");
    expect(
      getDatabaseIndexRouteStatus({
        dataLoaded: true,
        hasWorkspace: false,
      }),
    ).toBe("unavailable");
    expect(
      getDatabaseIndexRouteStatus({
        dataLoaded: true,
        hasWorkspace: true,
      }),
    ).toBe("ready");
  });

  test("maps local workspaces to an explicit server-backed-only route state before GraphQL can run", () => {
    expect(
      getDatabaseUnavailableWorkspaceRouteStatus({
        reason: "local-workspace",
      }),
    ).toBe("local-unavailable");
    expect(
      getDatabaseUnavailableWorkspaceRouteStatus({
        reason: "missing-server-binding",
      }),
    ).toBe("unavailable");
  });

  test("detail route does not collapse deleted, forbidden and invalid data into one missing state", () => {
    expect(
      getDatabaseDetailRouteStatus({
        databaseDataLoaded: true,
        databaseError: { extensions: { code: "MIX_DATABASE_FORBIDDEN" } },
        hasActiveView: false,
        hasDatabase: false,
        hasRowsConnection: false,
        hasWorkspace: false,
        rowDataLoaded: true,
      }),
    ).toBe("forbidden");
    expect(
      getDatabaseDetailRouteStatus({
        databaseDataLoaded: true,
        hasActiveView: false,
        hasDatabase: false,
        hasRowsConnection: true,
        hasWorkspace: true,
        rowDataLoaded: true,
      }),
    ).toBe("missing");
    expect(
      getDatabaseDetailRouteStatus({
        databaseDataLoaded: true,
        hasActiveView: false,
        hasDatabase: true,
        hasRowsConnection: true,
        hasWorkspace: true,
        rowDataLoaded: true,
      }),
    ).toBe("unavailable");
    expect(
      getDatabaseDetailRouteStatus({
        databaseDataLoaded: true,
        hasActiveView: true,
        hasDatabase: true,
        hasRowsConnection: true,
        hasWorkspace: true,
        rowDataLoaded: true,
      }),
    ).toBe("ready");
  });

  test("retains atomic same-owner snapshot across view switches and search reloads until full view and rows arrive", () => {
    const ownerKey = JSON.stringify([
      JSON.stringify(["srv-1", "http://localhost:3010", "acct-a", "ws-1"]),
      "ws-1",
      "db-1",
    ]);
    const tableView = { id: "view-table", kind: "table" };
    const kanbanView = { id: "view-kanban", kind: "kanban" };
    const tableRecord = { id: "db-1", view: tableView };
    const kanbanRecord = { id: "db-1", view: kanbanView };
    const tableRows = { rows: ["r1"], totalCount: 1 };
    const kanbanRows = { rows: ["r1", "r2"], totalCount: 2 };

    const initial = resolveDatabaseDetailSnapshot({
      ownerKey,
      retained: null,
      liveRecord: tableRecord,
      liveActiveView: tableView,
      liveActiveViewId: tableView.id,
      liveRowsConnection: tableRows,
      liveIsScheduleView: false,
      hasDatabaseError: false,
      hasRowError: false,
      hasAnyQueryError: false,
      isDatabaseLoading: false,
      isRowsLoading: false,
      isTransitioning: false,
    });
    expect(initial.isRetainingPrevious).toBe(false);
    expect(initial.activeSnapshot?.activeViewId).toBe("view-table");
    expect(initial.nextRetained).not.toBeNull();

    // Step 1: switching to Kanban while databaseViewQuery is still loading.
    const viewLoading = resolveDatabaseDetailSnapshot({
      ownerKey,
      retained: initial.nextRetained,
      liveRecord: undefined,
      liveActiveView: null,
      liveActiveViewId: null,
      liveRowsConnection: undefined,
      liveIsScheduleView: false,
      hasDatabaseError: false,
      hasRowError: false,
      hasAnyQueryError: false,
      isDatabaseLoading: true,
      isRowsLoading: false,
      isTransitioning: true,
    });
    expect(viewLoading.isRetainingPrevious).toBe(true);
    expect(viewLoading.activeSnapshot?.record).toBe(tableRecord);
    expect(viewLoading.activeSnapshot?.activeViewId).toBe("view-table");
    expect(viewLoading.activeSnapshot?.rowsConnection).toBe(tableRows);
    expect(
      getDatabaseDetailRouteStatus({
        databaseDataLoaded: viewLoading.isRetainingPrevious,
        hasActiveView: Boolean(viewLoading.activeSnapshot?.activeView),
        hasDatabase: Boolean(viewLoading.activeSnapshot?.record),
        hasRowsConnection: Boolean(viewLoading.activeSnapshot?.rowsConnection),
        hasWorkspace: viewLoading.isRetainingPrevious,
        isDatabaseLoading: !viewLoading.isRetainingPrevious,
        isRowsLoading: false,
        rowDataLoaded: Boolean(viewLoading.activeSnapshot?.rowsConnection),
      }),
    ).toBe("ready");

    // Step 2: Kanban view arrived, but Kanban rows are still loading.
    // Must keep the atomic Table snapshot instead of pairing Kanban view with Table rows.
    const rowsLoading = resolveDatabaseDetailSnapshot({
      ownerKey,
      retained: viewLoading.nextRetained,
      liveRecord: kanbanRecord,
      liveActiveView: kanbanView,
      liveActiveViewId: kanbanView.id,
      liveRowsConnection: undefined,
      liveIsScheduleView: false,
      hasDatabaseError: false,
      hasRowError: false,
      hasAnyQueryError: false,
      isDatabaseLoading: false,
      isRowsLoading: true,
      isTransitioning: true,
    });
    expect(rowsLoading.isRetainingPrevious).toBe(true);
    expect(rowsLoading.activeSnapshot?.activeViewId).toBe("view-table");
    expect(rowsLoading.activeSnapshot?.rowsConnection).toBe(tableRows);

    // Step 3: Kanban rows arrive -> atomic swap.
    const settled = resolveDatabaseDetailSnapshot({
      ownerKey,
      retained: rowsLoading.nextRetained,
      liveRecord: kanbanRecord,
      liveActiveView: kanbanView,
      liveActiveViewId: kanbanView.id,
      liveRowsConnection: kanbanRows,
      liveIsScheduleView: false,
      hasDatabaseError: false,
      hasRowError: false,
      hasAnyQueryError: false,
      isDatabaseLoading: false,
      isRowsLoading: false,
      isTransitioning: false,
    });
    expect(settled.isRetainingPrevious).toBe(false);
    expect(settled.activeSnapshot?.record).toBe(kanbanRecord);
    expect(settled.activeSnapshot?.activeViewId).toBe("view-kanban");
    expect(settled.activeSnapshot?.rowsConnection).toBe(kanbanRows);

    // Same-view search/pagination reload retains the confirmed snapshot.
    const searching = resolveDatabaseDetailSnapshot({
      ownerKey,
      retained: settled.nextRetained,
      liveRecord: kanbanRecord,
      liveActiveView: kanbanView,
      liveActiveViewId: kanbanView.id,
      liveRowsConnection: undefined,
      liveIsScheduleView: false,
      hasDatabaseError: false,
      hasRowError: false,
      hasAnyQueryError: false,
      isDatabaseLoading: false,
      isRowsLoading: true,
      isTransitioning: true,
    });
    expect(searching.isRetainingPrevious).toBe(true);
    expect(searching.activeSnapshot?.rowsConnection).toBe(kanbanRows);
  });

  test("clears retained snapshots immediately on cross-database, cross-account, or terminal error transitions", () => {
    const ownerDb1 = JSON.stringify([
      JSON.stringify(["srv-1", "http://localhost:3010", "acct-a", "ws-1"]),
      "ws-1",
      "db-1",
    ]);
    const ownerDb2 = JSON.stringify([
      JSON.stringify(["srv-1", "http://localhost:3010", "acct-a", "ws-1"]),
      "ws-1",
      "db-2",
    ]);
    const ownerOtherAccount = JSON.stringify([
      JSON.stringify(["srv-1", "http://localhost:3010", "acct-b", "ws-1"]),
      "ws-1",
      "db-1",
    ]);
    const confirmed = resolveDatabaseDetailSnapshot({
      ownerKey: ownerDb1,
      retained: null,
      liveRecord: { id: "db-1" },
      liveActiveView: { id: "view-1" },
      liveActiveViewId: "view-1",
      liveRowsConnection: { rows: ["secret"] },
      liveIsScheduleView: false,
      hasDatabaseError: false,
      hasRowError: false,
      hasAnyQueryError: false,
      isDatabaseLoading: false,
      isRowsLoading: false,
      isTransitioning: false,
    }).nextRetained;

    for (const foreignOwner of [ownerDb2, ownerOtherAccount, null]) {
      const switched = resolveDatabaseDetailSnapshot({
        ownerKey: foreignOwner,
        retained: confirmed,
        liveRecord: undefined,
        liveActiveView: null,
        liveActiveViewId: null,
        liveRowsConnection: undefined,
        liveIsScheduleView: false,
        hasDatabaseError: false,
        hasRowError: false,
        hasAnyQueryError: false,
        isDatabaseLoading: true,
        isRowsLoading: false,
        isTransitioning: true,
      });
      expect(switched.activeSnapshot).toBeNull();
      expect(switched.nextRetained).toBeNull();
      expect(switched.isRetainingPrevious).toBe(false);
      expect(
        getDatabaseDetailRouteStatus({
          databaseDataLoaded: false,
          hasActiveView: false,
          hasDatabase: false,
          hasRowsConnection: false,
          hasWorkspace: false,
          isDatabaseLoading: true,
          isRowsLoading: false,
          rowDataLoaded: false,
        }),
      ).toBe("loading");
    }

    const errored = resolveDatabaseDetailSnapshot({
      ownerKey: ownerDb1,
      retained: confirmed,
      liveRecord: undefined,
      liveActiveView: null,
      liveActiveViewId: null,
      liveRowsConnection: undefined,
      liveIsScheduleView: false,
      hasDatabaseError: true,
      hasRowError: false,
      hasAnyQueryError: true,
      isDatabaseLoading: false,
      isRowsLoading: false,
      isTransitioning: false,
    });
    expect(errored.activeSnapshot).toBeNull();
    expect(errored.nextRetained).toBeNull();
    expect(
      getDatabaseDetailRouteStatus({
        databaseDataLoaded: true,
        databaseError: { extensions: { code: "MIX_DATABASE_FORBIDDEN" } },
        hasActiveView: false,
        hasDatabase: false,
        hasRowsConnection: false,
        hasWorkspace: false,
        rowDataLoaded: false,
      }),
    ).toBe("forbidden");
  });
});
