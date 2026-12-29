// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  expect,
  request as requestFactory,
  test,
  type Page,
} from "@playwright/test";

import {
  ensureAdminUser,
  getCachedAdminStorageState,
  gqlRequest,
} from "../../../../adminfrontend/e2e/fixtures/auth";
import { waitForWorkspaceReady } from "../../../shared/workspace-helper";

const frontend =
  process.env.MYOXUS_FRONTEND_BASE_URL ?? "http://localhost:3010";

async function waitForDocSynced(page: Page, docId: string) {
  await page.evaluate(async (id) => {
    const workspace = (
      window as Window & {
        currentWorkspace?: {
          id: string;
          engine: {
            doc: {
              waitForSynced: (id: string, signal: AbortSignal) => Promise<void>;
            };
          };
        };
      }
    ).currentWorkspace;
    if (!workspace) throw new Error("No active workspace");
    const signal = AbortSignal.timeout(20_000);
    await workspace.engine.doc.waitForSynced(id, signal);
    await workspace.engine.doc.waitForSynced(workspace.id, signal);
  }, docId);
}

let workspaceId = "";

test.describe("Wide table horizontal scrolling and rightmost column resize", () => {
  test.use({
    serviceWorkers: "block",
    viewport: { width: 1440, height: 1000 },
  });

  test.beforeAll(async ({ request }) => {
    await ensureAdminUser(request);
    const created = await gqlRequest<{ createWorkspace: { id: string } }>(
      request,
      `mutation { createWorkspace { id } }`,
    );
    workspaceId = created.createWorkspace.id;
  });

  test.afterAll(async ({ request }) => {
    if (!workspaceId) return;
    await ensureAdminUser(request);
    await gqlRequest(
      request,
      `mutation DeleteWideTableWorkspace($id: ID!) { admin { deleteWorkspace(id: $id) } }`,
      { id: workspaceId },
    );
  });

  test("wide document PageTable exposes a horizontal scrollbar and lets the rightmost column widen", async ({
    context,
    page,
  }) => {
    test.setTimeout(120_000);
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (message) => {
      if (message.type() === "error") errors.push(message.text());
    });

    const adminState = await getCachedAdminStorageState(requestFactory);
    await context.addCookies(adminState.cookies);

    await page.goto(`${frontend}/workspace/${workspaceId}/all`);
    await waitForWorkspaceReady(page, { allDocs: true });
    await page.getByTestId("sidebar-new-page-button").click();
    await page.getByTestId("sidebar-new-menu-page").click();
    await page.waitForURL((url) => !url.pathname.endsWith("/all"));
    const docId = new URL(page.url()).pathname.split("/").at(-1)!;

    const firstParagraph = page
      .locator("[data-page-body] [data-page-text]")
      .first();
    await firstParagraph.waitFor({ state: "visible", timeout: 20_000 });
    await firstParagraph.click();
    await page.keyboard.type("/table");
    await page.getByTestId("slash-menu-item-block-table-insert").click();

    const tableContainer = page.locator("[data-page-table]").first();
    await expect(tableContainer).toBeVisible();

    // Drag the rightmost default column (280px) wider by +150px.
    const initialRightmost = await page.evaluate(() => {
      const cells = Array.from(
        document.querySelectorAll<HTMLElement>(
          "[data-page-table] thead tr:first-child > [data-table-cell]",
        ),
      );
      const last = cells.at(-1)!;
      const resizer = last.querySelector<HTMLElement>("[data-col-resizer]")!;
      const rect = resizer.getBoundingClientRect();
      return {
        width: Math.round(last.getBoundingClientRect().width),
        x: rect.left + rect.width / 2,
        y: rect.top + rect.height / 2,
      };
    });
    expect(initialRightmost.width).toBeGreaterThanOrEqual(270);

    await page.mouse.move(initialRightmost.x, initialRightmost.y);
    await page.mouse.down();
    await page.mouse.move(initialRightmost.x + 150, initialRightmost.y, {
      steps: 10,
    });
    await page.mouse.up();

    await expect
      .poll(() =>
        page.evaluate(() => {
          const cells = Array.from(
            document.querySelectorAll<HTMLElement>(
              "[data-page-table] thead tr:first-child > [data-table-cell]",
            ),
          );
          return Math.round(cells.at(-1)!.getBoundingClientRect().width);
        }),
      )
      .toBeGreaterThanOrEqual(initialRightmost.width + 120);

    // Add 7 more columns so the table overflows the editor rail horizontally.
    for (let i = 0; i < 7; i++) {
      await tableContainer
        .locator('[data-table-edge="add-column"]')
        .click({ force: true });
    }

    const scrollViewport = tableContainer
      .locator(
        '[data-myoxus-ui-role="page-table-scroll-container"] .mantine-ScrollArea-viewport',
      )
      .first();

    // Move pointer away from the table to prove the horizontal scrollbar is visible at rest.
    await page.mouse.move(10, 10);

    await expect
      .poll(() =>
        tableContainer.evaluate((el) => {
          const vp = el.querySelector<HTMLElement>(
            '[data-myoxus-ui-role="page-table-scroll-container"] .mantine-ScrollArea-viewport',
          );
          const hScrollbar = el.querySelector<HTMLElement>(
            '.mantine-ScrollArea-scrollbar[data-orientation="horizontal"]',
          );
          const sbRect = hScrollbar?.getBoundingClientRect();
          return {
            clientWidth: vp?.clientWidth ?? 0,
            scrollWidth: vp?.scrollWidth ?? 0,
            hasScrollbar: Boolean(hScrollbar),
            scrollbarState: hScrollbar?.getAttribute("data-state") ?? null,
            scrollbarHeight: sbRect ? Math.round(sbRect.height) : 0,
            scrollbarWidth: sbRect ? Math.round(sbRect.width) : 0,
          };
        }),
      )
      .toEqual(
        expect.objectContaining({
          hasScrollbar: true,
          scrollbarState: "visible",
        }),
      );

    const scrollMetrics = await tableContainer.evaluate((el) => {
      const vp = el.querySelector<HTMLElement>(
        '[data-myoxus-ui-role="page-table-scroll-container"] .mantine-ScrollArea-viewport',
      )!;
      const hScrollbar = el.querySelector<HTMLElement>(
        '.mantine-ScrollArea-scrollbar[data-orientation="horizontal"]',
      )!;
      const sbRect = hScrollbar.getBoundingClientRect();
      return {
        clientWidth: vp.clientWidth,
        scrollWidth: vp.scrollWidth,
        scrollbarHeight: Math.round(sbRect.height),
        scrollbarWidth: Math.round(sbRect.width),
      };
    });
    expect(scrollMetrics.scrollWidth).toBeGreaterThan(
      scrollMetrics.clientWidth + 200,
    );
    expect(scrollMetrics.scrollbarHeight).toBeGreaterThan(0);
    expect(scrollMetrics.scrollbarWidth).toBeGreaterThan(0);

    // Drag the horizontal scrollbar thumb rightward with the mouse to reach the rightmost column.
    const thumbRect = await tableContainer
      .locator(
        '.mantine-ScrollArea-scrollbar[data-orientation="horizontal"] .mantine-ScrollArea-thumb',
      )
      .first()
      .boundingBox();
    expect(thumbRect).not.toBeNull();
    await scrollViewport.evaluate((el) => {
      el.scrollLeft = 0;
    });
    const thumbAfterReset = await tableContainer
      .locator(
        '.mantine-ScrollArea-scrollbar[data-orientation="horizontal"] .mantine-ScrollArea-thumb',
      )
      .first()
      .boundingBox();
    expect(thumbAfterReset).not.toBeNull();
    await page.mouse.move(
      thumbAfterReset!.x + thumbAfterReset!.width / 2,
      thumbAfterReset!.y + thumbAfterReset!.height / 2,
    );
    await page.mouse.down();
    await page.mouse.move(
      thumbAfterReset!.x + thumbAfterReset!.width / 2 + 400,
      thumbAfterReset!.y + thumbAfterReset!.height / 2,
      { steps: 10 },
    );
    await page.mouse.up();
    await expect
      .poll(() => scrollViewport.evaluate((el) => el.scrollLeft))
      .toBeGreaterThan(150);

    // Scroll all the way right, verify rightmost column is reachable and resizable.
    await scrollViewport.evaluate((el) => {
      el.scrollLeft = el.scrollWidth;
    });

    const wideRightmost = await page.evaluate(() => {
      const container =
        document.querySelector<HTMLElement>("[data-page-table]")!;
      const viewport = container.querySelector<HTMLElement>(
        '[data-myoxus-ui-role="page-table-scroll-container"] .mantine-ScrollArea-viewport',
      )!;
      const viewportRect = viewport.getBoundingClientRect();
      const cells = Array.from(
        container.querySelectorAll<HTMLElement>(
          "thead tr:first-child > [data-table-cell]",
        ),
      );
      const last = cells.at(-1)!;
      const lastRect = last.getBoundingClientRect();
      const resizer = last.querySelector<HTMLElement>("[data-col-resizer]")!;
      const resizerRect = resizer.getBoundingClientRect();
      return {
        scrollLeft: viewport.scrollLeft,
        lastRight: Math.round(lastRect.right),
        viewportRight: Math.round(viewportRect.right),
        width: Math.round(lastRect.width),
        x: resizerRect.left + resizerRect.width / 2,
        y: resizerRect.top + resizerRect.height / 2,
      };
    });
    expect(wideRightmost.scrollLeft).toBeGreaterThan(0);
    expect(wideRightmost.lastRight).toBeLessThanOrEqual(
      wideRightmost.viewportRight + 2,
    );

    // Widen the rightmost column of the wide table past 240px (120px -> ~280px).
    await page.mouse.move(wideRightmost.x, wideRightmost.y);
    await page.mouse.down();
    await page.mouse.move(wideRightmost.x + 160, wideRightmost.y, {
      steps: 10,
    });
    await page.mouse.up();

    const widenedWidth = await page.evaluate(() => {
      const cells = Array.from(
        document.querySelectorAll<HTMLElement>(
          "[data-page-table] thead tr:first-child > [data-table-cell]",
        ),
      );
      return Math.round(cells.at(-1)!.getBoundingClientRect().width);
    });
    expect(widenedWidth).toBeGreaterThanOrEqual(260);

    await waitForDocSynced(page, docId);
    await page.reload();
    await expect(page.locator("[data-page-table]").first()).toBeVisible({
      timeout: 20_000,
    });
    const persistedWidth = await page.evaluate(() => {
      const cells = Array.from(
        document.querySelectorAll<HTMLElement>(
          "[data-page-table] thead tr:first-child > [data-table-cell]",
        ),
      );
      return Math.round(cells.at(-1)!.getBoundingClientRect().width);
    });
    expect(persistedWidth).toBeGreaterThanOrEqual(260);
    expect(errors).toEqual([]);
  });

  test("wide DatabaseTableView renders a visible horizontal scrollbar and resizes the rightmost column", async ({
    context,
    page,
    request,
  }) => {
    test.setTimeout(120_000);
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("console", (message) => {
      if (message.type() === "error") errors.push(message.text());
    });

    await ensureAdminUser(request);
    const createdDb = await gqlRequest<{
      createDatabase: { database: { id: string } };
    }>(
      request,
      `mutation($input: CreateDatabaseInput!) { createDatabase(input: $input) { database { id } } }`,
      { input: { workspaceId, title: "Wide Scroll & Resize DB" } },
    );
    const databaseId = createdDb.createDatabase.database.id;

    const adminState = await getCachedAdminStorageState(requestFactory);
    await context.addCookies(adminState.cookies);

    await page.goto(
      `${frontend}/workspace/${workspaceId}/databases/${databaseId}`,
    );
    await page
      .getByTestId("database-table-grid")
      .waitFor({ state: "visible", timeout: 25_000 });

    for (let i = 1; i <= 10; i++) {
      await page.getByTestId("database-field-plus").click();
      await page
        .getByTestId("database-table-create-field-name")
        .fill(`Column ${i} Wide`);
      await page.getByTestId("database-table-create-field-submit").click();
      await expect(
        page.getByRole("columnheader", {
          name: new RegExp(`Column ${i} Wide`),
        }),
      ).toBeVisible({ timeout: 10_000 });
    }

    // Move pointer away from the table to prove the horizontal scrollbar is visible at rest.
    await page.mouse.move(10, 10);

    const dbScrollState = await page.evaluate(() => {
      const container = document.querySelector<HTMLElement>(
        '[data-myoxus-ui-role="table-scroll-container"]',
      )!;
      const viewport = container.querySelector<HTMLElement>(
        ".mantine-ScrollArea-viewport",
      )!;
      const hScrollbar = container.querySelector<HTMLElement>(
        '.mantine-ScrollArea-scrollbar[data-orientation="horizontal"]',
      );
      const sbRect = hScrollbar?.getBoundingClientRect();
      return {
        clientWidth: viewport.clientWidth,
        scrollWidth: viewport.scrollWidth,
        hasScrollbar: Boolean(hScrollbar),
        scrollbarState: hScrollbar?.getAttribute("data-state"),
        scrollbarHeight: sbRect ? Math.round(sbRect.height) : 0,
        scrollbarWidth: sbRect ? Math.round(sbRect.width) : 0,
      };
    });
    expect(dbScrollState.scrollWidth).toBeGreaterThan(
      dbScrollState.clientWidth + 100,
    );
    expect(dbScrollState.hasScrollbar).toBe(true);
    expect(dbScrollState.scrollbarState).toBe("visible");
    expect(dbScrollState.scrollbarHeight).toBeGreaterThan(0);
    expect(dbScrollState.scrollbarWidth).toBeGreaterThan(0);

    // Scroll to the right end and widen the rightmost data column by +110px.
    await page.evaluate(() => {
      const viewport = document.querySelector<HTMLElement>(
        '[data-myoxus-ui-role="table-scroll-container"] .mantine-ScrollArea-viewport',
      )!;
      viewport.scrollLeft = viewport.scrollWidth;
    });

    const rightmostHandle = await page.evaluate(() => {
      const handles = Array.from(
        document.querySelectorAll<HTMLElement>(
          '[data-testid="database-field-resize-handle"]',
        ),
      );
      const last = handles.at(-1)!;
      const header = last.closest<HTMLElement>("[role='columnheader']")!;
      const rect = last.getBoundingClientRect();
      return {
        width: Math.round(header.getBoundingClientRect().width),
        x: rect.left + rect.width / 2,
        y: rect.top + rect.height / 2,
      };
    });

    await page.mouse.move(rightmostHandle.x, rightmostHandle.y);
    await page.mouse.down();
    await page.mouse.move(rightmostHandle.x + 110, rightmostHandle.y, {
      steps: 10,
    });
    await page.mouse.up();

    await expect
      .poll(() =>
        page.evaluate(() => {
          const handles = Array.from(
            document.querySelectorAll<HTMLElement>(
              '[data-testid="database-field-resize-handle"]',
            ),
          );
          const header = handles
            .at(-1)!
            .closest<HTMLElement>("[role='columnheader']")!;
          return Math.round(header.getBoundingClientRect().width);
        }),
      )
      .toBeGreaterThanOrEqual(rightmostHandle.width + 80);

    expect(errors).toEqual([]);
  });
});
