// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */
import { OAuthProviderType } from "@myoxus/graphql";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { OAuth } from "./oauth";

const serverConfigState = vi.hoisted(() => ({
  baseUrl: "https://myoxus.example.test",
  features: { oauth: false } as Record<string, boolean>,
  config: {
    oauthProviders: [] as string[],
    samlEnabled: false,
    samlDisplayName: null as string | null,
  },
}));

const openPopupWindowMock = vi.fn();
const oauthPreflightMock = vi.fn();
const getClientSchemeMock = vi.fn(() => "myoxus");

vi.mock("@myoxus/core/modules/server", () => ({
  AuthService: "auth",
  ServerService: "server",
}));
vi.mock("@myoxus/core/modules/url", () => ({
  UrlService: "url",
}));
vi.mock("@myoxus/infra", () => ({
  useLiveData: (value: unknown) => value,
  useService: (service: string) => {
    if (service === "server") {
      return {
        server: {
          baseUrl: serverConfigState.baseUrl,
          features$: {
            map: (fn: (v: Record<string, boolean>) => unknown) =>
              fn(serverConfigState.features),
          },
          config$: {
            map: (fn: (v: typeof serverConfigState.config) => unknown) =>
              fn(serverConfigState.config),
          },
        },
      };
    }
    if (service === "url") {
      return {
        openPopupWindow: openPopupWindowMock,
        getClientScheme: getClientSchemeMock,
      };
    }
    return { oauthPreflight: oauthPreflightMock };
  },
}));
vi.mock("@myoxus/i18n", () => ({
  useI18n: () => ({
    "com.myoxus.auth.continue-with-provider": ({
      provider,
    }: {
      provider: string;
    }) => `Continue with ${provider}`,
  }),
}));

describe("OAuth / SAML sign-in buttons", () => {
  const assignSpy = vi.fn();
  const originalLocation = window.location;

  beforeEach(() => {
    (globalThis as { BUILD_CONFIG?: { isNative?: boolean } }).BUILD_CONFIG = {
      isNative: false,
    };
    serverConfigState.features = { oauth: false };
    serverConfigState.config = {
      oauthProviders: [],
      samlEnabled: false,
      samlDisplayName: null,
    };
    openPopupWindowMock.mockReset();
    oauthPreflightMock.mockReset();
    getClientSchemeMock.mockReset();
    getClientSchemeMock.mockReturnValue("myoxus");
    assignSpy.mockReset();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: {
        ...originalLocation,
        origin: "https://myoxus.example.test",
        pathname: "/sign-in",
        search: "",
        hash: "",
        assign: assignSpy,
      },
    });
  });

  afterEach(() => {
    cleanup();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: originalLocation,
    });
  });

  test("hides SAML sign-in button when SAML is disabled", () => {
    render(
      <MyoxusUIProvider>
        <OAuth />
      </MyoxusUIProvider>,
    );
    expect(screen.queryByTestId("saml-sign-in-button")).toBeNull();
  });

  test("renders SAML sign-in button with configured display name and navigates to /api/auth/saml/login", () => {
    serverConfigState.config = {
      oauthProviders: [],
      samlEnabled: true,
      samlDisplayName: "Corporate Okta",
    };
    render(
      <MyoxusUIProvider>
        <OAuth redirectUrl="/workspace/abc" />
      </MyoxusUIProvider>,
    );
    const button = screen.getByTestId("saml-sign-in-button");
    expect(button.textContent).toContain("Continue with Corporate Okta");
    fireEvent.click(button);
    expect(assignSpy).toHaveBeenCalledWith(
      "https://myoxus.example.test/api/auth/saml/login?redirect_uri=%2Fworkspace%2Fabc",
    );
  });

  test("falls back to default SAML SSO label when displayName is null", () => {
    serverConfigState.config = {
      oauthProviders: [],
      samlEnabled: true,
      samlDisplayName: null,
    };
    render(
      <MyoxusUIProvider>
        <OAuth />
      </MyoxusUIProvider>,
    );
    const button = screen.getByTestId("saml-sign-in-button");
    expect(button.textContent).toContain("Continue with SAML SSO");
    fireEvent.click(button);
    expect(assignSpy).toHaveBeenCalledWith(
      "https://myoxus.example.test/api/auth/saml/login",
    );
  });

  test("navigates Browser Web OIDC in the same tab and preserves explicit redirect_uri and admin auth_context", () => {
    serverConfigState.features = { oauth: true };
    serverConfigState.config = {
      oauthProviders: [OAuthProviderType.OIDC],
      samlEnabled: false,
      samlDisplayName: null,
    };

    render(
      <MyoxusUIProvider>
        <OAuth redirectUrl="/adminfrontend/settings" authContext="admin" />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Continue with OIDC" }));
    expect(openPopupWindowMock).not.toHaveBeenCalled();
    expect(assignSpy).toHaveBeenCalledWith(
      "https://myoxus.example.test/oauth/login?provider=OIDC&redirect_uri=%2Fadminfrontend%2Fsettings&auth_context=admin",
    );
  });

  test("defaults Browser Web in-app modal OIDC redirect_uri to current pathname, search, and hash", () => {
    serverConfigState.features = { oauth: true };
    serverConfigState.config = {
      oauthProviders: [OAuthProviderType.OIDC],
      samlEnabled: false,
      samlDisplayName: null,
    };
    Object.defineProperty(window, "location", {
      configurable: true,
      value: {
        ...originalLocation,
        origin: "https://myoxus.example.test",
        pathname: "/workspace/ws-1/doc-2",
        search: "?mode=page",
        hash: "#section-1",
        assign: assignSpy,
      },
    });

    render(
      <MyoxusUIProvider>
        <OAuth />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Continue with OIDC" }));
    expect(openPopupWindowMock).not.toHaveBeenCalled();
    expect(assignSpy).toHaveBeenCalledWith(
      "https://myoxus.example.test/oauth/login?provider=OIDC&redirect_uri=%2Fworkspace%2Fws-1%2Fdoc-2%3Fmode%3Dpage%23section-1",
    );
  });

  test("omits redirect_uri on auth routes (case-insensitively) and rejects unsafe or empty explicit redirectUrl values even from workspace routes", () => {
    serverConfigState.features = { oauth: true };
    serverConfigState.config = {
      oauthProviders: [OAuthProviderType.OIDC],
      samlEnabled: false,
      samlDisplayName: null,
    };

    for (const authPath of [
      "/sign-in",
      "/sign-In",
      "/signIn",
      "/oauth",
      "/oauth/callback",
    ]) {
      Object.defineProperty(window, "location", {
        configurable: true,
        value: {
          ...originalLocation,
          origin: "https://myoxus.example.test",
          pathname: authPath,
          search: "?error=stale",
          hash: "",
          assign: assignSpy,
        },
      });
      const rendered = render(
        <MyoxusUIProvider>
          <OAuth />
        </MyoxusUIProvider>,
      );
      fireEvent.click(
        screen.getByRole("button", { name: "Continue with OIDC" }),
      );
      expect(assignSpy).toHaveBeenLastCalledWith(
        "https://myoxus.example.test/oauth/login?provider=OIDC",
      );
      rendered.unmount();
    }

    // Run unsafe and empty explicit redirectUrl checks on a workspace route so
    // an accidental fallback to window.location would fail this assertion.
    Object.defineProperty(window, "location", {
      configurable: true,
      value: {
        ...originalLocation,
        origin: "https://myoxus.example.test",
        pathname: "/workspace/ws-1",
        search: "",
        hash: "",
        assign: assignSpy,
      },
    });

    const unsafe = render(
      <MyoxusUIProvider>
        <OAuth redirectUrl="https://evil.example/phish" />
      </MyoxusUIProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Continue with OIDC" }));
    expect(assignSpy).toHaveBeenLastCalledWith(
      "https://myoxus.example.test/oauth/login?provider=OIDC",
    );
    unsafe.unmount();

    render(
      <MyoxusUIProvider>
        <OAuth redirectUrl="" />
      </MyoxusUIProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Continue with OIDC" }));
    expect(assignSpy).toHaveBeenLastCalledWith(
      "https://myoxus.example.test/oauth/login?provider=OIDC",
    );
  });

  test("keeps native Electron OAuth on preflight + external popup window", async () => {
    (globalThis as { BUILD_CONFIG?: { isNative?: boolean } }).BUILD_CONFIG = {
      isNative: true,
    };
    serverConfigState.features = { oauth: true };
    serverConfigState.config = {
      oauthProviders: [OAuthProviderType.OIDC],
      samlEnabled: false,
      samlDisplayName: null,
    };
    oauthPreflightMock.mockResolvedValue({
      url: "https://idp.example.test/authorize?state=abc",
    });

    render(
      <MyoxusUIProvider>
        <OAuth redirectUrl="/workspace/ws-1" />
      </MyoxusUIProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Continue with OIDC" }));
    await waitFor(() => {
      expect(oauthPreflightMock).toHaveBeenCalledWith(
        OAuthProviderType.OIDC,
        "myoxus",
      );
      expect(openPopupWindowMock).toHaveBeenCalledWith(
        "https://idp.example.test/authorize?state=abc",
      );
    });
    expect(assignSpy).not.toHaveBeenCalled();
  });
});
