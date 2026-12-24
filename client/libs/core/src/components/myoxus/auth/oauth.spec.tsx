// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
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
        getClientScheme: () => "web",
      };
    }
    return { oauthPreflight: vi.fn() };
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
    assignSpy.mockReset();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { ...originalLocation, assign: assignSpy },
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
});
