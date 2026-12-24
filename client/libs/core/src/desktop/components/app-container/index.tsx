/**
 * AppContainer — the root visual shell for every page in the application.
 *
 * Applies platform-specific background effects (noisy texture, macOS vibrancy
 * blur) based on user preferences and then renders the appropriate layout
 * component:
 *
 * - **DesktopLayout** (Electron): tabs header bar at the top with sidebar-
 *   switch and navigation buttons, followed by the sidebar + main content area.
 * - **BrowserLayout** (web): sidebar + main area. The open-in-app flow stays
 *   available through dedicated routes and commands, but workspace work
 *   surfaces must not be covered by a global promotional overlay.
 *
 * The `fallback` prop preserves the stable sidebar shell while the workspace
 * is loading, preventing identity flicker and layout shifts.
 *
 * `MainContainer` is the actual scrolling content region. It exposes several
 * `data-*` attributes (`data-client-border`, `data-side-bar-open`, etc.) that
 * drive Facade-owned layout adjustments.
 */
import { useDeviceSettingHelper } from "@myoxus/core/components/hooks/myoxus/use-device-setting-helper";
import { MyoxusCommandRegistry } from "@myoxus/core/commands";
import type { KeymapPreset } from "@myoxus/core/commands/keybindings";
import { useUserPreferences } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import { useSystemOnline } from "@myoxus/core/components/hooks/use-system-online";
import { NavigateContext } from "@myoxus/core/components/hooks/use-navigate-helper";
import { RootAppSidebar } from "@myoxus/core/components/root-app-sidebar";
import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import {
  AppSidebarFallback,
  AppSidebarToggle,
} from "@myoxus/core/modules/app-sidebar/views";
import { AppTabsHeader } from "@myoxus/core/modules/app-tabs-header";
import { NavigationButtons } from "@myoxus/core/modules/navigation";
import {
  AuthService,
  WorkspaceServerService,
  ServersService,
} from "@myoxus/core/modules/server";
import {
  buildSignInUrl,
  sanitizeAuthRedirectTarget,
} from "../../pages/auth/common";
import type { ServerConfig } from "@myoxus/core/modules/server/types";
import { UrlService } from "@myoxus/core/modules/url";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import { CloseIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useServiceOptional } from "@myoxus/infra";
import type {
  DocFrontendState,
  TransportConnectionState,
} from "@myoxus/storage";
import {
  Alert,
  AppContainerBannerSlot,
  AppContainerBody,
  AppContainerDesktopMain,
  AppContainerDesktopTabsHeader,
  AppContainerLayout,
  AppContainerRoot,
  AppMainRegion,
  AppSkipToContentLink,
  Button,
  Group,
  IconButton,
  MyoxusText,
} from "@myoxus/ui-facade";
import {
  forwardRef,
  type HTMLAttributes,
  type PropsWithChildren,
  type ReactElement,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import semver from "semver";

const dismissedCompatibilityBanners = new Set<string>();
let pendingReauthWorkspaceId: string | null = null;

/** Reset in-memory session dismissals and re-auth tracking for tests. */
export function resetDismissedDesktopCompatibilityBanners(): void {
  dismissedCompatibilityBanners.clear();
  pendingReauthWorkspaceId = null;
}

/** Normalize optional leading `v` and validate SemVer parity with server `room.rs`. */
export function normalizeSemverVersion(raw: string | undefined): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  // `semver.valid` accepts at most one leading `v` (matching server `room.rs`
  // `strip_prefix('v')` + `Version::parse`) and rejects `"vv..."` / `"v ..."`.
  return semver.valid(trimmed);
}

function readLiveDataSafely<T>(
  liveData: LiveData<T> | null | undefined,
): T | null {
  if (!liveData) return null;
  try {
    const value =
      typeof liveData.reactGetSnapshot === "function"
        ? liveData.reactGetSnapshot()
        : liveData.getValue();
    return value ?? null;
  } catch {
    return null;
  }
}

/**
 * Subscribe to a `LiveData` stream via `useSyncExternalStore` without throwing
 * `PoisonedError` into React render if the upstream errors (for example, when a
 * server config entry is absent or removed). Guarantees synchronous, tear-free
 * reads on server switches so stale banners never flash for another server.
 */
function useSafeLiveDataValue<T>(
  liveData: LiveData<T> | null | undefined,
): T | null {
  const subscribe = useCallback(
    (onStoreChange: () => void) => {
      if (!liveData) return () => {};
      let subscribed = false;
      try {
        const subscription = liveData.subscribe({
          next: () => {
            if (subscribed) onStoreChange();
          },
          error: () => {
            if (subscribed) onStoreChange();
          },
        });
        subscribed = true;
        return () => {
          subscription.unsubscribe();
        };
      } catch {
        return () => {};
      }
    },
    [liveData],
  );

  const getSnapshot = useCallback(
    () => readLiveDataSafely(liveData),
    [liveData],
  );

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/**
 * Return `true` only when both versions are valid SemVer strings and the
 * running Desktop app is strictly below the server's `minDesktopVersion` floor.
 */
export function isDesktopVersionBelowFloor(
  currentVersion: string | undefined,
  minDesktopVersion: string | undefined,
): boolean {
  const current = normalizeSemverVersion(currentVersion);
  const minimum = normalizeSemverVersion(minDesktopVersion);
  if (!current || !minimum) {
    return false;
  }
  return semver.lt(current, minimum);
}

/** Resolve an `http:`/`https:` download URL, preferring the server's configured URL. */
export function resolveCompatibilityDownloadUrl(
  serverDownloadUrl: string | undefined,
  fallbackUrl: string | undefined = BUILD_CONFIG.downloadUrl,
): string | null {
  for (const candidate of [serverDownloadUrl, fallbackUrl]) {
    if (typeof candidate !== "string") continue;
    const trimmed = candidate.trim();
    if (!trimmed) continue;
    try {
      const parsed = new URL(trimmed);
      if (parsed.protocol === "https:" || parsed.protocol === "http:") {
        return parsed.toString();
      }
    } catch {
      // Ignore invalid URL candidates and fall back safely.
    }
  }
  return null;
}

/**
 * Calm, non-destructive Electron-only compatibility notice mounted in
 * `DesktopLayout`'s vertical banner slot. Never renders in Browser Web,
 * never blocks sessions or drops registered servers, and gracefully stays
 * hidden when connected to older servers without `clientCompatibility`.
 */
export function DesktopCompatibilityBanner() {
  const t = useI18n();
  const workspaceServerService = useServiceOptional(WorkspaceServerService);
  const serversService = useServiceOptional(ServersService);
  const urlService = useServiceOptional(UrlService);
  const workspaceServer = useLiveData(workspaceServerService?.server$);
  const selectedServerId = useLiveData(serversService?.selectedServerId$);
  const servers = useLiveData(serversService?.servers$);
  const activeServer =
    workspaceServer ??
    (selectedServerId
      ? servers?.find((server) => server.id === selectedServerId)
      : undefined);
  const serverConfig = useSafeLiveDataValue<ServerConfig>(
    activeServer?.config$,
  );
  const [, setDismissRevision] = useState(0);

  const minDesktopVersion =
    serverConfig?.clientCompatibility?.minDesktopVersion;
  const currentVersion = BUILD_CONFIG.appVersion;
  const dismissKey =
    activeServer && minDesktopVersion
      ? `${activeServer.id}:${minDesktopVersion}`
      : null;
  const downloadHref = resolveCompatibilityDownloadUrl(
    serverConfig?.downloadUrl,
  );

  const handleOpenDownload = useCallback(() => {
    if (!downloadHref) return;
    urlService?.openExternal(downloadHref);
  }, [downloadHref, urlService]);

  const handleDismiss = useCallback(() => {
    if (!dismissKey) return;
    dismissedCompatibilityBanners.add(dismissKey);
    setDismissRevision((rev) => rev + 1);
  }, [dismissKey]);

  if (!BUILD_CONFIG.isElectron) {
    return null;
  }
  if (
    !minDesktopVersion ||
    !dismissKey ||
    dismissedCompatibilityBanners.has(dismissKey) ||
    !isDesktopVersionBelowFloor(currentVersion, minDesktopVersion)
  ) {
    return null;
  }

  return (
    <AppContainerBannerSlot data-testid="desktop-compatibility-banner">
      <Alert
        color="myoxusWarning"
        px="md"
        py="xs"
        radius={0}
        role="status"
        variant="light"
      >
        <Group align="center" gap="sm" justify="space-between" wrap="wrap">
          <MyoxusText
            component="span"
            flex="1 1 auto"
            miw={0}
            typographySlot="body-small"
          >
            {t["com.myoxus.desktop.compatibility.update-recommended"]({
              currentVersion,
              minVersion: minDesktopVersion,
            })}
          </MyoxusText>
          <Group align="center" gap="xs" wrap="nowrap">
            {downloadHref && urlService ? (
              <Button
                data-testid="desktop-compatibility-banner-download"
                onClick={handleOpenDownload}
                variant="secondary"
              >
                {t["com.myoxus.appUpdater.downloadUpdate"]()}
              </Button>
            ) : null}
            <IconButton
              aria-label={t["com.myoxus.common.dismiss"]()}
              data-testid="desktop-compatibility-banner-dismiss"
              icon={<CloseIcon />}
              onClick={handleDismiss}
              size="default"
              variant="plain"
            />
          </Group>
        </Group>
      </Alert>
    </AppContainerBannerSlot>
  );
}

export type BrowserConnectionBannerKind =
  | "hidden"
  | "offline"
  | "reconnecting"
  | "reconnecting_pending"
  | "error"
  | "auth_required";

/**
 * Derive the workspace-wide Browser Web connectivity banner state.
 * Stays hidden during normal initial `"connecting"` and `"connected"` states so
 * cold loads never flash transient banners; surfaces calm recovery prompts on
 * offline, reconnecting, transport error, or expired-session (`auth_required`)
 * states.
 */
export function deriveBrowserConnectionBannerState(
  connectionState: TransportConnectionState | null,
  docState: Pick<DocFrontendState, "synced" | "updating" | "syncing"> | null,
  online: boolean,
): { kind: BrowserConnectionBannerKind; attempt: number } {
  if (connectionState?.phase === "auth_required") {
    return { kind: "auth_required", attempt: connectionState.retryAttempt };
  }
  if (!online || connectionState?.phase === "offline") {
    return { kind: "offline", attempt: connectionState?.retryAttempt ?? 0 };
  }
  if (
    !connectionState ||
    connectionState.phase === "connected" ||
    connectionState.phase === "connecting"
  ) {
    return { kind: "hidden", attempt: 0 };
  }
  if (connectionState.phase === "reconnecting") {
    const hasPending = Boolean(
      docState &&
      (!docState.synced || docState.updating || docState.syncing > 0),
    );
    return {
      kind: hasPending ? "reconnecting_pending" : "reconnecting",
      attempt: Math.max(connectionState.retryAttempt, 1),
    };
  }
  return { kind: "error", attempt: connectionState.retryAttempt };
}

/**
 * Workspace-wide Browser Web connectivity and session-expiry banner mounted in
 * `BrowserLayout`'s vertical `AppContainerBannerSlot` above the sidebar + main
 * row so it stays visible across Home, All Content, Databases, and Document
 * Editor without rendering sideways or clipping `DocumentStatusBar`.
 */
export function BrowserConnectionBanner() {
  const t = useI18n();
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const workspaceServerService = useServiceOptional(WorkspaceServerService);
  const serversService = useServiceOptional(ServersService);
  const navigate = useContext(NavigateContext);
  const online = useSystemOnline();

  const workspaceServer = useLiveData(workspaceServerService?.server$);
  const selectedServerId = useLiveData(serversService?.selectedServerId$);
  const servers = useLiveData(serversService?.servers$);
  const activeServer =
    workspaceServer ??
    (selectedServerId
      ? servers?.find((server) => server.id === selectedServerId)
      : servers?.[0]);
  const authService = useMemo(() => {
    try {
      return activeServer?.scope.framework.get(AuthService) ?? null;
    } catch {
      return null;
    }
  }, [activeServer]);
  const authStatus = useSafeLiveDataValue(authService?.session.status$);

  const hasCloudEngine = Boolean(
    !BUILD_CONFIG.isElectron &&
    workspace &&
    workspace.flavour !== "local" &&
    workspace.engine &&
    (workspace.engine.started === undefined ||
      Boolean(workspace.engine.client)),
  );
  const connectionState = useLiveData(
    useMemo(
      () =>
        hasCloudEngine && workspace
          ? LiveData.from(workspace.engine.connection.state$, null)
          : null,
      [hasCloudEngine, workspace],
    ),
  );
  const docState = useLiveData(
    useMemo(
      () =>
        hasCloudEngine && workspace
          ? LiveData.from(workspace.engine.doc.state$, null)
          : null,
      [hasCloudEngine, workspace],
    ),
  );
  const numberFormatter = useMemo(
    () => new Intl.NumberFormat(t.language),
    [t.language],
  );

  // Keep AuthSession untouched when `auth_required` arrives so we do not emit
  // `AccountLoggedOut` and forcibly unmount the user's open document before
  // they choose to sign in. Revalidate on explicit Sign in click (so stale
  // cached `"authenticated"` clears and `/sign-in` never bounces back), and
  // reconnect a pooled/sibling worker once authentication returns (bounded to
  // one attempt per re-auth cycle).
  const sawUnauthenticatedRef = useRef(false);
  const autoReconnectedRef = useRef(false);
  const phase = connectionState?.phase;
  const isAuthRequired = hasCloudEngine && phase === "auth_required";

  useEffect(() => {
    if (phase === "connected") {
      sawUnauthenticatedRef.current = false;
      autoReconnectedRef.current = false;
      if (workspace && pendingReauthWorkspaceId === workspace.id) {
        pendingReauthWorkspaceId = null;
      }
    }
  }, [phase, workspace]);

  useEffect(() => {
    if (!isAuthRequired || !workspace) {
      return;
    }
    if (authStatus === "unauthenticated") {
      sawUnauthenticatedRef.current = true;
      autoReconnectedRef.current = false;
      return;
    }
    const returningFromSignIn = pendingReauthWorkspaceId === workspace.id;
    if (
      authStatus === "authenticated" &&
      (sawUnauthenticatedRef.current || returningFromSignIn) &&
      !autoReconnectedRef.current
    ) {
      autoReconnectedRef.current = true;
      if (returningFromSignIn) {
        pendingReauthWorkspaceId = null;
      }
      void workspace.engine.connection.reconnect().catch(() => {});
    }
  }, [authStatus, isAuthRequired, workspace]);

  const handleReconnect = useCallback(() => {
    if (!hasCloudEngine || !workspace) return;
    void workspace.engine.connection.reconnect().catch(() => {});
  }, [hasCloudEngine, workspace]);

  const handleSignIn = useCallback(async () => {
    const rawRedirectPath =
      typeof window !== "undefined"
        ? `${window.location.pathname}${window.location.search}${window.location.hash}`
        : undefined;
    const redirectUri = sanitizeAuthRedirectTarget(rawRedirectPath);
    const target = buildSignInUrl({ redirectUri });

    if (authService) {
      const statusBefore = readLiveDataSafely(authService.session.status$);
      if (statusBefore === "authenticated") {
        let latestStatus: string | null = statusBefore;
        const subscription = authService.session.status$.subscribe((next) => {
          latestStatus = next;
        });
        const controller = new AbortController();
        const timeout = setTimeout(() => controller.abort(), 3000);
        try {
          await authService.session.waitForRevalidation(controller.signal);
        } catch {
          // Proceed to sign-in navigation if revalidation was aborted.
        } finally {
          clearTimeout(timeout);
          subscription.unsubscribe();
        }
        if (
          !controller.signal.aborted &&
          latestStatus === "authenticated" &&
          hasCloudEngine &&
          workspace
        ) {
          void workspace.engine.connection.reconnect().catch(() => {});
          return;
        }
      }
    }
    if (workspace) {
      pendingReauthWorkspaceId = workspace.id;
    }
    if (navigate) {
      void navigate(target);
    } else if (typeof window !== "undefined") {
      window.location.assign(target);
    }
  }, [authService, hasCloudEngine, navigate, workspace]);

  if (!hasCloudEngine) {
    return null;
  }

  const banner = deriveBrowserConnectionBannerState(
    connectionState,
    docState,
    online,
  );
  if (banner.kind === "hidden") {
    return null;
  }

  const isUrgent = banner.kind === "auth_required" || banner.kind === "error";
  const formattedAttempt = numberFormatter.format(banner.attempt);
  const message =
    banner.kind === "auth_required"
      ? t["com.myoxus.connection.banner.auth-required"]()
      : banner.kind === "offline"
        ? t["com.myoxus.connection.banner.offline"]()
        : banner.kind === "reconnecting_pending"
          ? t["com.myoxus.connection.banner.reconnecting-pending"]({
              attempt: formattedAttempt,
            })
          : banner.kind === "reconnecting"
            ? t["com.myoxus.connection.banner.reconnecting"]({
                attempt: formattedAttempt,
              })
            : t["com.myoxus.connection.banner.error"]();

  return (
    <AppContainerBannerSlot
      data-testid="browser-connection-banner"
      data-connection-state={banner.kind}
    >
      <Alert
        color={isUrgent ? "myoxusError" : "myoxusWarning"}
        px="md"
        py="xs"
        radius={0}
        role={isUrgent ? "alert" : "status"}
        variant="light"
      >
        <Group align="center" gap="sm" justify="space-between" wrap="wrap">
          <MyoxusText
            component="span"
            flex="1 1 auto"
            miw={0}
            tone="primary"
            typographySlot="body-small"
          >
            {message}
          </MyoxusText>
          <Group align="center" gap="xs" wrap="nowrap">
            {banner.kind === "auth_required" ? (
              <Button
                data-testid="browser-connection-banner-sign-in"
                onClick={handleSignIn}
                variant="primary"
              >
                {t["com.myoxus.auth.sign.in"]()}
              </Button>
            ) : (
              <Button
                data-testid="browser-connection-banner-reconnect"
                onClick={handleReconnect}
                variant="secondary"
              >
                {t["com.myoxus.connection.action.reconnect-now"]()}
              </Button>
            )}
          </Group>
        </Group>
      </Alert>
    </AppContainerBannerSlot>
  );
}

/**
 * Root application container component.
 *
 * Wraps everything inside the per-page layout shell. Applies background-effect
 * CSS classes based on the current `appSettings` and delegates the actual
 * structure to `LayoutComponent` (Electron vs. browser variant).
 *
 * @param children - Page content to render inside the main area.
 * @param className - Optional additional CSS class for the root element.
 * @param fallback - When `true` renders the stable loading shell instead of
 *   the workspace navigation. Use during workspace loading.
 */
export const AppContainer = ({
  children,
  className,
  fallback = false,
  ...rest
}: PropsWithChildren<{
  className?: string;
  fallback?: boolean;
}>) => {
  const { deviceSettings } = useDeviceSettingHelper();
  const { effectivePreferences, updatePreferences } = useUserPreferences();

  useEffect(() => {
    if (!effectivePreferences) return;
    const serverPreset: KeymapPreset =
      effectivePreferences.keymapPreset === "obsidian" ? "obsidian" : "default";
    const serverOverrides: Record<string, string | null> = {};
    for (const entry of effectivePreferences.hotkeyOverrides ?? []) {
      serverOverrides[entry.commandId] = entry.binding ?? null;
    }
    MyoxusCommandRegistry.hydrateFromServer(serverPreset, serverOverrides);
  }, [
    effectivePreferences,
    effectivePreferences?.hotkeyOverrides,
    effectivePreferences?.keymapPreset,
  ]);

  useEffect(() => {
    MyoxusCommandRegistry.setPersistenceHandler((patch) => {
      const input: Parameters<typeof updatePreferences>[0] = {};
      if (patch.keymapPreset !== undefined) {
        input.keymapPreset = patch.keymapPreset;
      }
      if (patch.hotkeyOverrides !== undefined) {
        input.hotkeyOverrides =
          patch.hotkeyOverrides === null
            ? null
            : Object.entries(patch.hotkeyOverrides).map(
                ([commandId, binding]) => ({
                  commandId,
                  binding,
                }),
              );
      }
      void updatePreferences(input).catch(() => {});
    });
    return () => {
      MyoxusCommandRegistry.setPersistenceHandler(null);
    };
  }, [updatePreferences]);

  const noisyBackground =
    BUILD_CONFIG.isElectron && (effectivePreferences?.noisyBackground ?? true);
  const blurBackground =
    BUILD_CONFIG.isElectron &&
    environment.isMacOs &&
    deviceSettings.enableBlurBackground;
  return (
    <AppContainerRoot
      {...rest}
      className={className}
      noisyBackground={noisyBackground}
      translucent={blurBackground}
    >
      <LayoutComponent fallback={fallback}>{children}</LayoutComponent>
    </AppContainerRoot>
  );
};

/**
 * Electron-specific app layout.
 *
 * Renders the native-style tab header bar (containing the sidebar switch and
 * back/forward navigation buttons) above the sidebar + main-content row.
 * The sidebar switch and navigation buttons are only shown inside workspace
 * routes where `WorkspaceService` is available.
 */
const DesktopLayout = ({
  children,
  fallback = false,
}: PropsWithChildren<{ fallback?: boolean }>) => {
  const t = useI18n();
  const workspaceService = useServiceOptional(WorkspaceService);
  const isInWorkspace = !!workspaceService;
  return (
    <AppContainerLayout variant="desktop">
      <AppSkipToContentLink>
        {t["com.myoxus.a11y.skip-to-content"]()}
      </AppSkipToContentLink>
      <AppContainerDesktopTabsHeader>
        <AppTabsHeader
          left={
            <>
              {isInWorkspace && <AppSidebarToggle />}
              {isInWorkspace && <NavigationButtons />}
            </>
          }
        />
      </AppContainerDesktopTabsHeader>
      {BUILD_CONFIG.isElectron ? <DesktopCompatibilityBanner /> : null}
      <AppContainerDesktopMain>
        {fallback ? (
          <AppSidebarFallback />
        ) : (
          isInWorkspace && <RootAppSidebar />
        )}
        <MainContainer>{children}</MainContainer>
      </AppContainerDesktopMain>
    </AppContainerLayout>
  );
};

/**
 * Browser (web) app layout.
 *
 * Browser workspace layout. It intentionally avoids global promotional
 * overlays so editor surfaces, database grids and document embeds remain
 * unobstructed in Web.
 */
const BrowserLayout = ({
  children,
  fallback = false,
}: PropsWithChildren<{ fallback?: boolean }>) => {
  const t = useI18n();
  const workspaceService = useServiceOptional(WorkspaceService);
  const isInWorkspace = !!workspaceService;

  return (
    <AppContainerLayout variant="browser">
      <AppSkipToContentLink>
        {t["com.myoxus.a11y.skip-to-content"]()}
      </AppSkipToContentLink>
      {!BUILD_CONFIG.isElectron ? <BrowserConnectionBanner /> : null}
      <AppContainerBody>
        {fallback ? (
          <AppSidebarFallback />
        ) : (
          isInWorkspace && <RootAppSidebar />
        )}
        <MainContainer>{children}</MainContainer>
      </AppContainerBody>
    </AppContainerLayout>
  );
};

/**
 * Selects the correct layout at build time.
 * Electron builds get `DesktopLayout`; all other targets get `BrowserLayout`.
 */
const LayoutComponent = BUILD_CONFIG.isElectron ? DesktopLayout : BrowserLayout;

/**
 * Scrollable main content region.
 *
 * Exposes several `data-*` attributes consumed by CSS:
 * - `data-is-desktop` — `true` in Electron builds.
 * - `data-client-border` — mirrors the user's "client border" preference.
 * - `data-side-bar-open` — `true` when the sidebar is open inside a workspace.
 * - `data-transparent` — reserved for future translucent-mode support.
 */
type MainContainerProps = PropsWithChildren<
  HTMLAttributes<HTMLElement> & {
    "data-myoxus-ui-role"?: string;
  }
>;

const MainContainer = forwardRef<HTMLElement, MainContainerProps>(
  function MainContainer(
    {
      className,
      children,
      "data-myoxus-ui-role": uiRole = "app-main",
      ...props
    },
    ref,
  ): ReactElement {
    const workspaceService = useServiceOptional(WorkspaceService);
    const isInWorkspace = !!workspaceService;
    const { deviceSettings } = useDeviceSettingHelper();
    const appSidebarService = useServiceOptional(AppSidebarService)?.sidebar;
    const open = useLiveData(appSidebarService?.open$) ?? false;

    return (
      <AppMainRegion
        {...props}
        className={className}
        isDesktop={BUILD_CONFIG.isElectron}
        transparent={false}
        clientBorder={deviceSettings.clientBorder}
        data-myoxus-ui-role={uiRole}
        sideBarOpen={open && isInWorkspace}
        data-testid="main-container"
        ref={ref}
      >
        {children}
      </AppMainRegion>
    );
  },
);

MainContainer.displayName = "MainContainer";
