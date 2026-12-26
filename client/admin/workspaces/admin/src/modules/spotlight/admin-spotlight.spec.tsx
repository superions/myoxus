// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/** @vitest-environment happy-dom */

import { clearBrandIdentityCache } from "@myoxus/ui-facade";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { BrowserRouter, Route, Routes, useLocation } from "react-router";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import enJson from "../../../../../../libs/i18n/src/resources/en.json";
import { useUrlSyncedAdminTab } from "../admin-tabs";
import { Layout } from "../layout";
import { closeAdminSpotlight } from "./admin-spotlight";

const en: Record<string, string> = enJson;

vi.mock("@myoxus/i18n", () => ({
  useI18n: () => ({
    t: (key: string) => en[key] ?? key,
    exists: (key: string) => key in en,
    language: "en",
    changeLanguage: () => Promise.resolve(),
  }),
}));

vi.mock("../nav/nav", () => ({
  Nav: ({ isCollapsed }: { isCollapsed: boolean }) => (
    <nav aria-label="Routes">{isCollapsed ? "Collapsed" : "Expanded"}</nav>
  ),
}));

const SECURITY_TABS = ["auth", "oauth", "cors", "captcha"] as const;

function SecurityTabProbe() {
  const [activeTab] = useUrlSyncedAdminTab(SECURITY_TABS, "auth");
  const location = useLocation();
  return (
    <div>
      <span data-testid="probe-location">
        {`${location.pathname}${location.search}`}
      </span>
      <span data-testid="probe-active-tab">{activeTab}</span>
    </div>
  );
}

function GenericLocationProbe() {
  const location = useLocation();
  return (
    <span data-testid="probe-location">
      {`${location.pathname}${location.search}`}
    </span>
  );
}

function renderAdminShell(initialUrl = "/adminfrontend/security") {
  window.history.replaceState({}, "", initialUrl);
  return render(
    <MyoxusUIProvider>
      <BrowserRouter>
        <Layout>
          <Routes>
            <Route
              path="/adminfrontend/security"
              element={<SecurityTabProbe />}
            />
            <Route path="*" element={<GenericLocationProbe />} />
          </Routes>
        </Layout>
      </BrowserRouter>
    </MyoxusUIProvider>,
  );
}

describe("AdminSpotlight", () => {
  beforeEach(() => {
    clearBrandIdentityCache();
    closeAdminSpotlight();
    vi.stubGlobal(
      "fetch",
      vi.fn(
        async () => new Response(JSON.stringify({ appServerBranding: null })),
      ),
    );
  });

  afterEach(() => {
    closeAdminSpotlight();
    cleanup();
    clearBrandIdentityCache();
    vi.unstubAllGlobals();
    window.history.replaceState({}, "", "/");
  });

  test("opens from expanded and collapsed sidebar triggers and closes on Escape", async () => {
    renderAdminShell();

    // Expanded trigger click opens Spotlight
    fireEvent.click(screen.getByTestId("admin-spotlight-trigger"));
    const searchInput = await screen.findByPlaceholderText(
      en["admin.spotlight.placeholder"],
    );
    expect(searchInput).toBeTruthy();

    // Escape dismisses Spotlight
    fireEvent.keyDown(searchInput, { key: "Escape", code: "Escape" });
    await waitFor(() => {
      expect(
        screen.queryByPlaceholderText(en["admin.spotlight.placeholder"]),
      ).toBeNull();
    });

    // Collapsed sidebar trigger click opens Spotlight
    fireEvent.click(screen.getByTestId("shell-sidebar-toggle-expanded"));
    fireEvent.click(screen.getByTestId("admin-spotlight-trigger"));
    expect(
      await screen.findByPlaceholderText(en["admin.spotlight.placeholder"]),
    ).toBeTruthy();
  });

  test("opens via Ctrl+K / Cmd+K, filters SMTP / OIDC / ICC keywords, and navigates across routes and same-route tabs", async () => {
    renderAdminShell("/adminfrontend/security");
    expect(screen.getByTestId("probe-active-tab").textContent).toBe("auth");

    // Ctrl+K opens Spotlight
    fireEvent.keyDown(document.documentElement, { key: "k", ctrlKey: true });
    let searchInput = await screen.findByPlaceholderText(
      en["admin.spotlight.placeholder"],
    );

    // Same-route jump: Security auth -> oauth via "OIDC" keyword
    fireEvent.change(searchInput, { target: { value: "OIDC" } });
    const oauthOption = await screen.findByText(en["admin.security.tab.oauth"]);
    fireEvent.click(oauthOption);

    await waitFor(() => {
      expect(screen.getByTestId("probe-location").textContent).toBe(
        "/adminfrontend/security?tab=oauth",
      );
      expect(screen.getByTestId("probe-active-tab").textContent).toBe("oauth");
    });

    // Cross-route jump via Cmd+K + "SMTP" keyword -> /adminfrontend/system?tab=mail
    fireEvent.keyDown(document.documentElement, { key: "k", metaKey: true });
    searchInput = await screen.findByPlaceholderText(
      en["admin.spotlight.placeholder"],
    );
    fireEvent.change(searchInput, { target: { value: "SMTP" } });
    const mailOption = await screen.findByText(en["admin.system.tab.mail"]);
    fireEvent.click(mailOption);

    await waitFor(() => {
      expect(screen.getByTestId("probe-location").textContent).toBe(
        "/adminfrontend/system?tab=mail",
      );
    });

    // Cross-route jump via trigger + "ICC" keyword -> /adminfrontend/pdf-export?tab=icc
    // Spotlight highlights matching query text ("ICC") inside <mark>, so match by accessible button name.
    fireEvent.click(screen.getByTestId("admin-spotlight-trigger"));
    searchInput = await screen.findByPlaceholderText(
      en["admin.spotlight.placeholder"],
    );
    fireEvent.change(searchInput, { target: { value: "ICC" } });
    const iccOption = await screen.findByRole("button", {
      name: /ICC profiles.*PDF Export/i,
    });
    fireEvent.click(iccOption);

    await waitFor(() => {
      expect(screen.getByTestId("probe-location").textContent).toBe(
        "/adminfrontend/pdf-export?tab=icc",
      );
    });
  });
});
