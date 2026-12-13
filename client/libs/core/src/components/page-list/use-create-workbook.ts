// SPDX-License-Identifier: AGPL-3.0-or-later
import { useGuard } from "@myoxus/core/components/guard";
import { DocsService } from "@myoxus/core/modules/doc";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { inferOpenMode } from "@myoxus/core/utils";
import { createOperationUuid } from "@myoxus/core/utils/uuid";
import { useI18n } from "@myoxus/i18n";
import { useServiceOptional } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import { type MouseEvent, useCallback, useRef, useState } from "react";

/** Keep an uncertain receipt scoped to the originating creation context.
 * A late response may complete the requested assignment but never steal focus. */
export function useCreateWorkbook(
  folderId?: string,
  context?: string,
  assign?: (id: string) => void,
) {
  const docs = useServiceOptional(DocsService);
  const wb = useServiceOptional(WorkbenchService)?.workbench;
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const allowed =
    useGuard("Workspace_CreateDoc") &&
    workspace &&
    workspace.flavour !== "local" &&
    !!docs &&
    !!wb;
  const t = useI18n();
  const title = t["com.myoxus.workbook.new"]();
  const failure = t["com.myoxus.workbook.create-error"]();
  const receipt = useRef<{
    key: string;
    operationId: string;
    busy: boolean;
  } | null>(null);
  const [pending, setPending] = useState(false);
  const create = useCallback(
    async (ev?: MouseEvent) => {
      if (!allowed || receipt.current?.busy) return false;
      const key = JSON.stringify([workspace.id, folderId, context, title]);
      const operationId =
        receipt.current?.key === key
          ? receipt.current.operationId
          : createOperationUuid();
      receipt.current = { key, operationId, busy: true };
      const at = inferOpenMode(ev);
      const origin = wb.activeView$.value;
      const location = origin.location$.value;
      setPending(true);
      try {
        const id = await docs.createWorkbook(operationId, title, folderId);
        receipt.current = null;
        assign?.(id);
        if (
          wb.activeView$.value === origin &&
          location === origin.location$.value
        )
          wb.openDoc(id, { at });
        return true;
      } catch {
        if (receipt.current) receipt.current.busy = false;
        notify.error({ title: failure });
        return false;
      } finally {
        setPending(false);
      }
    },
    [allowed, workspace, folderId, context, title, wb, docs, assign, failure],
  );
  return { create: allowed ? create : undefined, pending };
}
