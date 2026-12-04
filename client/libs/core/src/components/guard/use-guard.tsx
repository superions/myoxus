import {
  type DocPermissionActions,
  GuardService,
  type WorkspacePermissionActions,
} from "@myoxus/core/modules/permissions";
import { useLiveData, useService } from "@myoxus/infra";
import { useEffect, useMemo } from "react";

export type UseGuardOptions = {
  /** Skip network revalidation and subscription when false (default: true). */
  enabled?: boolean;
  revalidate?: "always" | "if-missing";
};

export function useGuard(
  action: WorkspacePermissionActions,
  docId?: undefined,
  options?: UseGuardOptions,
): boolean;
export function useGuard(
  action: DocPermissionActions,
  docId: string,
  options?: UseGuardOptions,
): boolean;
export function useGuard(
  action: WorkspacePermissionActions | DocPermissionActions,
  docId?: string,
  options?: UseGuardOptions,
): boolean;
export function useGuard(
  action: WorkspacePermissionActions | DocPermissionActions,
  docId?: string,
  options?: UseGuardOptions,
) {
  const guardService = useService(GuardService);
  const enabled = options?.enabled ?? true;
  const revalidate = options?.revalidate ?? "always";
  useEffect(() => {
    if (!enabled) return;
    if (docId) {
      if (revalidate === "if-missing") {
        guardService.revalidateDocPermissionIfMissing(
          action as DocPermissionActions,
          docId,
        );
      } else {
        guardService.revalidateCan(action as DocPermissionActions, docId);
      }
    } else if (revalidate === "if-missing") {
      guardService.revalidateWorkspacePermissionIfMissing(
        action as WorkspacePermissionActions,
      );
    } else {
      guardService.revalidateCan(action as WorkspacePermissionActions);
    }
  }, [action, docId, enabled, guardService, revalidate]);

  const livedata$ = useMemo(() => {
    if (!enabled) return null;
    return docId
      ? guardService.can$(action as DocPermissionActions, docId)
      : guardService.can$(action as WorkspacePermissionActions);
  }, [action, docId, enabled, guardService]);

  const can = useLiveData(livedata$);
  return can;
}
