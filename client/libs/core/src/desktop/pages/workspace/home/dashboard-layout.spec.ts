// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";

import {
  DASHBOARD_DASHLET_IDS,
  DASHBOARD_DEFAULT_FAVORITES_SORT,
  getDashboardDocumentLimit,
  moveDashboardDashlet,
  resizeDashboardDashlet,
  resolveWorkspaceDashboardLayout,
  setDashboardFavoritesSort,
  toWorkspaceDashboardLayout,
} from "./dashboard-layout";

describe("workspace dashboard layout", () => {
  test("resolves every fixed dashlet once and appends missing product defaults", () => {
    const resolved = resolveWorkspaceDashboardLayout({
      workspaceId: "workspace",
      orderedDashletIds: ["activity", "today", "activity"],
      dashletSizes: { activity: "wide", "new-documents": "compact" },
    });

    expect(resolved.orderedDashletIds).toEqual([
      "activity",
      "today",
      "new-documents",
      "reminders",
      "recently-edited",
      "tasks",
      "favorites",
    ]);
    expect(new Set(resolved.orderedDashletIds)).toEqual(
      new Set(DASHBOARD_DASHLET_IDS),
    );
    expect(resolved.dashletSizes.activity).toBe("wide");
    expect(resolved.dashletSizes.today).toBe("wide");
    expect(resolved.dashletSizes["new-documents"]).toBe("compact");
    expect(resolved.favoritesSort).toBe(DASHBOARD_DEFAULT_FAVORITES_SORT);
  });

  test("keeps an old complete saved arrangement and appends Tasks and Favorites without writing defaults", () => {
    const saved = {
      workspaceId: "workspace",
      orderedDashletIds: [
        "activity",
        "reminders",
        "today",
        "recently-edited",
        "new-documents",
      ] as const,
      dashletSizes: { activity: "wide", "recently-edited": "compact" } as const,
    };
    const before = structuredClone(saved);
    const resolved = resolveWorkspaceDashboardLayout(saved);
    expect(resolved.orderedDashletIds).toEqual([
      ...saved.orderedDashletIds,
      "tasks",
      "favorites",
    ]);
    expect(resolved.dashletSizes.tasks).toBe("standard");
    expect(resolved.dashletSizes.favorites).toBe("standard");
    expect(resolved.dashletSizes.activity).toBe("wide");
    expect(resolved.dashletSizes["recently-edited"]).toBe("compact");
    expect(resolved.favoritesSort).toBe("newest");
    expect(saved).toEqual(before);
    expect(
      resolveWorkspaceDashboardLayout(null).orderedDashletIds.slice(0, 3),
    ).toEqual(["today", "tasks", "favorites"]);
  });

  test("moves within bounds and permits only supported compact dashlets", () => {
    const initial = resolveWorkspaceDashboardLayout(null);
    const moved = moveDashboardDashlet(initial, "activity", 1);
    expect(moved.orderedDashletIds).toEqual([
      "today",
      "activity",
      "tasks",
      "favorites",
      "recently-edited",
      "new-documents",
      "reminders",
    ]);
    expect(
      moveDashboardDashlet(moved, "today", Number.POSITIVE_INFINITY)
        .orderedDashletIds,
    ).toEqual([
      "activity",
      "tasks",
      "favorites",
      "recently-edited",
      "new-documents",
      "reminders",
      "today",
    ]);
    expect(resizeDashboardDashlet(moved, "favorites", "compact")).toMatchObject(
      {
        dashletSizes: { favorites: "compact" },
      },
    );
    expect(
      resizeDashboardDashlet(moved, "new-documents", "compact"),
    ).toMatchObject({
      dashletSizes: { "new-documents": "compact" },
    });
    expect(resizeDashboardDashlet(moved, "today", "compact")).toBe(moved);
    expect(resizeDashboardDashlet(moved, "tasks", "compact")).toBe(moved);
    expect(resizeDashboardDashlet(moved, "reminders", "compact")).toBe(moved);
    expect(resizeDashboardDashlet(moved, "activity", "compact")).toBe(moved);
    expect(resizeDashboardDashlet(moved, "activity", "wide")).toMatchObject({
      dashletSizes: { activity: "wide" },
    });
  });

  test("projects document density from semantic size", () => {
    expect(getDashboardDocumentLimit("compact")).toBe(3);
    expect(getDashboardDocumentLimit("standard")).toBe(4);
    expect(getDashboardDocumentLimit("wide")).toBe(6);
  });

  test("updates favoritesSort immutably and preserves it on materialization", () => {
    const initial = resolveWorkspaceDashboardLayout(null);
    expect(setDashboardFavoritesSort(initial, "newest")).toBe(initial);
    const alpha = setDashboardFavoritesSort(initial, "title-asc");
    expect(alpha.favoritesSort).toBe("title-asc");
    expect(toWorkspaceDashboardLayout("workspace", alpha)).toEqual({
      workspaceId: "workspace",
      orderedDashletIds: DASHBOARD_DASHLET_IDS,
      dashletSizes: {
        today: "wide",
        tasks: "standard",
        favorites: "standard",
        "new-documents": "standard",
        reminders: "standard",
        "recently-edited": "standard",
        activity: "standard",
      },
      favoritesSort: "title-asc",
    });
  });
});
