/**
 * Keeps Admin's color mode aligned with the authenticated account's
 * server-owned user preference (`currentUser.preferences.effectiveValues.colorMode`),
 * matching Browser Web's `ThemeObserver`.
 *
 * The actual theme, typography and color tokens are delivered through
 * `/api/branding/theme.css`. Do not project those values as inline styles here:
 * inline `documentElement.style` variables outrank the stylesheet's
 * `[data-theme='dark']` blocks and can make dark-mode form controls unreadable.
 */
import { getUserPreferencesQuery } from "@myoxus/graphql";
import { useMyoxusTheme } from "@myoxus/ui-facade/provider";
import { useEffect, useRef } from "react";

import { useQuery } from "../../use-query";
import { isThemeMode, type ThemeMode } from "../theme/theme-contract";

let activeColorModeSyncMounts = 0;
let pendingColorModeWrites = 0;
let latestServerColorMode: ThemeMode | undefined;

/**
 * Tracks an in-flight `updateUserPreferencesMutation` color-mode write from
 * Admin UI so stale/initial `getUserPreferencesQuery` responses record the
 * server mode without flickering or reverting the user's optimistic selection.
 */
export function beginColorModeWrite(): void {
  pendingColorModeWrites += 1;
}

export function endColorModeWrite(): void {
  pendingColorModeWrites = Math.max(0, pendingColorModeWrites - 1);
}

export function recordServerColorMode(mode: ThemeMode): void {
  if (activeColorModeSyncMounts > 0) {
    latestServerColorMode = mode;
  }
}

export function getLatestServerColorMode(): ThemeMode | undefined {
  return latestServerColorMode;
}

export function AdminColorModeSync() {
  const { data } = useQuery(
    { query: getUserPreferencesQuery },
    { revalidateOnFocus: true },
  );
  const { theme, setTheme } = useMyoxusTheme();
  const lastSyncedServerRevisionRef = useRef<string | undefined>(undefined);
  const rawMode = data?.currentUser?.preferences?.effectiveValues?.colorMode;
  const serverMode = isThemeMode(rawMode) ? rawMode : undefined;
  const serverUpdatedAt = data?.currentUser?.preferences?.updatedAt ?? "";

  useEffect(() => {
    activeColorModeSyncMounts += 1;
    return () => {
      activeColorModeSyncMounts = Math.max(0, activeColorModeSyncMounts - 1);
      if (activeColorModeSyncMounts === 0) {
        latestServerColorMode = undefined;
      }
    };
  }, []);

  useEffect(() => {
    if (!serverMode) {
      return;
    }
    if (latestServerColorMode === undefined) {
      latestServerColorMode = serverMode;
    }
    const revisionKey = `${serverMode}|${serverUpdatedAt}`;
    if (revisionKey === lastSyncedServerRevisionRef.current) {
      return;
    }
    lastSyncedServerRevisionRef.current = revisionKey;
    latestServerColorMode = serverMode;
    if (pendingColorModeWrites > 0) {
      return;
    }
    if (theme !== serverMode) {
      setTheme(serverMode);
    }
  }, [serverMode, serverUpdatedAt, setTheme, theme]);

  return null;
}
