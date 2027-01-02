// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useGuard } from "@myoxus/core/components/guard";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { DocsService } from "@myoxus/core/modules/doc";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { inferOpenMode } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import { type MouseEvent, useCallback, useRef, useState } from "react";

/**
 * Create and open a blank server-backed native Text document (`TextDocument`).
 *
 * Strictly gated off in `workspace.flavour === "local"` and read-only roles,
 * and fails fast with an offline notice when offline or disconnected instead
 * of locking sibling creation controls for a 30s timeout. A late response may
 * still complete the caller's optional `assign(id)` hook (for Collection/Tag
 * scoping), but never steals workbench focus if the user already navigated away.
 */
export function useCreateTextDoc(
  folderId?: string,
  assign?: (id: string) => void,
) {
  const docs = useServiceOptional(DocsService);
  const wb = useServiceOptional(WorkbenchService)?.workbench;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const serverService = useServiceOptional(WorkspaceServerService);
  const server = useLiveData(serverService?.server$);
  const online = useSystemOnline();
  const allowed = Boolean(
    useGuard("Workspace_CreateDoc") &&
    workspace &&
    workspace.flavour !== "local" &&
    docs &&
    wb,
  );
  const offline = !online || !server;
  const t = useI18n();
  const title = t["com.myoxus.text-doc.new"]();
  const failure = t["com.myoxus.text-doc.create-error"]();
  const offlineMessage = t["com.myoxus.text-doc.print.offline-notice"]();
  const busyRef = useRef(false);
  const [pending, setPending] = useState(false);

  const create = useCallback(
    async (ev?: MouseEvent) => {
      if (!allowed || busyRef.current || !docs || !wb) return false;
      if (offline) {
        notify.error({ title: offlineMessage });
        return false;
      }
      busyRef.current = true;
      const at = inferOpenMode(ev);
      const origin = wb.activeView$.value;
      const location = origin.location$.value;
      const normalizedFolderId = folderId?.trim() || undefined;
      setPending(true);
      let createdId: string;
      try {
        createdId = await docs.createTextDoc({
          title,
          folderId: normalizedFolderId,
          locale: t.language,
        });
      } catch {
        notify.error({ title: failure });
        return false;
      } finally {
        busyRef.current = false;
        setPending(false);
      }

      try {
        assign?.(createdId);
      } catch {
        // Keep opening the created document even if optional collection/tag assignment throws.
      }
      if (
        wb.activeView$.value === origin &&
        location === origin.location$.value
      ) {
        wb.openDoc(createdId, { at });
      }
      return true;
    },
    [
      allowed,
      assign,
      docs,
      failure,
      folderId,
      offline,
      offlineMessage,
      t.language,
      title,
      wb,
    ],
  );

  return { create: allowed ? create : undefined, offline, pending };
}
