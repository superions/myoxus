// SPDX-License-Identifier: AGPL-3.0-or-later
import { useCallback, useEffect, useState } from "react";

/**
 * Window event dispatched by the Admin layout whenever React Router changes
 * location, allowing routerless `useUrlSyncedAdminTab` consumers to react to
 * programmatic `navigate()` calls that do not emit `popstate`.
 */
export const ADMIN_TAB_SYNC_EVENT = "myoxus:admin-tab-sync";

export interface UseUrlSyncedAdminTabOptions {
  /** Query parameter name synced with the tab value (default: `"tab"`). */
  paramName?: string;
  /** Additional query parameters cleared whenever this tab changes. */
  clearParams?: readonly string[];
}

/**
 * Syncs validated tabs with bookmarks, browser history, and programmatic
 * router navigation, preserving unrelated query parameters and anchors.
 * Intentionally avoids React Router hooks so standalone page tests without a
 * router remain compatible. Re-selecting a tab adds no history.
 */
export function useUrlSyncedAdminTab<T extends string>(
  tabIds: readonly T[],
  fallback: T,
  options?: UseUrlSyncedAdminTabOptions,
): [T, (next: string) => void] {
  const paramName = options?.paramName ?? "tab";
  const clearParamsKey = options?.clearParams?.join("\0") ?? "";

  const resolve = useCallback(
    (candidate: string | null | undefined): T => {
      if (candidate && tabIds.includes(candidate as T)) {
        return candidate as T;
      }
      return fallback;
    },
    [fallback, tabIds],
  );

  const [activeTab, setActiveTab] = useState<T>(() => {
    if (typeof window === "undefined") return fallback;
    return resolve(new URLSearchParams(window.location.search).get(paramName));
  });

  useEffect(() => {
    if (typeof window === "undefined") return;
    const syncFromUrl = () =>
      setActiveTab(
        resolve(new URLSearchParams(window.location.search).get(paramName)),
      );
    // A retained panel can reactivate after history changed while it was hidden.
    syncFromUrl();
    window.addEventListener("popstate", syncFromUrl);
    window.addEventListener(ADMIN_TAB_SYNC_EVENT, syncFromUrl);
    return () => {
      window.removeEventListener("popstate", syncFromUrl);
      window.removeEventListener(ADMIN_TAB_SYNC_EVENT, syncFromUrl);
    };
  }, [paramName, resolve]);

  const setSyncedTab = useCallback(
    (next: string) => {
      const resolved = resolve(next);
      setActiveTab(resolved);
      if (typeof window === "undefined") return;
      const url = new URL(window.location.href);
      if (resolved === fallback) {
        url.searchParams.delete(paramName);
      } else {
        url.searchParams.set(paramName, resolved);
      }
      if (clearParamsKey) {
        for (const param of clearParamsKey.split("\0")) {
          if (param) url.searchParams.delete(param);
        }
      }
      if (url.href !== window.location.href) {
        window.history.pushState(
          window.history.state,
          "",
          `${url.pathname}${url.search}${url.hash}`,
        );
      }
    },
    [clearParamsKey, fallback, paramName, resolve],
  );

  return [activeTab, setSyncedTab];
}
