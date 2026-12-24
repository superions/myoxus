// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
/**
 * Desktop Browser Web WCAG 2.1 AA accessibility smoke gate.
 *
 * Covers Home (including keyboard skip-to-content focus transfer), All Content,
 * Document Editor (Page + Canvas), Databases (index, detail/Kanban, and row
 * drawer), Quick Search, Workspace Settings, and Account Settings in both
 * Light and Dark themes with zero `critical` or `serious`
 * `@axe-core/playwright` findings and clean browser consoles.
 */
import { type BrowserContext, expect, type Page, test } from "@playwright/test";

import { assertWcag21AA } from "../../shared/a11y-helper";
import {
  DEFAULT_SMOKE_USER_EMAIL,
  DEFAULT_SMOKE_USER_PASSWORD,
  signInViaApi,
  signOutViaApi,
} from "../../shared/auth-helper";
import {
  type AuthenticatedPreferenceTarget,
  getAccountColorMode,
  setAccountColorMode,
  type UserColorMode,
} from "../../shared/user-preferences-helper";
import {
  getSmokeWorkspaceId,
  smokeGql,
  waitForWorkspaceReady,
} from "../../shared/workspace-helper";

const FRONTEND = process.env.E2E_BASE_URL ?? "http://localhost:3010";
const API = process.env.E2E_API_BASE_URL ?? "http://localhost:3001";
const GQL = `${API}/graphql`;

let apiSessionCookies: string[] | undefined;
let originalColorMode: UserColorMode | null | undefined;
let workspaceId = "";
let seedDocId = "";

async function injectCookies(
  context: BrowserContext,
  rawCookies: string[],
): Promise<void> {
  await context.addCookies(
    rawCookies.map((raw) => {
      const [nameVal] = raw.split(";");
      const sep = nameVal.indexOf("=");
      return {
        name: nameVal.slice(0, sep).trim(),
        value: nameVal.slice(sep + 1).trim(),
        url: FRONTEND,
        httpOnly: false,
        secure: false,
        sameSite: "Lax" as const,
      };
    }),
  );
}

async function waitForResolvedTheme(
  page: Page,
  mode: "light" | "dark",
): Promise<void> {
  await expect
    .poll(
      () =>
        page.evaluate(() => ({
          mantine: document.documentElement.getAttribute(
            "data-mantine-color-scheme",
          ),
          theme: document.documentElement.dataset.theme ?? null,
        })),
      {
        message: `Web DOM must converge to ${mode} color scheme`,
        timeout: 15_000,
      },
    )
    .toEqual({ mantine: mode, theme: mode });
}

test.describe.serial("Web WCAG 2.1 AA accessibility gates", () => {
  test.beforeAll(async ({ request }) => {
    apiSessionCookies = await signInViaApi(
      request,
      API,
      DEFAULT_SMOKE_USER_EMAIL,
      DEFAULT_SMOKE_USER_PASSWORD,
    );
    const prefTarget: AuthenticatedPreferenceTarget = {
      request,
      gqlEndpoint: GQL,
      cookies: apiSessionCookies,
    };
    originalColorMode = await getAccountColorMode(prefTarget);
    workspaceId = await getSmokeWorkspaceId(request, GQL, apiSessionCookies);

    const docsResult = await smokeGql<{
      workspace: {
        docs: { edges: Array<{ node: { id: string } }> };
      };
    }>(
      request,
      GQL,
      apiSessionCookies,
      `query WebA11ySeedDocs($workspaceId: String!) {
        workspace(id: $workspaceId) {
          docs(pagination: { first: 5 }) {
            edges {
              node {
                id
              }
            }
          }
        }
      }`,
      { workspaceId },
    );
    seedDocId = docsResult.workspace.docs.edges[0]?.node.id ?? "";
    expect(
      seedDocId.length,
      `Seeded workspace ${workspaceId} must contain at least one document for Web A11y gate`,
    ).toBeGreaterThan(0);
  });

  test.afterAll(async ({ request }) => {
    if (!apiSessionCookies) return;
    try {
      if (originalColorMode !== undefined) {
        await setAccountColorMode(
          { request, gqlEndpoint: GQL, cookies: apiSessionCookies },
          originalColorMode,
        );
      }
    } finally {
      await signOutViaApi(request, API, apiSessionCookies);
    }
  });

  for (const mode of ["light", "dark"] as const) {
    test(`WCAG 2.1 AA core Web surfaces pass with zero critical/serious violations (${mode})`, async ({
      browser,
      request,
    }) => {
      test.setTimeout(180_000);
      if (!apiSessionCookies) {
        throw new Error("Missing authenticated smoke session");
      }

      await setAccountColorMode(
        { request, gqlEndpoint: GQL, cookies: apiSessionCookies },
        mode,
      );

      const context = await browser.newContext({
        viewport: { width: 1440, height: 900 },
        colorScheme: mode,
      });
      await injectCookies(context, apiSessionCookies);
      const page = await context.newPage();

      const runtimeErrors: string[] = [];
      page.on("pageerror", (err) => {
        runtimeErrors.push(`pageerror: ${err.message}`);
      });
      page.on("console", (msg) => {
        if (msg.type() === "error") {
          runtimeErrors.push(`console.error: ${msg.text()}`);
        }
      });

      try {
        // 1. Home + keyboard skip-to-content -> semantic <main>
        await page.goto(`${FRONTEND}/workspace/${workspaceId}/home`, {
          waitUntil: "domcontentloaded",
          timeout: 20_000,
        });
        await waitForWorkspaceReady(page);
        await waitForResolvedTheme(page, mode);
        await expect(
          page.locator('[data-myoxus-ui-role="workspace-home-content"]'),
        ).toBeVisible({ timeout: 20_000 });

        await page.keyboard.press("Tab");
        const skipLink = page.locator(
          '[data-myoxus-ui-role="app-skip-to-content"]',
        );
        await expect(skipLink).toBeFocused();
        const skipBox = await skipLink.boundingBox();
        expect(skipBox && skipBox.width > 10 && skipBox.height > 10).toBe(true);
        await page.keyboard.press("Enter");
        await expect(page.locator("main")).toBeFocused();

        // Wait for any transient post-sign-in toast to finish its fade-out
        // animation so Axe never samples intermediate opacity on `.mantine-Notification-title`.
        await expect(
          page.locator(".mantine-Notifications-notification"),
        ).toHaveCount(0, { timeout: 10_000 });

        await assertWcag21AA(page, `Web Home (${mode})`, {
          expectSingleMain: true,
        });

        // 2. All Content
        await page.goto(`${FRONTEND}/workspace/${workspaceId}/all`, {
          waitUntil: "domcontentloaded",
          timeout: 20_000,
        });
        await waitForWorkspaceReady(page, { allDocs: true });
        await waitForResolvedTheme(page, mode);
        await assertWcag21AA(page, `Web All Content (${mode})`, {
          expectSingleMain: true,
        });

        // 3. Document Editor — Page & Canvas modes
        await page.goto(`${FRONTEND}/workspace/${workspaceId}/${seedDocId}`, {
          waitUntil: "domcontentloaded",
          timeout: 20_000,
        });
        await waitForWorkspaceReady(page);
        await waitForResolvedTheme(page, mode);
        const pageModeBtn = page.getByTestId("switch-page-mode-button");
        const edgelessModeBtn = page.getByTestId("switch-edgeless-mode-button");
        await expect(edgelessModeBtn).toBeVisible({ timeout: 20_000 });
        if (page.url().includes("mode=edgeless")) {
          await pageModeBtn.click();
          await expect(page).not.toHaveURL(/mode=edgeless/, {
            timeout: 20_000,
          });
        }
        await expect(
          page
            .locator(
              '[data-myoxus-ui-role="document-editor-root"][data-editor-mode="page"]',
            )
            .first(),
        ).toBeVisible({
          timeout: 20_000,
        });
        await assertWcag21AA(page, `Web Document Editor Page (${mode})`, {
          expectSingleMain: true,
        });

        await edgelessModeBtn.click();
        await expect(page).toHaveURL(/mode=edgeless/, { timeout: 20_000 });
        await expect(
          page
            .locator(
              '[data-myoxus-ui-role="document-editor-root"][data-editor-mode="edgeless"], [data-testid="edgeless-zoom-toolbar"], myoxus-edgeless-root',
            )
            .first(),
        ).toBeVisible({ timeout: 20_000 });
        await assertWcag21AA(page, `Web Document Editor Canvas (${mode})`, {
          expectSingleMain: true,
        });

        await pageModeBtn.click();
        await expect(page).not.toHaveURL(/mode=edgeless/, { timeout: 20_000 });

        // 4. Databases (index, detail/Kanban, and row drawer)
        await page.goto(`${FRONTEND}/workspace/${workspaceId}/databases`, {
          waitUntil: "domcontentloaded",
          timeout: 20_000,
        });
        await waitForWorkspaceReady(page);
        await waitForResolvedTheme(page, mode);
        await expect(page.getByTestId("database-index")).toBeVisible({
          timeout: 20_000,
        });
        await expect(page.getByTestId("database-index-loading")).toBeHidden({
          timeout: 20_000,
        });
        await assertWcag21AA(page, `Web Databases (${mode})`, {
          expectSingleMain: true,
        });

        const firstDbOpen = page
          .locator('[data-testid^="database-open-"]')
          .first();
        await expect(
          firstDbOpen,
          "Seeded workspace must expose at least one Database on /databases",
        ).toBeVisible({ timeout: 15_000 });
        await firstDbOpen.click();
        await expect(page).toHaveURL(/\/databases\/[^/]+/, {
          timeout: 15_000,
        });
        await expect(
          page.locator('[data-testid^="database-view-tab-"]').first(),
        ).toBeVisible({ timeout: 20_000 });
        await assertWcag21AA(page, `Web Database Detail (${mode})`, {
          expectSingleMain: true,
        });

        const kanbanTab = page.getByRole("tab", { name: /kanban/i }).first();
        await expect(kanbanTab).toBeVisible({ timeout: 10_000 });
        if ((await kanbanTab.getAttribute("aria-selected")) !== "true") {
          await kanbanTab.click();
          await expect(kanbanTab).toHaveAttribute("aria-selected", "true", {
            timeout: 10_000,
          });
        }
        const firstKanbanCard = page
          .getByTestId("database-kanban-card")
          .first();
        await expect(firstKanbanCard).toBeVisible({ timeout: 15_000 });
        await assertWcag21AA(page, `Web Database Kanban (${mode})`, {
          expectSingleMain: true,
        });

        await firstKanbanCard.focus();
        await page.keyboard.press("Enter");
        await expect(
          page.getByTestId("database-row-detail-content"),
        ).toBeVisible({ timeout: 10_000 });
        await assertWcag21AA(page, `Web Database Row Drawer (${mode})`, {
          expectSingleMain: true,
        });
        await page.keyboard.press("Escape");
        await expect(
          page.getByTestId("database-row-detail-content"),
        ).toBeHidden({ timeout: 10_000 });

        // 5. Quick Search dialog (clicked via sidebar trigger for Chromium + Firefox parity)
        await page.getByTestId("slider-bar-quick-search-button").click();
        const quickSearchDialog = page.getByTestId("cmdk-quick-search");
        await expect(quickSearchDialog).toBeVisible({ timeout: 10_000 });
        await expect(quickSearchDialog.getByRole("option").first()).toBeVisible(
          { timeout: 10_000 },
        );
        await assertWcag21AA(page, `Web Quick Search (${mode})`, {
          expectSingleMain: true,
        });
        await page.keyboard.press("Escape");
        await expect(quickSearchDialog).toBeHidden({ timeout: 10_000 });

        // 6. Workspace Settings dialog + Escape dismissal
        await page.getByTestId("sidebar-workspaces-section").click();
        await page.getByTestId("workspace-navigation-settings").click();
        const settingsModal = page.getByTestId("setting-modal");
        await expect(settingsModal).toBeVisible({ timeout: 10_000 });
        await assertWcag21AA(page, `Web Workspace Settings (${mode})`, {
          expectSingleMain: true,
        });
        await page.keyboard.press("Escape");
        await expect(settingsModal).toBeHidden({ timeout: 10_000 });

        // 7. Account Settings dialog + Escape dismissal
        await page.getByTestId("sidebar-user-avatar").first().click();
        await page
          .getByTestId("workspace-modal-account-settings-option")
          .click();
        await expect(settingsModal).toBeVisible({ timeout: 10_000 });
        await assertWcag21AA(page, `Web Account Settings (${mode})`, {
          expectSingleMain: true,
        });
        await page.keyboard.press("Escape");
        await expect(settingsModal).toBeHidden({ timeout: 10_000 });

        expect(
          runtimeErrors,
          `Web WCAG 2.1 AA walkthrough (${mode}) must not emit browser console/page errors`,
        ).toEqual([]);
      } finally {
        await context.close();
      }
    });
  }
});
