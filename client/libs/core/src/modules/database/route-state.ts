// SPDX-License-Identifier: AGPL-3.0-or-later

export type DatabaseUnavailableStatus =
  "forbidden" | "local-unavailable" | "missing" | "offline" | "unavailable";

export type DatabaseRouteStatus =
  "loading" | "ready" | DatabaseUnavailableStatus;

/**
 * Builds the canonical Database detail route. Omitting a View deliberately
 * delegates default-View selection to the server-ordered detail host.
 */
export function databaseRoute(
  databaseId: string,
  viewId?: string | null,
): string {
  if (!viewId) return `/databases/${databaseId}`;
  return `/databases/${databaseId}?${new URLSearchParams({ viewId })}`;
}

function isBrowserOffline() {
  return typeof navigator !== "undefined" && navigator.onLine === false;
}

function appendErrorText(error: unknown, parts: string[]) {
  if (!error) return;
  if (Array.isArray(error)) {
    error.forEach((item) => appendErrorText(item, parts));
    return;
  }
  if (error instanceof Error) {
    parts.push(error.message);
  }
  if (typeof error === "string") {
    parts.push(error);
  }
  if (typeof error === "object") {
    const value = error as {
      code?: unknown;
      extensions?: { code?: unknown; name?: unknown; message?: unknown };
      message?: unknown;
      name?: unknown;
    };
    for (const candidate of [
      value.code,
      value.name,
      value.message,
      value.extensions?.code,
      value.extensions?.name,
      value.extensions?.message,
    ]) {
      if (typeof candidate === "string") {
        parts.push(candidate);
      }
    }
  }
}

export function classifyDatabaseError(
  error: unknown,
): DatabaseUnavailableStatus {
  if (isBrowserOffline()) {
    return "offline";
  }

  const parts: string[] = [];
  appendErrorText(error, parts);
  const message = parts.join(" ");
  if (/MIX_DATABASE_FORBIDDEN|forbidden|permission/i.test(message)) {
    return "forbidden";
  }
  if (/MIX_DATABASE_NOT_FOUND|not found/i.test(message)) {
    return "missing";
  }
  return "unavailable";
}

export function getDatabaseIndexRouteStatus({
  dataLoaded,
  error,
  hasWorkspace,
  isLoading,
}: {
  dataLoaded: boolean;
  error?: unknown;
  hasWorkspace: boolean;
  isLoading?: boolean;
}): DatabaseRouteStatus {
  if (error) {
    return classifyDatabaseError(error);
  }
  if (!dataLoaded || (isLoading && !hasWorkspace)) {
    return "loading";
  }
  return hasWorkspace ? "ready" : "unavailable";
}

export function getDatabaseUnavailableWorkspaceRouteStatus({
  reason,
}: {
  reason: "local-workspace" | "missing-server-binding";
}): DatabaseUnavailableStatus {
  return reason === "local-workspace" ? "local-unavailable" : "unavailable";
}

export function getDatabaseDetailRouteStatus({
  databaseDataLoaded,
  databaseError,
  hasActiveView,
  hasDatabase,
  hasRowsConnection,
  hasWorkspace,
  isDatabaseLoading,
  isRowsLoading,
  rowDataLoaded,
  rowError,
}: {
  databaseDataLoaded: boolean;
  databaseError?: unknown;
  hasActiveView: boolean;
  hasDatabase: boolean;
  hasRowsConnection: boolean;
  hasWorkspace: boolean;
  isDatabaseLoading?: boolean;
  isRowsLoading?: boolean;
  rowDataLoaded: boolean;
  rowError?: unknown;
}): DatabaseRouteStatus {
  if (databaseError) {
    return classifyDatabaseError(databaseError);
  }
  if (rowError) {
    return classifyDatabaseError(rowError);
  }
  if (
    !databaseDataLoaded ||
    !rowDataLoaded ||
    isDatabaseLoading ||
    isRowsLoading
  ) {
    return "loading";
  }
  if (!hasWorkspace || !hasRowsConnection) {
    return "unavailable";
  }
  if (!hasDatabase) {
    return "missing";
  }
  if (!hasActiveView) {
    return "unavailable";
  }
  return "ready";
}

export interface DatabaseDetailRetainedSnapshot<TRecord, TView, TRows> {
  /** Composite identity fencing retention to one `(actor, server, workspace, database)`. */
  ownerKey: string;
  record: TRecord;
  activeView: TView;
  activeViewId: string;
  rowsConnection: TRows;
  isScheduleView: boolean;
  rowsScheduleDate?: string;
  rowsScheduleView?: TView | null;
}

export interface ResolveDatabaseDetailSnapshotInput<TRecord, TView, TRows> {
  ownerKey: string | null;
  retained: DatabaseDetailRetainedSnapshot<TRecord, TView, TRows> | null;
  liveRecord?: TRecord;
  liveActiveView?: TView | null;
  liveActiveViewId?: string | null;
  liveRowsConnection?: TRows;
  liveIsScheduleView: boolean;
  liveRowsScheduleDate?: string;
  liveRowsScheduleView?: TView | null;
  hasDatabaseError: boolean;
  hasRowError: boolean;
  /** True for any query error, including transient schedule errors that keep the route mounted. */
  hasAnyQueryError: boolean;
  isDatabaseLoading: boolean;
  isRowsLoading: boolean;
  /** True only while a same-owner view switch, search, pagination, or schedule read is in flight. */
  isTransitioning: boolean;
}

export interface ResolvedDatabaseDetailSnapshot<TRecord, TView, TRows> {
  /** Snapshot to persist for subsequent same-owner transitions; null clears retention. */
  nextRetained: DatabaseDetailRetainedSnapshot<TRecord, TView, TRows> | null;
  /** Coherent `(record, activeView, rowsConnection)` tuple for rendering, or null when unavailable. */
  activeSnapshot: DatabaseDetailRetainedSnapshot<TRecord, TView, TRows> | null;
  /** True when serving the prior confirmed same-owner tuple while the next view/rows load. */
  isRetainingPrevious: boolean;
}

/**
 * Resolves an atomic same-owner Database detail snapshot so same-database view
 * switches, searches, and pagination stay mounted without ever leaking data
 * across database, workspace, or account boundaries or pairing one view's
 * metadata with another view's rows.
 */
export function resolveDatabaseDetailSnapshot<TRecord, TView, TRows>({
  ownerKey,
  retained,
  liveRecord,
  liveActiveView,
  liveActiveViewId,
  liveRowsConnection,
  liveIsScheduleView,
  liveRowsScheduleDate,
  liveRowsScheduleView,
  hasDatabaseError,
  hasRowError,
  hasAnyQueryError,
  isDatabaseLoading,
  isRowsLoading,
  isTransitioning,
}: ResolveDatabaseDetailSnapshotInput<
  TRecord,
  TView,
  TRows
>): ResolvedDatabaseDetailSnapshot<TRecord, TView, TRows> {
  const scopedRetained =
    ownerKey && retained && retained.ownerKey === ownerKey ? retained : null;

  if (hasDatabaseError || hasRowError) {
    return {
      nextRetained: null,
      activeSnapshot: null,
      isRetainingPrevious: false,
    };
  }

  const liveComplete = Boolean(
    liveRecord &&
    liveActiveView &&
    liveActiveViewId &&
    liveRowsConnection &&
    !isDatabaseLoading &&
    !isRowsLoading,
  );

  if (
    liveComplete &&
    liveRecord &&
    liveActiveView &&
    liveActiveViewId &&
    liveRowsConnection
  ) {
    const liveSnapshot: DatabaseDetailRetainedSnapshot<TRecord, TView, TRows> =
      {
        ownerKey: ownerKey ?? "",
        record: liveRecord,
        activeView: liveActiveView,
        activeViewId: liveActiveViewId,
        rowsConnection: liveRowsConnection,
        isScheduleView: liveIsScheduleView,
        rowsScheduleDate: liveRowsScheduleDate,
        rowsScheduleView: liveRowsScheduleView,
      };
    return {
      // Only promote error-free snapshots bound to a confirmed owner identity.
      nextRetained:
        ownerKey && !hasAnyQueryError ? liveSnapshot : scopedRetained,
      activeSnapshot: liveSnapshot,
      isRetainingPrevious: false,
    };
  }

  if (isTransitioning && scopedRetained) {
    return {
      nextRetained: scopedRetained,
      activeSnapshot: scopedRetained,
      isRetainingPrevious: true,
    };
  }

  return {
    nextRetained: null,
    activeSnapshot: null,
    isRetainingPrevious: false,
  };
}
