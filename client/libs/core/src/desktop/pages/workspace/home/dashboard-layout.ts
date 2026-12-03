// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  WorkspaceDashboardDashletId,
  WorkspaceDashboardDashletSize,
  WorkspaceDashboardFavoritesSort,
  WorkspaceDashboardLayout,
} from "@myoxus/core/modules/server";

export const DASHBOARD_DASHLET_IDS = [
  "today",
  "tasks",
  "favorites",
  "recently-edited",
  "new-documents",
  "reminders",
  "activity",
] as const satisfies readonly WorkspaceDashboardDashletId[];

export const DASHBOARD_DEFAULT_SIZES = {
  today: "wide",
  tasks: "standard",
  favorites: "standard",
  "new-documents": "standard",
  reminders: "standard",
  "recently-edited": "standard",
  activity: "standard",
} as const satisfies Record<
  WorkspaceDashboardDashletId,
  WorkspaceDashboardDashletSize
>;

export const DASHBOARD_COMPACT_DASHLET_IDS = [
  "favorites",
  "new-documents",
  "recently-edited",
] as const satisfies readonly WorkspaceDashboardDashletId[];

export const DASHBOARD_DEFAULT_FAVORITES_SORT: WorkspaceDashboardFavoritesSort =
  "newest";

export const DASHBOARD_DOCUMENT_LIMITS = {
  compact: 3,
  standard: 4,
  wide: 6,
} as const satisfies Record<WorkspaceDashboardDashletSize, number>;

export interface ResolvedWorkspaceDashboardLayout {
  readonly orderedDashletIds: readonly WorkspaceDashboardDashletId[];
  readonly dashletSizes: Readonly<
    Record<WorkspaceDashboardDashletId, WorkspaceDashboardDashletSize>
  >;
  readonly favoritesSort: WorkspaceDashboardFavoritesSort;
}

const LEGACY_APPEND_DASHLET_IDS: readonly WorkspaceDashboardDashletId[] = [
  "today",
  "new-documents",
  "reminders",
  "recently-edited",
  "activity",
  "tasks",
  "favorites",
];

/** Resolve an optional override without materializing defaults on read. */
export function resolveWorkspaceDashboardLayout(
  override: WorkspaceDashboardLayout | null,
): ResolvedWorkspaceDashboardLayout {
  const known = new Set<WorkspaceDashboardDashletId>();
  // Existing partial overrides retain their saved order first, then append
  // newly introduced dashlets (Tasks, Favorites) without writing defaults back.
  const defaults = override ? LEGACY_APPEND_DASHLET_IDS : DASHBOARD_DASHLET_IDS;
  const orderedDashletIds = [
    ...(override?.orderedDashletIds ?? []),
    ...defaults,
  ].filter((id): id is WorkspaceDashboardDashletId => {
    if (!DASHBOARD_DASHLET_IDS.includes(id) || known.has(id)) return false;
    known.add(id);
    return true;
  });
  return {
    orderedDashletIds,
    dashletSizes: {
      ...DASHBOARD_DEFAULT_SIZES,
      ...override?.dashletSizes,
    },
    favoritesSort: override?.favoritesSort ?? DASHBOARD_DEFAULT_FAVORITES_SORT,
  };
}

export function moveDashboardDashlet(
  layout: ResolvedWorkspaceDashboardLayout,
  dashletId: WorkspaceDashboardDashletId,
  targetIndex: number,
): ResolvedWorkspaceDashboardLayout {
  const currentIndex = layout.orderedDashletIds.indexOf(dashletId);
  if (currentIndex < 0) return layout;
  const orderedDashletIds = [...layout.orderedDashletIds];
  orderedDashletIds.splice(currentIndex, 1);
  orderedDashletIds.splice(
    Math.max(0, Math.min(targetIndex, orderedDashletIds.length)),
    0,
    dashletId,
  );
  return { ...layout, orderedDashletIds };
}

export function resizeDashboardDashlet(
  layout: ResolvedWorkspaceDashboardLayout,
  dashletId: WorkspaceDashboardDashletId,
  size: WorkspaceDashboardDashletSize,
): ResolvedWorkspaceDashboardLayout {
  if (
    size === "compact" &&
    !DASHBOARD_COMPACT_DASHLET_IDS.includes(
      dashletId as (typeof DASHBOARD_COMPACT_DASHLET_IDS)[number],
    )
  ) {
    return layout;
  }
  return {
    ...layout,
    dashletSizes: { ...layout.dashletSizes, [dashletId]: size },
  };
}

export function setDashboardFavoritesSort(
  layout: ResolvedWorkspaceDashboardLayout,
  favoritesSort: WorkspaceDashboardFavoritesSort,
): ResolvedWorkspaceDashboardLayout {
  if (layout.favoritesSort === favoritesSort) return layout;
  return { ...layout, favoritesSort };
}

/** Keep dashboard preview density aligned with the semantic desktop size. */
export function getDashboardDocumentLimit(size: WorkspaceDashboardDashletSize) {
  return DASHBOARD_DOCUMENT_LIMITS[size];
}

export function toWorkspaceDashboardLayout(
  workspaceId: string,
  layout: ResolvedWorkspaceDashboardLayout,
): WorkspaceDashboardLayout {
  return {
    workspaceId,
    orderedDashletIds: [...layout.orderedDashletIds],
    dashletSizes: { ...layout.dashletSizes },
    favoritesSort: layout.favoritesSort,
  };
}
