// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  type APIRequestContext,
  type BrowserContext,
  expect,
  type Page,
  test,
} from "@playwright/test";

import {
  DEFAULT_SMOKE_USER_EMAIL,
  DEFAULT_SMOKE_USER_PASSWORD,
  signInViaApi,
  signInViaApiUncached,
} from "../../shared/auth-helper";
import {
  getSmokeWorkspaceId,
  waitForWorkspaceDocSync,
  waitForWorkspaceReady,
} from "../../shared/workspace-helper";

const FRONTEND = process.env.E2E_BASE_URL ?? "http://localhost:3010";
const API = process.env.E2E_API_BASE_URL ?? "http://localhost:3001";
const GQL = `${API}/graphql`;

const FATAL_ERROR_PATTERNS = [
  /not found in container/i,
  /ComponentNotFoundError/i,
  /Uncaught Error/i,
  /Cannot read properties of undefined/i,
  /Cannot read properties of null/i,
  /is not a function/i,
  /ReferenceError/i,
  /AutomaticRetryBlockedError/i,
  /ChunkLoadError/i,
  /React does not recognize the/i,
];

function collectRuntimeErrors(page: Page): () => string[] {
  const errors: string[] = [];
  page.on("pageerror", (error) => {
    errors.push(`pageerror: ${error.message}`);
  });
  page.on("console", (msg) => {
    if (msg.type() !== "error") return;
    const text = msg.text();
    if (FATAL_ERROR_PATTERNS.some((pattern) => pattern.test(text))) {
      errors.push(`console.error: ${text}`);
    }
  });
  return () => errors;
}

function cookieHeader(cookies: string[]): string {
  return cookies.map((cookie) => cookie.split(";")[0]).join("; ");
}

function cookieValue(cookies: string[], name: string): string | null {
  for (const raw of cookies) {
    const [pair] = raw.split(";");
    const [key, ...rest] = pair.split("=");
    if (key.trim() === name) return rest.join("=").trim();
  }
  return null;
}

async function injectCookies(
  context: BrowserContext,
  rawCookies: string[],
): Promise<void> {
  for (const raw of rawCookies) {
    const [nameVal] = raw.split(";");
    const [name, ...rest] = nameVal.split("=");
    await context.addCookies([
      {
        name: name.trim(),
        value: rest.join("=").trim(),
        url: FRONTEND,
        httpOnly: false,
        secure: false,
        sameSite: "Lax",
      },
    ]);
  }
}

async function deleteDisposableDoc(
  request: APIRequestContext,
  workspaceId: string,
  cookies: string[],
  docId: string,
): Promise<void> {
  const res = await request.post(GQL, {
    data: {
      query: `mutation SyncTransparencyCleanup($input: DeleteDocumentsPermanentlyInput!) {
        deleteDocumentsPermanently(input: $input) {
          failed
          forbidden
        }
      }`,
      variables: { input: { workspaceId, docIds: [docId] } },
    },
    headers: {
      "Content-Type": "application/json",
      Cookie: cookieHeader(cookies),
      "x-myoxus-client": "web-smoke",
      "x-myoxus-client-format": "myoxus-native",
      "x-myoxus-client-capabilities": "sync-transparency-cleanup",
    },
    timeout: 15_000,
  });
  expect(res.ok(), `cleanup failed: HTTP ${res.status()}`).toBe(true);
}

async function createDisposableDocInUi(
  page: Page,
  workspaceId: string,
): Promise<string> {
  await page.goto(`${FRONTEND}/workspace/${workspaceId}/home`, {
    waitUntil: "domcontentloaded",
    timeout: 20_000,
  });
  await waitForWorkspaceReady(page);
  await page.getByTestId("sidebar-new-page-button").click();
  await page.getByTestId("sidebar-new-menu-page").click();
  await expect(page).toHaveURL(
    new RegExp(`/workspace/${workspaceId}/(?!home$|all$|trash$)[^/?#]+`),
    { timeout: 20_000 },
  );
  const match = new URL(page.url()).pathname.match(
    /^\/workspace\/[^/]+\/([^/]+)$/,
  );
  expect(match?.[1]).toEqual(expect.any(String));
  const docId = match![1];
  await expect(page.getByTestId("document-status-bar")).toBeVisible({
    timeout: 20_000,
  });
  await expect(page.getByTestId("document-sync-status")).toHaveAttribute(
    "data-sync-state",
    "synced",
    { timeout: 25_000 },
  );
  return docId;
}

test.describe("Browser Web sync & session-expiry transparency (V1P4-03)", () => {
  test("surfaces truthful offline/pending state on network drop, never clips DocumentStatusBar, and converges on recovery", async ({
    context,
    page,
    request,
  }) => {
    test.setTimeout(90_000);
    const getErrors = collectRuntimeErrors(page);
    const cookies = await signInViaApi(
      request,
      API,
      DEFAULT_SMOKE_USER_EMAIL,
      DEFAULT_SMOKE_USER_PASSWORD,
    );
    await injectCookies(context, cookies);
    const workspaceId = await getSmokeWorkspaceId(
      request,
      `${FRONTEND}/graphql`,
      cookies,
    );

    let docId: string | null = null;
    const offlineMarker = `V1P4-03 offline persistence ${Date.now()}`;

    try {
      docId = await createDisposableDocInUi(page, workspaceId);
      await expect(page.getByTestId("browser-connection-banner")).toHaveCount(
        0,
      );

      // Simulate connectivity loss while the user is actively editing.
      await context.setOffline(true);

      const banner = page.getByTestId("browser-connection-banner");
      await expect(banner).toBeVisible({ timeout: 15_000 });
      await expect(banner).toHaveAttribute(
        "data-connection-state",
        /^(offline|reconnecting|reconnecting_pending)$/,
      );

      // Banner must occupy vertical shell flow without clipping DocumentStatusBar.
      const bannerBox = await banner.boundingBox();
      const statusBarBox = await page
        .getByTestId("document-status-bar")
        .boundingBox();
      const viewport = page.viewportSize();
      expect(bannerBox).not.toBeNull();
      expect(statusBarBox).not.toBeNull();
      expect(viewport).not.toBeNull();
      expect(bannerBox!.width).toBeGreaterThan(viewport!.width - 4);
      expect(bannerBox!.y + bannerBox!.height).toBeLessThanOrEqual(
        statusBarBox!.y + 1,
      );
      expect(statusBarBox!.y + statusBarBox!.height).toBeLessThanOrEqual(
        viewport!.height + 2,
      );

      // Edit the document title while offline; status must NEVER falsely show "synced".
      const titleInput = page
        .locator(
          '[data-myoxus-ui-role="document-editor-root"] textarea, [data-myoxus-ui-role="document-editor-root"] [contenteditable="true"]',
        )
        .first();
      await expect(titleInput).toBeVisible({ timeout: 15_000 });
      await titleInput.click();
      await page.keyboard.type(offlineMarker);

      const syncBadge = page.getByTestId("document-sync-status");
      await expect(syncBadge).toHaveAttribute(
        "data-sync-state",
        /^(pending_offline|reconnecting)$/,
        { timeout: 10_000 },
      );
      await expect(syncBadge).not.toHaveAttribute("data-sync-state", "synced");

      // Restore network connectivity and verify convergence to durable server state.
      await context.setOffline(false);

      await expect(banner).toHaveCount(0, { timeout: 25_000 });
      await expect(syncBadge).toHaveAttribute("data-sync-state", "synced", {
        timeout: 25_000,
      });
      await waitForWorkspaceDocSync(page, docId);

      // Reload from server to verify durable persistence of the offline edit.
      await page.reload({ waitUntil: "domcontentloaded", timeout: 20_000 });
      await waitForWorkspaceReady(page);
      await expect(page.locator("main")).toContainText(offlineMarker, {
        timeout: 20_000,
      });
      await expect(page.getByTestId("document-sync-status")).toHaveAttribute(
        "data-sync-state",
        "synced",
        { timeout: 20_000 },
      );

      expect(
        getErrors(),
        "Runtime errors during offline/recovery flow",
      ).toEqual([]);
    } finally {
      await context.setOffline(false);
      if (docId) {
        await deleteDisposableDoc(request, workspaceId, cookies, docId);
      }
    }
  });

  test("surfaces permanent AUTHENTICATION_REQUIRED banner and badge across Editor and Home on session revocation", async ({
    context,
    page,
    request,
  }) => {
    test.setTimeout(90_000);
    const getErrors = collectRuntimeErrors(page);

    // Use a separate uncached session so revoking it never invalidates the
    // shared smoke session cache used by other specs.
    const adminCookies = await signInViaApi(
      request,
      API,
      DEFAULT_SMOKE_USER_EMAIL,
      DEFAULT_SMOKE_USER_PASSWORD,
    );
    const workspaceId = await getSmokeWorkspaceId(
      request,
      `${FRONTEND}/graphql`,
      adminCookies,
    );
    const isolatedCookies = await signInViaApiUncached(
      request,
      API,
      DEFAULT_SMOKE_USER_EMAIL,
      DEFAULT_SMOKE_USER_PASSWORD,
    );
    await injectCookies(context, isolatedCookies);

    let docId: string | null = null;
    try {
      docId = await createDisposableDocInUi(page, workspaceId);

      // Revoke the isolated session server-side while keeping the browser tab open.
      const csrf = cookieValue(isolatedCookies, "myoxus_csrf_token");
      expect(csrf).toEqual(expect.any(String));
      const signOutRes = await request.post(`${API}/api/auth/sign-out`, {
        headers: {
          Cookie: cookieHeader(isolatedCookies),
          "x-myoxus-csrf-token": csrf!,
        },
      });
      expect(
        signOutRes.ok(),
        `isolated sign-out failed: HTTP ${signOutRes.status()}`,
      ).toBe(true);

      // Server closes the socket and rejects reconnect with AUTHENTICATION_REQUIRED.
      const banner = page.getByTestId("browser-connection-banner");
      await expect(banner).toBeVisible({ timeout: 25_000 });
      await expect(banner).toHaveAttribute(
        "data-connection-state",
        "auth_required",
        { timeout: 25_000 },
      );
      await expect(banner.getByRole("alert")).toBeVisible();
      await expect(
        page.getByTestId("browser-connection-banner-sign-in"),
      ).toBeVisible();

      const syncBadge = page.getByTestId("document-sync-status");
      await expect(syncBadge).toHaveAttribute(
        "data-sync-state",
        "auth_required",
        { timeout: 10_000 },
      );
      await expect(syncBadge).toHaveAttribute("role", "alert");

      // Click Sign in DIRECTLY from the Document Editor (without prior GraphQL
      // navigation) to prove stale cached AuthSession clears and /sign-in does
      // not bounce back to the expired document.
      await page.getByTestId("browser-connection-banner-sign-in").click();
      await expect(page).toHaveURL(
        new RegExp(`/sign-in\\?redirect_uri=.*${docId}`),
        { timeout: 15_000 },
      );
      await expect(page.getByTestId("continue-login-button")).toBeVisible({
        timeout: 15_000,
      });
      // Confirm /sign-in stays mounted without bouncing back.
      await page.waitForTimeout(750);
      expect(page.url()).toContain("/sign-in?redirect_uri=");

      // Restore an authenticated session cookie (matching how smoke tests
      // authenticate regardless of CAPTCHA configuration) and return to the
      // document to confirm live sync recovery (banner cleared, badge synced).
      await injectCookies(context, adminCookies);
      await page.goto(`${FRONTEND}/workspace/${workspaceId}/${docId}`, {
        waitUntil: "domcontentloaded",
        timeout: 20_000,
      });
      await waitForWorkspaceReady(page);
      await expect(banner).toHaveCount(0, { timeout: 25_000 });
      await expect(page.getByTestId("document-sync-status")).toHaveAttribute(
        "data-sync-state",
        "synced",
        { timeout: 25_000 },
      );

      // Navigate inside the SPA to Workspace Home and confirm the shell banner
      // renders cleanly outside the Document Editor too.
      const homeLink = page
        .locator(`a[href="/workspace/${workspaceId}/home"]`)
        .first();
      await homeLink.click();
      await expect(page).toHaveURL(
        new RegExp(`/workspace/${workspaceId}/home`),
        { timeout: 15_000 },
      );
      await context.setOffline(true);
      await expect(banner).toBeVisible({ timeout: 15_000 });
      await expect(banner).toHaveAttribute(
        "data-connection-state",
        /^(offline|reconnecting|reconnecting_pending)$/,
      );
      await context.setOffline(false);
      await expect(banner).toHaveCount(0, { timeout: 25_000 });

      expect(
        getErrors(),
        "Runtime errors during session revocation flow",
      ).toEqual([]);
    } finally {
      await context.setOffline(false);
      if (docId) {
        await deleteDisposableDoc(request, workspaceId, adminCookies, docId);
      }
    }
  });
});
