// SPDX-License-Identifier: AGPL-3.0-or-later

import { DebugLogger } from "@myoxus/debug";
import { UserFriendlyError } from "@myoxus/error";
import type { WorkspaceServerService } from "@myoxus/core/modules/server";
import type { Workspace } from "@myoxus/core/modules/workspace";
import {
  workspaceOverviewQuery,
  workspaceOverviewSettingsQuery,
  type WorkspaceOverviewQuery,
  type WorkspaceOverviewSettingsQuery,
} from "@myoxus/graphql";
import { useEffect, useReducer, useRef, useState } from "react";
import useSWR from "swr";
import type { OverviewRegisterPresentation } from "./presentation";
import type { Doc } from "yjs";

const unavailableOverview = new Error("Workspace overview is unavailable");
const logger = new DebugLogger("myoxus:workspace-overview");

/** Reuse native lifecycle generations; no combined projection is persisted. */
export function useWorkspaceOverviewRead({
  server,
  accountId,
  workspace,
  folders,
  folderId,
  offset = 0,
  metadataGeneration,
  tagRevision,
  visibilityKey,
  onResetPage,
  registerPresentation,
  sourceWorkspaceId = workspace.id,
  enabled = true,
  permissionChanges,
}: {
  server: WorkspaceServerService["server"] | undefined;
  accountId: string | undefined;
  workspace: Workspace;
  folders: Doc;
  folderId: string | null;
  offset?: number;
  metadataGeneration: number;
  tagRevision: number;
  visibilityKey: string;
  onResetPage: () => void;
  registerPresentation?: OverviewRegisterPresentation;
  sourceWorkspaceId?: string;
  enabled?: boolean;
  permissionChanges?: {
    subscribe: (callback: () => void) => { unsubscribe: () => void };
  };
}) {
  const isLocal = workspace.flavour === "local";
  const identity =
    !isLocal && server && accountId
      ? [server.id, server.baseUrl, accountId, sourceWorkspaceId]
      : null;
  const options = {
    suspense: false,
    keepPreviousData: false,
    revalidateOnMount: true,
    dedupingInterval: 0,
    shouldRetryOnError: false,
    suppressErrorNotification: true,
  } as const;
  // This is the configuration dialog's existing cache key and native contract.
  // Observe the existing settings cache, populated only by its authorized dialog.
  // Reading an overview must not require permission to edit workspace settings.
  const settings = useSWR<WorkspaceOverviewSettingsQuery>(
    identity ? [workspaceOverviewSettingsQuery.id, ...identity] : null,
    null,
    options,
  );
  const [online, setOnline] = useState(navigator.onLine);
  const [organizerGeneration, advanceOrganizer] = useReducer(
    (value: number) => value + 1,
    0,
  );
  useEffect(() => {
    const refresh = () => advanceOrganizer();
    folders.on("update", refresh);
    workspace.rootYDoc.on("update", refresh);
    const subscription = permissionChanges?.subscribe(refresh);
    const onOnline = () => {
      setOnline(true);
      refresh();
    };
    const onOffline = () => {
      setOnline(false);
      refresh();
    };
    window.addEventListener("online", onOnline);
    window.addEventListener("offline", onOffline);
    return () => {
      subscription?.unsubscribe();
      window.removeEventListener("online", onOnline);
      window.removeEventListener("offline", onOffline);
      folders.off("update", refresh);
      workspace.rootYDoc.off("update", refresh);
    };
  }, [folders, workspace, permissionChanges]);
  const configuration = settings.data?.workspace?.overviewSettings;
  const scope = JSON.stringify([
    identity,
    folderId,
    configuration?.revision,
    registerPresentation,
    online,
    enabled,
    organizerGeneration,
    metadataGeneration,
    tagRevision,
    visibilityKey,
  ]);
  const previousScope = useRef<string | undefined>(undefined);
  const changed =
    previousScope.current !== undefined && previousScope.current !== scope;
  const effectiveOffset = changed ? 0 : offset;
  useEffect(() => {
    if (isLocal || !server || !accountId) return;
    const changed =
      previousScope.current !== undefined && previousScope.current !== scope;
    previousScope.current = scope;
    if (changed && offset) onResetPage();
  }, [scope, offset, onResetPage, server, accountId, isLocal]);
  const routeIdentity = JSON.stringify([identity, folderId]);
  const retainedRef = useRef<{
    route: string;
    data: WorkspaceOverviewQuery;
  } | null>(null);
  const read = useSWR(
    identity && online && enabled
      ? [workspaceOverviewQuery.id, scope, effectiveOffset]
      : null,
    async () => {
      // Organizer updates precede their remote commit; wait for its native ACK.
      const signal = AbortSignal.timeout(30_000);
      await Promise.all(
        [folders.guid, workspace.rootYDoc.guid].map((id) =>
          workspace.engine.doc.waitForSynced(id, signal),
        ),
      );
      try {
        const result = await server!.gql({
          query: workspaceOverviewQuery,
          variables: {
            id: sourceWorkspaceId,
            folderId,
            registerPresentation,
            offset: effectiveOffset,
          },
        });
        if (!result.workspace?.overview) {
          logger.warn("workspace overview query returned empty payload", {
            workspaceId: sourceWorkspaceId,
            folderId,
            offset: effectiveOffset,
          });
        } else if (result.workspace.overview.incomplete) {
          logger.warn(
            "workspace overview served with organizer inconsistencies",
            {
              workspaceId: sourceWorkspaceId,
              folderId,
              offset: effectiveOffset,
            },
          );
        }
        return result;
      } catch (error) {
        logger.warn("failed to load workspace overview", {
          workspaceId: sourceWorkspaceId,
          folderId,
          offset: effectiveOffset,
          error: error instanceof Error ? error.message : String(error),
        });
        throw error;
      }
    },
    options,
  );
  if (read.error) {
    retainedRef.current = null;
  } else if (read.data !== undefined) {
    retainedRef.current = { route: routeIdentity, data: read.data };
  }
  // Retain the latest confirmed payload for the current (workspace, folder)
  // across background organizer/rootYDoc revalidations so inline overview
  // editors do not unmount and lose focus on the first keystroke, while
  // clearing immediately when switching folders or encountering an error.
  const effectiveData =
    read.data !== undefined
      ? read.data
      : !read.error && retainedRef.current?.route === routeIdentity
        ? retainedRef.current.data
        : undefined;
  const networkFailed =
    !isLocal &&
    Boolean(
      read.error && UserFriendlyError.fromAny(read.error).isNetworkError(),
    );
  return {
    ...read,
    data: effectiveData,
    error: isLocal
      ? undefined
      : !online
        ? unavailableOverview
        : (read.error ??
          (effectiveData && !effectiveData.workspace?.overview
            ? unavailableOverview
            : undefined)),
    isLoading: isLocal ? false : read.isLoading,
    offline: !isLocal && (!online || networkFailed),
    isLocal,
    isValidating: isLocal ? false : read.isValidating,
    refresh: () => read.mutate(),
  };
}
