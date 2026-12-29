// SPDX-License-Identifier: AGPL-3.0-or-later

import { expect, test, type Locator } from "@playwright/test";

import { injectSessionCookies } from "../../../../adminfrontend/e2e/fixtures/auth";
import {
  DEFAULT_SMOKE_USER_EMAIL,
  DEFAULT_SMOKE_USER_PASSWORD,
  signInViaApi,
} from "../../../shared/auth-helper";
import {
  getAccountLocale,
  setAccountLocale,
} from "../../../shared/user-preferences-helper";
import {
  getSmokeWorkspaceId,
  smokeGql,
  waitForWorkspaceReady,
  waitForWorkspaceDocSync,
} from "../../../shared/workspace-helper";

const frontend =
  process.env.MYOXUS_FRONTEND_BASE_URL ?? "http://localhost:3010";
const api = process.env.MYOXUS_API_BASE_URL ?? "http://localhost:3001";
const graphql = `${frontend}/graphql`;
let cookies: string[];
let workspaceId: string;
let docId: string | undefined;
let originalLocale: string | null | undefined;

async function displayedExcerpt(card: Locator, text: string) {
  const excerpt = card.locator(
    '[data-page-preview="ready"] [data-myoxus-ui-role="document-excerpt-preview"]',
  );
  await expect(excerpt).toBeVisible();
  await expect(excerpt).toHaveText(text);
}

test.beforeAll(async ({ request }) => {
  cookies = await signInViaApi(
    request,
    api,
    DEFAULT_SMOKE_USER_EMAIL,
    DEFAULT_SMOKE_USER_PASSWORD,
  );
  workspaceId = await getSmokeWorkspaceId(request, graphql, cookies);
  const preferenceTarget = { request, gqlEndpoint: graphql, cookies };
  originalLocale = await getAccountLocale(preferenceTarget);
  await setAccountLocale(preferenceTarget, "en");
});

test.afterAll(async ({ request }) => {
  if (originalLocale !== undefined) {
    await setAccountLocale(
      { request, gqlEndpoint: graphql, cookies },
      originalLocale,
    );
  }
});

test("Page cards consume fresh excerpts and private SVG reads preserve the revision", async ({
  page,
  context,
}, testInfo) => {
  test.setTimeout(120_000);
  await injectSessionCookies(context, cookies);
  await page.emulateMedia({ colorScheme: "light" });
  const listing = `${frontend}/workspace/${workspaceId}/all`;
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const amber = "Amber river: the first persisted preview sentence.";
  const cobalt =
    "Cobalt meadow: replacement content must change the visible image.";
  await page.goto(listing);
  await waitForWorkspaceReady(page, { allDocs: true });
  await page.getByTestId("sidebar-new-page-button").click();
  await page.getByTestId("sidebar-new-menu-page").click();
  const title = `Preview journey ${Date.now()}`;
  await page.locator("[data-page-title]").first().fill(title);
  docId = new URL(page.url()).pathname.split("/").at(-1)!;
  const body = page
    .locator("[data-page-body][contenteditable=true] [data-page-text]")
    .first();
  await body.click();
  await page.keyboard.insertText(amber);
  await page.getByTestId("all-docs-sidebar-filter-all").click();
  await page
    .getByRole("radio", { name: "Grid", exact: true })
    .locator("..")
    .click();
  const card = page.locator(`a[href$="/${docId}"]`);
  await expect(card).toContainText(title);
  const previewUrl = `/api/workspaces/${workspaceId}/docs/${docId}/preview`;
  const read = () =>
    page.evaluate(async (url) => {
      const response = await fetch(`${url}?colorScheme=light`);
      if (!response.ok) throw new Error(`Preview HTTP ${response.status}`);
      return {
        revision: response.headers.get("x-doc-revision"),
        svg: await response.text(),
      };
    }, previewUrl);
  await displayedExcerpt(card, amber);
  const before = await read();
  expect(before.svg).toContain("<svg");
  expect(before.svg).not.toMatch(/<text\b|<foreignObject\b/);

  await card.click();
  await body.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.insertText(cobalt);
  await page.getByTestId("all-docs-sidebar-filter-all").click();
  await displayedExcerpt(card, cobalt);
  const stable = await read();
  expect(stable.svg).not.toBe(before.svg);
  expect(stable.revision).not.toBe(before.revision);
  expect(stable.revision).not.toBeNull();
  await page.reload();
  await waitForWorkspaceReady(page, { allDocs: true });
  await waitForWorkspaceDocSync(page, docId);
  const syncedAt = Date.now();
  await displayedExcerpt(card, cobalt);
  expect(await read()).toEqual(stable);

  // Observe native networking before any routing: Playwright interception
  // disables the browser HTTP cache and cannot prove body reuse after a 304.
  const cdp = await context.newCDPSession(page);
  await cdp.send("Network.enable");
  const batchPath = `/api/workspaces/${workspaceId}/docs/preview-excerpts`;
  let excerptReads = 0;
  page.on("request", (request) => {
    if (
      request.url().endsWith(batchPath) &&
      request.postDataJSON()?.docIds.includes(docId)
    )
      excerptReads++;
  });
  const network = new Map<
    string,
    { status?: number; encodedBodyBytes: number }
  >();
  cdp.on("Network.requestWillBeSent", ({ requestId, request }) => {
    if (request.url.includes(`${previewUrl}?colorScheme=light`))
      network.set(requestId, { encodedBodyBytes: 0 });
  });
  cdp.on("Network.responseReceivedExtraInfo", ({ requestId, statusCode }) => {
    const entry = network.get(requestId);
    if (entry) entry.status = statusCode;
  });
  cdp.on("Network.dataReceived", ({ requestId, encodedDataLength }) => {
    const entry = network.get(requestId);
    if (entry) entry.encodedBodyBytes += encodedDataLength;
  });
  await displayedExcerpt(card, cobalt);
  const mountedCard = await card.elementHandle();
  if (!mountedCard) throw new Error("Expected mounted preview card");
  const scrollOwner = await card.evaluateHandle((element) => {
    let parent = element.parentElement;
    while (
      parent &&
      (!/(auto|scroll)/.test(getComputedStyle(parent).overflowY) ||
        parent.scrollHeight <= parent.clientHeight)
    )
      parent = parent.parentElement;
    if (!parent) throw new Error("Missing product scroll owner");
    return parent;
  });
  const scroll = await scrollOwner.evaluate(
    (parent, cardBottom) => {
      const viewport = parent.getBoundingClientRect();
      return {
        top: viewport.top,
        delta: cardBottom - viewport.top + 20,
        available: parent.scrollHeight - parent.clientHeight - parent.scrollTop,
      };
    },
    await card.evaluate((element) => element.getBoundingClientRect().bottom),
  );
  expect(scroll.available).toBeGreaterThan(scroll.delta);
  // DocSync.docState$ and DocFrontend.docState$ each apply a trailing 1s
  // throttleTime, so ServerPagePreview's post-reload syncing->synced refresh
  // can flush up to 2s after unthrottled waitForWorkspaceDocSync resolves.
  // Let that trailing window settle before asserting zero visibility refetches.
  await expect
    .poll(async () => {
      if (Date.now() - syncedAt < 2_100) return false;
      return (
        (await card
          .locator("[data-page-preview]")
          .getAttribute("data-page-preview")) === "ready"
      );
    })
    .toBe(true);
  await displayedExcerpt(card, cobalt);
  network.clear();
  excerptReads = 0;
  const mountedPreview = await card
    .locator('[data-page-preview="ready"]')
    .elementHandle();
  if (!mountedPreview) throw new Error("Missing mounted excerpt");
  await scrollOwner.evaluate(
    (parent, delta) => parent.scrollBy(0, delta),
    scroll.delta,
  );
  await expect
    .poll(async () =>
      mountedCard.evaluate((element) => element.getBoundingClientRect().bottom),
    )
    .toBeLessThan(scroll.top);
  expect(await mountedCard.evaluate((element) => element.isConnected)).toBe(
    true,
  );
  await scrollOwner.evaluate(
    (parent, delta) => parent.scrollBy(0, -delta),
    scroll.delta,
  );
  await expect(card).toBeInViewport();
  expect(await mountedPreview.evaluate((element) => element.isConnected)).toBe(
    true,
  );
  await displayedExcerpt(card, cobalt);
  expect(
    excerptReads,
    "mounted ready cards must not refetch on visibility changes",
  ).toBe(0);
  await scrollOwner.dispose();

  // Remounts reuse authorized excerpts. The separate SVG endpoint revalidates via HTTP.
  await page
    .getByRole("radio", { name: "List", exact: true })
    .locator("..")
    .click();
  await expect
    .poll(() => mountedCard.evaluate((element) => element.isConnected))
    .toBe(false);
  await page
    .getByRole("radio", { name: "Grid", exact: true })
    .locator("..")
    .click();
  await displayedExcerpt(card, cobalt);
  expect(excerptReads).toBe(0);
  expect(await read()).toEqual(stable);
  await expect
    .poll(
      () =>
        [...network.values()].filter((entry) => entry.status === 304).length,
    )
    .toBeGreaterThan(0);
  expect(
    [...network.values()].every(
      (entry) => entry.status === 304 && entry.encodedBodyBytes === 0,
    ),
  ).toBe(true);
  await testInfo.attach("preview-http-revalidation", {
    body: JSON.stringify([...network.values()], null, 2),
    contentType: "application/json",
  });
  await cdp.detach();

  // A fresh context in the page drops the in-memory cache. Only fail
  // batches for this document. Retry uses the real authenticated response.
  const pattern = `**${batchPath}`;
  await page.route(pattern, (route) =>
    route.request().postDataJSON().docIds.includes(docId)
      ? route.fulfill({ status: 500, body: "Synthetic failure" })
      : route.continue(),
  );
  await page.reload();
  await waitForWorkspaceReady(page, { allDocs: true });
  await expect(
    card.getByRole("button", { name: "Retry", exact: true }),
  ).toBeVisible();
  await card.click();
  await expect(body).toHaveText(cobalt);
  await page.getByTestId("all-docs-sidebar-filter-all").click();
  await expect(
    card.getByRole("button", { name: "Retry", exact: true }),
  ).toBeVisible();
  await page.unroute(pattern);
  await card.getByRole("button", { name: "Retry", exact: true }).click();
  await displayedExcerpt(card, cobalt);
  expect(page.url()).toBe(listing);
  expect(await read()).toEqual(stable);
  await card.click();
  await expect(body).toHaveText(cobalt);
  expect(errors).toEqual([]);
});

test.afterEach(async ({ page, request }) => {
  const listing = `${frontend}/workspace/${workspaceId}/all`;
  if (docId) {
    await page.unrouteAll({ behavior: "wait" });
    await page.goto(listing);
    await page
      .getByRole("radio", { name: "List", exact: true })
      .locator("..")
      .click();
    const item = page.locator(
      `[data-testid="doc-list-item"][data-doc-id="${docId}"]`,
    );
    await item.hover();
    await item.getByTestId("doc-list-operation-button").click();
    await page.getByTestId("doc-list-operation-trash").click();
    await page.getByRole("dialog").getByTestId("confirm-modal-confirm").click();
    await expect(item).toHaveCount(0);
    // Trashing from /all only mutates workspace root metadata; after a fresh
    // listing navigation the trashed doc itself is not opened in DocSyncPeer.
    await waitForWorkspaceDocSync(page);
    const unavailable = await page.evaluate(
      async (url) => (await fetch(url)).status,
      `/api/workspaces/${workspaceId}/docs/${docId}/preview`,
    );
    expect([403, 404]).toContain(unavailable);
    const deleted = await smokeGql<{
      deleteDocumentPermanently: { deleted: number; failed: number };
    }>(
      request,
      graphql,
      cookies,
      `mutation CleanupPreview($input: DeleteDocumentPermanentlyInput!) {
          deleteDocumentPermanently(input: $input) { deleted failed }
        }`,
      { input: { workspaceId, docId } },
    );
    expect(deleted.deleteDocumentPermanently).toEqual({
      deleted: 1,
      failed: 0,
    });
  }
});
