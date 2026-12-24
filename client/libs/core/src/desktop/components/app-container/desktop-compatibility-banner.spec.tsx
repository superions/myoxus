// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { NavigateContext } from "@myoxus/core/components/hooks/use-navigate-helper";
import {
  AuthService,
  ServersService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import type { ServerConfig } from "@myoxus/core/modules/server/types";
import { UrlService } from "@myoxus/core/modules/url";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { ServerDeploymentType } from "@myoxus/graphql";
import { Framework, FrameworkRoot, LiveData } from "@myoxus/infra";
import type {
  DocFrontendState,
  TransportConnectionState,
} from "@myoxus/storage";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Profiler } from "react";
import { BehaviorSubject, throwError } from "rxjs";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import {
  BrowserConnectionBanner,
  deriveBrowserConnectionBannerState,
  DesktopCompatibilityBanner,
  isDesktopVersionBelowFloor,
  resetDismissedDesktopCompatibilityBanners,
  resolveCompatibilityDownloadUrl,
} from "./index";

vi.mock("@myoxus/i18n", async () =>
  (
    await import("../../../modules/database/test-i18n-mock")
  ).createDatabaseTestI18nModule(),
);

function createConfig(overrides: Partial<ServerConfig> = {}): ServerConfig {
  return {
    serverName: "Myoxus Server",
    type: ServerDeploymentType.Standalone,
    features: [],
    oauthProviders: [],
    credentialsRequirement: {
      password: { minLength: 8, maxLength: 128 },
    },
    version: "1.0.0",
    ...overrides,
  };
}

function renderBanner({
  isElectron,
  appVersion,
  serverConfig,
  config$,
  serverId = "server-1",
  useWorkspaceServer = false,
  provideUrlService = true,
}: {
  isElectron: boolean;
  appVersion: string;
  serverConfig?: ServerConfig | null;
  config$?: LiveData<ServerConfig>;
  serverId?: string;
  useWorkspaceServer?: boolean;
  provideUrlService?: boolean;
}) {
  vi.stubGlobal("BUILD_CONFIG", {
    ...BUILD_CONFIG,
    isElectron,
    appVersion,
    downloadUrl: "https://downloads.myoxus.example/desktop",
  });

  const openExternal = vi.fn();
  const effectiveConfig$ =
    config$ ??
    (serverConfig !== undefined
      ? new LiveData<ServerConfig>(serverConfig as ServerConfig)
      : undefined);
  const fakeServer = effectiveConfig$
    ? {
        id: serverId,
        baseUrl: "https://myoxus.example",
        config$: effectiveConfig$,
      }
    : undefined;

  const framework = new Framework();
  if (provideUrlService) {
    framework.service(UrlService, {
      openExternal,
    } as unknown as UrlService);
  }
  framework.service(ServersService, {
    selectedServerId$: new LiveData<string | undefined>(
      useWorkspaceServer ? undefined : fakeServer?.id,
    ),
    servers$: new LiveData(fakeServer ? [fakeServer] : []),
  } as unknown as ServersService);
  if (useWorkspaceServer && fakeServer) {
    framework.service(WorkspaceServerService, {
      server$: new LiveData(fakeServer),
    } as unknown as WorkspaceServerService);
  }

  const provider = framework.provider();
  const rendered = render(
    <MyoxusUIProvider env="test">
      <FrameworkRoot framework={provider}>
        <DesktopCompatibilityBanner />
      </FrameworkRoot>
    </MyoxusUIProvider>,
  );

  return { ...rendered, openExternal };
}

beforeEach(() => {
  resetDismissedDesktopCompatibilityBanners();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("DesktopCompatibilityBanner", () => {
  test("semver helper matches server floor semantics including leading v, prereleases, and build metadata", () => {
    expect(isDesktopVersionBelowFloor("0.42.7", "0.41.5")).toBe(false);
    expect(isDesktopVersionBelowFloor("0.41.5", "0.41.5")).toBe(false);
    expect(isDesktopVersionBelowFloor("v0.41.5", "0.41.5")).toBe(false);
    expect(isDesktopVersionBelowFloor("0.41.4", "0.41.5")).toBe(true);
    expect(isDesktopVersionBelowFloor("0.41.4+build.1", "0.41.5")).toBe(true);
    expect(isDesktopVersionBelowFloor("0.41.5+build.1", "0.41.5")).toBe(false);
    expect(isDesktopVersionBelowFloor("0.41.5-beta.1", "0.41.5")).toBe(true);
    expect(isDesktopVersionBelowFloor("vv0.41.4", "0.41.5")).toBe(false);
    expect(isDesktopVersionBelowFloor("v 0.41.4", "0.41.5")).toBe(false);
    expect(isDesktopVersionBelowFloor("invalid", "0.41.5")).toBe(false);
    expect(isDesktopVersionBelowFloor("0.41.4", undefined)).toBe(false);
  });

  test("rejects unsafe download URL schemes and falls back cleanly", () => {
    expect(
      resolveCompatibilityDownloadUrl(
        "javascript:alert(1)",
        "https://downloads.example/desktop",
      ),
    ).toBe("https://downloads.example/desktop");
    expect(
      resolveCompatibilityDownloadUrl(
        "https://custom.example/download",
        "https://downloads.example/desktop",
      ),
    ).toBe("https://custom.example/download");
    expect(
      resolveCompatibilityDownloadUrl(
        "javascript:alert(1)",
        "file:///etc/passwd",
      ),
    ).toBeNull();
  });

  test("stays hidden when Desktop meets the server compatibility floor (including 1.0.0 server with 0.42.7 Desktop)", () => {
    renderBanner({
      isElectron: true,
      appVersion: "0.42.7",
      serverConfig: createConfig({
        version: "1.0.0",
        clientCompatibility: {
          minDesktopVersion: "0.41.5",
          minWebSocketProtocolVersion: "0.41.5",
        },
      }),
    });

    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();
  });

  test("stays hidden when connected to an older 0.42.x server without clientCompatibility", () => {
    renderBanner({
      isElectron: true,
      appVersion: "0.41.4",
      serverConfig: createConfig({
        version: "0.42.6",
        clientCompatibility: undefined,
      }),
    });

    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();
  });

  test("renders non-blocking warning in Electron when below minDesktopVersion, opens download URL, and dismisses cleanly", () => {
    const { openExternal, unmount } = renderBanner({
      isElectron: true,
      appVersion: "0.41.4",
      useWorkspaceServer: true,
      serverConfig: createConfig({
        downloadUrl: "https://ops.example/downloads",
        clientCompatibility: {
          minDesktopVersion: "0.41.5",
          minWebSocketProtocolVersion: "0.41.5",
        },
      }),
    });

    const banner = screen.getByTestId("desktop-compatibility-banner");
    expect(banner.getAttribute("data-myoxus-ui-role")).toBe(
      "app-container-banner-slot",
    );
    const status = screen.getByRole("status");
    expect(status.textContent).toContain("0.41.5");
    expect(status.textContent).toContain("0.41.4");

    fireEvent.click(
      screen.getByTestId("desktop-compatibility-banner-download"),
    );
    expect(openExternal).toHaveBeenCalledWith("https://ops.example/downloads");

    fireEvent.click(screen.getByTestId("desktop-compatibility-banner-dismiss"));
    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();

    // Dismissal stays active across route/view remounts in the same session.
    unmount();
    renderBanner({
      isElectron: true,
      appVersion: "0.41.4",
      useWorkspaceServer: true,
      serverConfig: createConfig({
        clientCompatibility: {
          minDesktopVersion: "0.41.5",
          minWebSocketProtocolVersion: "0.41.5",
        },
      }),
    });
    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();

    // A different server or raised compatibility floor still notifies.
    renderBanner({
      isElectron: true,
      appVersion: "0.41.4",
      serverId: "server-2",
      serverConfig: createConfig({
        clientCompatibility: {
          minDesktopVersion: "0.42.0",
          minWebSocketProtocolVersion: "0.41.5",
        },
      }),
    });
    expect(screen.getByTestId("desktop-compatibility-banner")).not.toBeNull();
  });

  test("never renders in Browser Web even when clientCompatibility exceeds appVersion", () => {
    renderBanner({
      isElectron: false,
      appVersion: "0.41.0",
      serverConfig: createConfig({
        clientCompatibility: {
          minDesktopVersion: "0.42.0",
          minWebSocketProtocolVersion: "0.41.5",
        },
      }),
    });

    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();
  });

  test("degrades safely to hidden on null or poisoned server config$ without crashing Electron shell", () => {
    const nullConfig$ = new LiveData<ServerConfig>(
      null as unknown as ServerConfig,
    );
    renderBanner({
      isElectron: true,
      appVersion: "0.41.0",
      config$: nullConfig$,
    });
    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();
    cleanup();

    const poisonedConfig$ = LiveData.from<ServerConfig>(
      throwError(() => new Error("Failed to load server config")),
      null as unknown as ServerConfig,
    );
    expect(() =>
      renderBanner({
        isElectron: true,
        appVersion: "0.41.0",
        config$: poisonedConfig$,
      }),
    ).not.toThrow();
    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();
  });

  test("omits download button when UrlService is unavailable", () => {
    renderBanner({
      isElectron: true,
      appVersion: "0.41.4",
      provideUrlService: false,
      serverConfig: createConfig({
        downloadUrl: "https://ops.example/downloads",
        clientCompatibility: {
          minDesktopVersion: "0.41.5",
          minWebSocketProtocolVersion: "0.41.5",
        },
      }),
    });

    expect(screen.getByTestId("desktop-compatibility-banner")).not.toBeNull();
    expect(
      screen.queryByTestId("desktop-compatibility-banner-download"),
    ).toBeNull();
  });

  test("never flashes a stale banner when switching from a dismissed incompatible server to a compatible server", () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: true,
      appVersion: "0.41.4",
      downloadUrl: "https://downloads.myoxus.example/desktop",
    });

    const serverA = {
      id: "server-a",
      baseUrl: "https://a.example",
      config$: new LiveData<ServerConfig>(
        createConfig({
          downloadUrl: "https://a.example/download",
          clientCompatibility: {
            minDesktopVersion: "0.42.0",
            minWebSocketProtocolVersion: "0.41.5",
          },
        }),
      ),
    };
    const serverB = {
      id: "server-b",
      baseUrl: "https://b.example",
      config$: new LiveData<ServerConfig>(
        createConfig({
          downloadUrl: "https://b.example/download",
          clientCompatibility: {
            minDesktopVersion: "0.41.0",
            minWebSocketProtocolVersion: "0.41.5",
          },
        }),
      ),
    };

    const selectedServerId$ = new LiveData<string | undefined>("server-a");
    const framework = new Framework();
    framework.service(UrlService, {
      openExternal: vi.fn(),
    } as unknown as UrlService);
    framework.service(ServersService, {
      selectedServerId$,
      servers$: new LiveData([serverA, serverB]),
    } as unknown as ServersService);

    const observedDuringSwitch: boolean[] = [];
    let trackingSwitch = false;

    render(
      <MyoxusUIProvider env="test">
        <FrameworkRoot framework={framework.provider()}>
          <Profiler
            id="desktop-compat-switch"
            onRender={() => {
              if (trackingSwitch) {
                observedDuringSwitch.push(
                  screen.queryByTestId("desktop-compatibility-banner") !== null,
                );
              }
            }}
          >
            <DesktopCompatibilityBanner />
          </Profiler>
        </FrameworkRoot>
      </MyoxusUIProvider>,
    );

    expect(screen.getByTestId("desktop-compatibility-banner")).not.toBeNull();
    fireEvent.click(screen.getByTestId("desktop-compatibility-banner-dismiss"));
    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();

    trackingSwitch = true;
    act(() => {
      selectedServerId$.next("server-b");
    });

    expect(observedDuringSwitch.length).toBeGreaterThan(0);
    expect(observedDuringSwitch).not.toContain(true);
    expect(screen.queryByTestId("desktop-compatibility-banner")).toBeNull();
  });
});

describe("BrowserConnectionBanner", () => {
  test("stays hidden during normal connecting/connected states and surfaces truthful reconnect & auth_required actions", () => {
    expect(
      deriveBrowserConnectionBannerState(
        { phase: "connecting", retryAttempt: 0, errorMessage: null },
        null,
        true,
      ),
    ).toEqual({ kind: "hidden", attempt: 0 });
    expect(
      deriveBrowserConnectionBannerState(
        { phase: "connected", retryAttempt: 0, errorMessage: null },
        { synced: true, updating: false, syncing: 0 },
        true,
      ),
    ).toEqual({ kind: "hidden", attempt: 0 });
    expect(
      deriveBrowserConnectionBannerState(
        { phase: "reconnecting", retryAttempt: 2, errorMessage: "drop" },
        { synced: false, updating: false, syncing: 1 },
        true,
      ),
    ).toEqual({ kind: "reconnecting_pending", attempt: 2 });

    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: false,
    });
    const connectionState$ = new BehaviorSubject<TransportConnectionState>({
      phase: "connected",
      retryAttempt: 0,
      errorMessage: null,
    });
    const docState$ = new BehaviorSubject<DocFrontendState>({
      total: 1,
      loaded: 1,
      updating: false,
      syncing: 0,
      synced: true,
      syncRetrying: false,
      syncErrorMessage: null,
    });
    const reconnect = vi.fn().mockResolvedValue(undefined);
    const navigate = vi.fn();

    const framework = new Framework();
    framework.service(WorkspaceService, {
      workspace: {
        id: "ws-web",
        flavour: "myoxus-cloud",
        engine: {
          doc: { state$: docState$ },
          connection: { state$: connectionState$, reconnect },
        },
      },
    } as unknown as WorkspaceService);

    render(
      <MyoxusUIProvider env="test">
        <FrameworkRoot framework={framework.provider()}>
          <NavigateContext.Provider value={navigate}>
            <BrowserConnectionBanner />
          </NavigateContext.Provider>
        </FrameworkRoot>
      </MyoxusUIProvider>,
    );

    expect(screen.queryByTestId("browser-connection-banner")).toBeNull();

    act(() => {
      docState$.next({ ...docState$.value, synced: false, syncing: 1 });
      connectionState$.next({
        phase: "reconnecting",
        retryAttempt: 3,
        errorMessage: "transport close",
      });
    });
    const banner = screen.getByTestId("browser-connection-banner");
    expect(banner.dataset.connectionState).toBe("reconnecting_pending");
    fireEvent.click(screen.getByTestId("browser-connection-banner-reconnect"));
    expect(reconnect).toHaveBeenCalledOnce();

    act(() => {
      connectionState$.next({
        phase: "auth_required",
        retryAttempt: 1,
        errorMessage: "AUTHENTICATION_REQUIRED",
      });
    });
    expect(
      screen.getByTestId("browser-connection-banner").dataset.connectionState,
    ).toBe("auth_required");
    expect(screen.getByRole("alert")).not.toBeNull();
    fireEvent.click(screen.getByTestId("browser-connection-banner-sign-in"));
    expect(navigate).toHaveBeenCalledWith(
      expect.stringMatching(/^\/sign-in\?redirect_uri=/),
    );
  });

  test("keeps AuthSession untouched on auth_required, revalidates on Sign in click, and auto-reconnects when session recovers", async () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: false,
    });
    const connectionState$ = new BehaviorSubject<TransportConnectionState>({
      phase: "connected",
      retryAttempt: 0,
      errorMessage: null,
    });
    const docState$ = new BehaviorSubject<DocFrontendState>({
      total: 1,
      loaded: 1,
      updating: false,
      syncing: 0,
      synced: true,
      syncRetrying: false,
      syncErrorMessage: null,
    });
    const authStatus$ = new LiveData<"authenticated" | "unauthenticated">(
      "authenticated",
    );
    const waitForRevalidation = vi.fn(async () => {
      authStatus$.next("unauthenticated");
    });
    const fakeAuthService = {
      session: {
        status$: authStatus$,
        waitForRevalidation,
      },
    };
    const fakeServer = {
      id: "server-web",
      baseUrl: "http://localhost:3010",
      scope: {
        framework: {
          get: (svc: unknown) =>
            svc === AuthService ? fakeAuthService : undefined,
        },
      },
    };
    const reconnect = vi.fn().mockResolvedValue(undefined);
    const navigate = vi.fn();

    const framework = new Framework();
    framework.service(WorkspaceServerService, {
      server$: new LiveData(fakeServer),
    } as unknown as WorkspaceServerService);
    framework.service(WorkspaceService, {
      workspace: {
        id: "ws-web",
        flavour: "myoxus-cloud",
        engine: {
          doc: { state$: docState$ },
          connection: { state$: connectionState$, reconnect },
        },
      },
    } as unknown as WorkspaceService);

    const rendered = render(
      <MyoxusUIProvider env="test">
        <FrameworkRoot framework={framework.provider()}>
          <NavigateContext.Provider value={navigate}>
            <BrowserConnectionBanner />
          </NavigateContext.Provider>
        </FrameworkRoot>
      </MyoxusUIProvider>,
    );

    // Entering auth_required must NOT eagerly call waitForRevalidation (which
    // would emit AccountLoggedOut and forcibly unmount the open document).
    await act(async () => {
      connectionState$.next({
        phase: "auth_required",
        retryAttempt: 1,
        errorMessage: "AUTHENTICATION_REQUIRED",
      });
      await Promise.resolve();
    });
    expect(waitForRevalidation).not.toHaveBeenCalled();
    expect(authStatus$.value).toBe("authenticated");
    expect(reconnect).not.toHaveBeenCalled();

    // Clicking Sign in revalidates AuthSession first so stale "authenticated"
    // clears before navigating to /sign-in (preventing bounce-back).
    await act(async () => {
      fireEvent.click(screen.getByTestId("browser-connection-banner-sign-in"));
      await Promise.resolve();
    });
    expect(waitForRevalidation).toHaveBeenCalledTimes(1);
    expect(authStatus$.value).toBe("unauthenticated");
    expect(navigate).toHaveBeenCalledWith(
      expect.stringMatching(/^\/sign-in(?:\?redirect_uri=.*)?$/),
    );

    // Returning from /sign-in into a still-pooled auth_required worker
    // automatically triggers one reconnect attempt.
    rendered.unmount();
    authStatus$.next("authenticated");
    render(
      <MyoxusUIProvider env="test">
        <FrameworkRoot framework={framework.provider()}>
          <NavigateContext.Provider value={navigate}>
            <BrowserConnectionBanner />
          </NavigateContext.Provider>
        </FrameworkRoot>
      </MyoxusUIProvider>,
    );
    expect(reconnect).toHaveBeenCalledTimes(1);
  });

  test("bounds automatic auth_required reconnect to one attempt when returning from Sign in while socket keeps failing", async () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: false,
    });
    const connectionState$ = new BehaviorSubject<TransportConnectionState>({
      phase: "auth_required",
      retryAttempt: 1,
      errorMessage: "AUTHENTICATION_REQUIRED",
    });
    const docState$ = new BehaviorSubject<DocFrontendState>({
      total: 1,
      loaded: 1,
      updating: false,
      syncing: 0,
      synced: true,
      syncRetrying: false,
      syncErrorMessage: null,
    });
    const authStatus$ = new LiveData<"authenticated" | "unauthenticated">(
      "unauthenticated",
    );
    const fakeAuthService = {
      session: {
        status$: authStatus$,
        waitForRevalidation: vi.fn().mockResolvedValue(undefined),
      },
    };
    const fakeServer = {
      id: "server-web-mismatch",
      baseUrl: "http://localhost:3010",
      scope: {
        framework: {
          get: (svc: unknown) =>
            svc === AuthService ? fakeAuthService : undefined,
        },
      },
    };
    const reconnect = vi.fn(async () => {
      // Simulate socket transitioning through "reconnecting" back to "auth_required".
      connectionState$.next({
        phase: "reconnecting",
        retryAttempt: 2,
        errorMessage: null,
      });
      connectionState$.next({
        phase: "auth_required",
        retryAttempt: 3,
        errorMessage: "AUTHENTICATION_REQUIRED",
      });
    });

    const framework = new Framework();
    framework.service(WorkspaceServerService, {
      server$: new LiveData(fakeServer),
    } as unknown as WorkspaceServerService);
    framework.service(WorkspaceService, {
      workspace: {
        id: "ws-web",
        flavour: "myoxus-cloud",
        engine: {
          doc: { state$: docState$ },
          connection: { state$: connectionState$, reconnect },
        },
      },
    } as unknown as WorkspaceService);

    render(
      <MyoxusUIProvider env="test">
        <FrameworkRoot framework={framework.provider()}>
          <BrowserConnectionBanner />
        </FrameworkRoot>
      </MyoxusUIProvider>,
    );

    // Sibling-tab re-auth transitions unauthenticated → authenticated once.
    await act(async () => {
      authStatus$.next("authenticated");
      await Promise.resolve();
      await Promise.resolve();
    });

    // Must not spin in a tight reconnect storm when socket stays auth_required.
    expect(reconnect).toHaveBeenCalledTimes(1);
    expect(
      screen.getByTestId("browser-connection-banner").dataset.connectionState,
    ).toBe("auth_required");
  });

  test("never renders in Electron builds", () => {
    vi.stubGlobal("BUILD_CONFIG", {
      ...BUILD_CONFIG,
      isElectron: true,
    });
    const framework = new Framework();
    framework.service(WorkspaceService, {
      workspace: {
        id: "ws-desktop",
        flavour: "myoxus-cloud",
        engine: {
          doc: {
            state$: new BehaviorSubject<DocFrontendState>({
              total: 1,
              loaded: 1,
              updating: false,
              syncing: 0,
              synced: false,
              syncRetrying: false,
              syncErrorMessage: null,
            }),
          },
          connection: {
            state$: new BehaviorSubject<TransportConnectionState>({
              phase: "auth_required",
              retryAttempt: 1,
              errorMessage: "AUTHENTICATION_REQUIRED",
            }),
            reconnect: vi.fn(),
          },
        },
      },
    } as unknown as WorkspaceService);

    render(
      <MyoxusUIProvider env="test">
        <FrameworkRoot framework={framework.provider()}>
          <BrowserConnectionBanner />
        </FrameworkRoot>
      </MyoxusUIProvider>,
    );

    expect(screen.queryByTestId("browser-connection-banner")).toBeNull();
  });
});
