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

type BoundingRect = { x: number; y: number; width: number; height: number };

function rectsIntersect(a: BoundingRect, b: BoundingRect): boolean {
  return !(
    a.x + a.width <= b.x ||
    b.x + b.width <= a.x ||
    a.y + a.height <= b.y ||
    b.y + b.height <= a.y
  );
}

/**
 * Ensures the real `<AIIsland />` floating action button mounts deterministically
 * even on CI stacks without an active Copilot provider key so the desktop
 * non-overlap geometry assertions never silently skip.
 */
async function ensureAiIslandEnabledForGeometryGate(
  context: BrowserContext,
): Promise<void> {
  await context.route("**/graphql", async (route) => {
    const request = route.request();
    const headerOp = request.headers()["x-operation-name"] ?? "";
    let matchesTargetOp =
      headerOp === "serverConfig" || headerOp === "getWorkspaceConfig";
    if (!matchesTargetOp) {
      try {
        const postData = request.postDataJSON() as {
          operationName?: unknown;
          query?: unknown;
        } | null;
        const opName =
          typeof postData?.operationName === "string"
            ? postData.operationName
            : "";
        const query = typeof postData?.query === "string" ? postData.query : "";
        matchesTargetOp =
          opName === "serverConfig" ||
          opName === "getWorkspaceConfig" ||
          query.includes("serverConfig") ||
          query.includes("enableAi");
      } catch {
        matchesTargetOp = false;
      }
    }
    if (!matchesTargetOp) {
      await route.continue();
      return;
    }

    const response = await route.fetch();
    const contentType = response.headers()["content-type"] ?? "";
    if (!contentType.includes("application/json")) {
      await route.fulfill({ response });
      return;
    }
    const text = await response.text();
    try {
      const json = JSON.parse(text) as {
        data?: {
          serverConfig?: { features?: unknown };
          workspace?: { enableAi?: unknown };
        };
      };
      let mutated = false;
      const features = json?.data?.serverConfig?.features;
      if (Array.isArray(features) && !features.includes("Copilot")) {
        features.push("Copilot");
        mutated = true;
      }
      if (
        json?.data?.workspace &&
        typeof json.data.workspace.enableAi === "boolean" &&
        !json.data.workspace.enableAi
      ) {
        json.data.workspace.enableAi = true;
        mutated = true;
      }
      if (mutated) {
        await route.fulfill({
          response,
          body: JSON.stringify(json),
        });
        return;
      }
    } catch {
      // Forward non-JSON or unexpected bodies untouched.
    }
    await route.fulfill({ response, body: text });
  });
}

async function assertDocumentStatusBarAndFabGeometry(
  page: Page,
  contextLabel: string,
): Promise<void> {
  const statusBar = page.getByTestId("document-status-bar");
  const focusBtn = page.getByTestId("document-status-focus-mode");
  const metricsGroup = statusBar.locator(
    '[data-myoxus-ui-role="document-status-bar-metrics"]',
  );
  const actionsGroup = statusBar.locator(
    '[data-myoxus-ui-role="document-status-bar-actions"]',
  );
  await expect(statusBar).toBeVisible({ timeout: 15_000 });
  await expect(focusBtn).toBeVisible({ timeout: 15_000 });

  const barBox = await statusBar.boundingBox();
  const focusBox = await focusBtn.boundingBox();
  const metricsBox = await metricsGroup.boundingBox();
  const actionsBox = await actionsGroup.boundingBox();
  expect(barBox, `${contextLabel}: status bar bounding box`).not.toBeNull();
  expect(focusBox, `${contextLabel}: focus button bounding box`).not.toBeNull();
  expect(
    barBox!.height,
    `${contextLabel}: status bar must stay strictly single-row (<= 44px)`,
  ).toBeLessThanOrEqual(44);
  expect(
    metricsBox,
    `${contextLabel}: status bar metrics bounding box`,
  ).not.toBeNull();
  expect(
    actionsBox,
    `${contextLabel}: status bar actions bounding box`,
  ).not.toBeNull();
  expect(
    rectsIntersect(metricsBox!, actionsBox!),
    `${contextLabel}: status bar metrics must not overlap right-side actions`,
  ).toBe(false);

  const aiTrigger = page.getByTestId("ai-island");
  await expect(aiTrigger).toBeVisible({ timeout: 15_000 });
  await expect(aiTrigger).not.toHaveAttribute("data-concealed", "true", {
    timeout: 10_000,
  });
  const dock = page.locator('[data-myoxus-ui-role="ai-island-dock"]');
  await expect(dock).toHaveAttribute("data-elevation", "footer");

  // Wait for the reveal transform transition on the floating trigger to settle.
  await expect
    .poll(
      async () => {
        const dBox = await dock.boundingBox();
        const tBox = await aiTrigger.boundingBox();
        return Boolean(
          dBox &&
          tBox &&
          Math.abs(tBox.y - dBox.y) <= 2 &&
          Math.abs(tBox.y + tBox.height - (dBox.y + dBox.height)) <= 2,
        );
      },
      {
        message: `${contextLabel}: ai-island trigger must settle inside dock`,
        timeout: 5_000,
      },
    )
    .toBe(true);

  const dockBox = await dock.boundingBox();
  const triggerBox = await aiTrigger.boundingBox();
  expect(
    dockBox,
    `${contextLabel}: ai-island-dock bounding box`,
  ).not.toBeNull();
  expect(
    triggerBox,
    `${contextLabel}: ai-island trigger bounding box`,
  ).not.toBeNull();
  for (const [fabLabel, fabBox] of [
    ["ai-island-dock", dockBox!],
    ["ai-island", triggerBox!],
  ] as const) {
    expect(
      rectsIntersect(fabBox, barBox!),
      `${contextLabel}: ${fabLabel} (${JSON.stringify(fabBox)}) must not overlap document-status-bar (${JSON.stringify(barBox)})`,
    ).toBe(false);
    expect(
      rectsIntersect(fabBox, focusBox!),
      `${contextLabel}: ${fabLabel} (${JSON.stringify(fabBox)}) must not overlap document-status-focus-mode (${JSON.stringify(focusBox)})`,
    ).toBe(false);
  }
}

async function assertHomeScrolledBottomControlsClearFab(
  page: Page,
  contextLabel: string,
): Promise<void> {
  const aiTrigger = page.getByTestId("ai-island");
  await expect(aiTrigger).toBeVisible({ timeout: 15_000 });
  await expect(aiTrigger).not.toHaveAttribute("data-concealed", "true", {
    timeout: 10_000,
  });
  const dock = page.locator('[data-myoxus-ui-role="ai-island-dock"]');
  await expect(dock).toHaveAttribute("data-elevation", "none");

  await expect
    .poll(
      async () => {
        const dBox = await dock.boundingBox();
        const tBox = await aiTrigger.boundingBox();
        return Boolean(
          dBox &&
          tBox &&
          Math.abs(tBox.y - dBox.y) <= 2 &&
          Math.abs(tBox.y + tBox.height - (dBox.y + dBox.height)) <= 2,
        );
      },
      {
        message: `${contextLabel}: ai-island trigger must settle inside dock`,
        timeout: 5_000,
      },
    )
    .toBe(true);

  const dockBox = await dock.boundingBox();
  const triggerBox = await aiTrigger.boundingBox();
  expect(
    dockBox,
    `${contextLabel}: ai-island-dock bounding box`,
  ).not.toBeNull();
  expect(
    triggerBox,
    `${contextLabel}: ai-island trigger bounding box`,
  ).not.toBeNull();

  const overlaps = await page.evaluate(
    async (fabRects: BoundingRect[]) => {
      const home = document.querySelector<HTMLElement>(
        '[data-myoxus-ui-role="workspace-home-content"]',
      );
      if (!home) return ["missing workspace-home-content"];

      const isScrollableY = (el: HTMLElement): boolean => {
        const overflowY = window.getComputedStyle(el).overflowY;
        return (
          /(auto|scroll|overlay)/.test(overflowY) &&
          el.scrollHeight > el.clientHeight + 1
        );
      };

      const surfaceViewport = document.querySelector<HTMLElement>(
        '[data-myoxus-ui-role="workbench-route-surface"] .mantine-ScrollArea-viewport',
      );
      let scroller: HTMLElement | null =
        surfaceViewport && isScrollableY(surfaceViewport)
          ? surfaceViewport
          : null;
      if (!scroller) {
        let candidate: HTMLElement | null = home;
        while (candidate) {
          if (isScrollableY(candidate)) {
            scroller = candidate;
            break;
          }
          candidate = candidate.parentElement;
        }
      }
      if (scroller) {
        scroller.scrollTop = scroller.scrollHeight;
        await new Promise((resolve) => requestAnimationFrame(resolve));
      }

      const controls = Array.from(
        home.querySelectorAll<HTMLElement>('button, a[href], [role="button"]'),
      );
      const hits: string[] = [];
      for (const el of controls) {
        const style = window.getComputedStyle(el);
        if (style.display === "none" || style.visibility === "hidden") continue;
        const r = el.getBoundingClientRect();
        if (r.width <= 0 || r.height <= 0) continue;
        for (const fabRect of fabRects) {
          const intersects = !(
            fabRect.x + fabRect.width <= r.x ||
            r.x + r.width <= fabRect.x ||
            fabRect.y + fabRect.height <= r.y ||
            r.y + r.height <= fabRect.y
          );
          if (intersects) {
            hits.push(
              `${(el.textContent ?? el.getAttribute("aria-label") ?? el.tagName).trim()} @ ${JSON.stringify({ x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) })}`,
            );
            break;
          }
        }
      }
      return hits;
    },
    [dockBox!, triggerBox!],
  );

  expect(
    overlaps,
    `${contextLabel}: scrolled /home interactive controls must not intersect ai-island-dock`,
  ).toEqual([]);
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
      await ensureAiIslandEnabledForGeometryGate(context);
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
        await assertHomeScrolledBottomControlsClearFab(
          page,
          `Web Home (${mode})`,
        );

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

        const readingModeToggle = page.getByTestId(
          "document-status-reading-mode",
        );
        await expect(readingModeToggle).toBeVisible({ timeout: 15_000 });
        const initialPressed =
          (await readingModeToggle.getAttribute("aria-pressed")) === "true";
        const initialViewLabel = initialPressed ? "Reading" : "Editing";
        const toggledViewLabel = initialPressed ? "Editing" : "Reading";

        await assertDocumentStatusBarAndFabGeometry(
          page,
          `Web Document ${initialViewLabel} View (${mode})`,
        );

        await readingModeToggle.click();
        await expect(readingModeToggle).toHaveAttribute(
          "aria-pressed",
          initialPressed ? "false" : "true",
          { timeout: 10_000 },
        );
        await assertDocumentStatusBarAndFabGeometry(
          page,
          `Web Document ${toggledViewLabel} View (${mode})`,
        );
        await readingModeToggle.click();
        await expect(readingModeToggle).toHaveAttribute(
          "aria-pressed",
          initialPressed ? "true" : "false",
          { timeout: 10_000 },
        );

        // Opening the right Context Panel (even on a non-chat tool) must conceal
        // the bottom-right AIIsland FAB so it never occludes panel footers or
        // Local Graph zoom/fit/handoff controls.
        const contextToggle = page.getByTestId("context-panel-toggle");
        if (await contextToggle.isVisible().catch(() => false)) {
          const panelWasOpen =
            (await contextToggle.getAttribute("aria-expanded")) === "true" ||
            (await contextToggle.getAttribute("aria-pressed")) === "true";
          if (!panelWasOpen) {
            await contextToggle.click();
          }
          await expect(page.getByTestId("ai-island")).toHaveAttribute(
            "data-concealed",
            "true",
            { timeout: 10_000 },
          );
          if (!panelWasOpen) {
            await contextToggle.click();
          }
        }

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
        await context.unrouteAll({ behavior: "ignoreErrors" });
        await context.close();
      }
    });
  }
});
