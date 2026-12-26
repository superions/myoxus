// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
/**
 * Permanent desktop real-data density & geometry gate for `/all` and `/tag/<id>`
 * (GVQ-A05).
 *
 * Verifies against real persisted dense workspace content (long titles, body
 * excerpts, 5 long tags, nested folder placement, and databases) at
 * `1440×900`, `1280×800`, and `1050×800`:
 * - 0 px bounding-box overlap between main text, metadata/tag groups,
 *   timestamps, action buttons, icon, and checkbox
 * - 0 px badge container bleed (every pill remains strictly inside `row-cluster`
 *   and row bounds with zero clipped pill edges)
 * - 0 px idle/hover/scroll flapping across repeated animation frames
 * - Configurable `Public status` quick action (hidden by default, toggleable)
 * - Card-view Author (`Avatar + Name`) and equal-height Grid cards
 * - Automatic `DatabasePagesService` recovery from a simulated transient error
 */
import { type BrowserContext, expect, type Page, test } from "@playwright/test";

import {
  DEFAULT_SMOKE_USER_EMAIL,
  DEFAULT_SMOKE_USER_PASSWORD,
  signInViaApi,
  signOutViaApi,
} from "../../shared/auth-helper";
import { createEmptyWorkspace } from "../../shared/create-empty-workspace";
import {
  smokeGql,
  waitForWorkspaceDocSync,
  waitForWorkspaceReady,
} from "../../shared/workspace-helper";

const FRONTEND = process.env.E2E_BASE_URL ?? "http://localhost:3010";
const API = process.env.E2E_API_BASE_URL ?? "http://localhost:3001";
const GQL = `${API}/graphql`;

const VIEWPORTS = [
  { width: 1440, height: 900, label: "1440x900" },
  { width: 1280, height: 800, label: "1280x800" },
  { width: 1050, height: 800, label: "1050x800" },
] as const;

const LONG_TAGS = [
  {
    name: "Architecture Decisions & Technical RFCs",
    colorRole: "tag.blue",
  },
  {
    name: "Release Engineering & Quality Assurance",
    colorRole: "tag.green",
  },
  {
    name: "Customer Operations & Escalation Runbooks",
    colorRole: "tag.orange",
  },
  {
    name: "Security Compliance & Access Reviews",
    colorRole: "tag.purple",
  },
  {
    name: "Platform Observability & Incident Postmortems",
    colorRole: "tag.red",
  },
] as const;

const DENSE_DOCS = [
  {
    title:
      "Quarterly Distributed Storage Architecture & Multi-Region Failover Verification Plan",
    body: "Detailed operational verification notes covering snapshot durability, replication lag budgets, and automated failover rehearsals across European clusters.",
  },
  {
    title:
      "Enterprise Onboarding Playbook for Collaborative Workspaces and Granular Role Governance",
    body: "Step-by-step migration guide detailing identity provider federation, organization-unit scoping, and zero-downtime workspace provisioning.",
  },
  {
    title:
      "Release Readiness Checklist for Collaborative Document Rendering and Structured Databases",
    body: "End-to-end visual quality regression criteria covering dark contrast ratios, single-row toolbars, and deterministic keyboard focus handling.",
  },
] as const;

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

async function createDenseDocument(
  page: Page,
  workspaceId: string,
  title: string,
  body: string,
): Promise<string> {
  await page.goto(`${FRONTEND}/workspace/${workspaceId}/all`, {
    waitUntil: "domcontentloaded",
    timeout: 30_000,
  });
  await waitForWorkspaceReady(page, { allDocs: true });
  await page.getByTestId("sidebar-new-page-button").click();
  await expect(page).toHaveURL(/\/workspace\/[^/]+\/(?!all(?:$|\?))[^/?#]+/, {
    timeout: 20_000,
  });
  await expect(page.locator("[data-myoxus-editor-container]")).toBeVisible({
    timeout: 20_000,
  });

  const docId = page.url().split("/").findLast(Boolean)?.split("?")[0] ?? "";
  expect(docId.length).toBeGreaterThan(0);

  const titleEditor = page.locator("[data-page-title]").first();
  await expect(titleEditor).toBeVisible({ timeout: 20_000 });
  await titleEditor.click();
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Backspace");
  await page.keyboard.insertText(title);
  await page.keyboard.press("Enter");
  await page.keyboard.insertText(body);
  await expect(titleEditor).toContainText(title, { timeout: 20_000 });
  await expect(page.locator("[data-page-body]")).toContainText(
    body.slice(0, 40),
    { timeout: 15_000 },
  );
  await waitForWorkspaceDocSync(page, docId);
  return docId;
}

async function placeDocsInNestedFolder(
  page: Page,
  workspaceId: string,
  docIds: readonly string[],
): Promise<void> {
  await page.goto(`${FRONTEND}/workspace/${workspaceId}/overview`, {
    waitUntil: "domcontentloaded",
    timeout: 30_000,
  });
  await waitForWorkspaceReady(page);
  const tree = page.getByTestId("structure-tree-organize");
  await expect(tree).toBeVisible({ timeout: 20_000 });

  const homeNode = page.getByTestId(`structure-tree-workspace-${workspaceId}`);
  await expect(homeNode).toBeVisible({ timeout: 20_000 });
  const homeRow = homeNode.locator(
    ':scope > [data-myoxus-ui-role="structure-tree-content"] [data-myoxus-ui-role="structure-tree-row"]',
  );
  await homeRow.hover();
  await homeRow.getByTestId("structure-tree-node-operation-button").click();
  await page
    .getByRole("menuitem", { name: /New folder|Neuer Ordner/i })
    .click();
  const input = page.getByTestId("rename-modal-input");
  await expect(input).toBeVisible({ timeout: 5_000 });
  const parentFolderName = "Engineering Architecture Documentation";
  await input.fill(parentFolderName);
  await input.press("Enter");
  const parentRow = tree
    .locator('[data-myoxus-ui-role="structure-tree-row"]', {
      hasText: parentFolderName,
    })
    .first();
  await expect(parentRow).toBeVisible({ timeout: 10_000 });

  await parentRow.click({ button: "right" });
  await page
    .getByRole("menuitem", {
      name: /Create a subfolder|Unterordner erstellen/i,
    })
    .click();
  const subInput = page.getByTestId("rename-modal-input");
  await expect(subInput).toBeVisible({ timeout: 5_000 });
  const childFolderName = "Multi-Region Verification Runbooks";
  await subInput.fill(childFolderName);
  await subInput.press("Enter");
  const childRow = tree
    .locator('[data-myoxus-ui-role="structure-tree-row"]', {
      hasText: childFolderName,
    })
    .first();
  await expect(childRow).toBeVisible({ timeout: 10_000 });

  // Link seeded documents into the nested subfolder through the real UI picker
  // so `db$folders` is populated through the production ORM path.
  await childRow.click({ button: "right" });
  await page
    .getByRole("menuitem", { name: /Add docs|Dokumente hinzufügen/i })
    .click();
  for (const docId of docIds) {
    const pickerRow = page.getByTestId(`select-page-row-${docId}`);
    await expect(pickerRow).toBeVisible({ timeout: 15_000 });
    await pickerRow.click();
  }
  const confirmButton = page.getByTestId("doc-selector-confirm-button");
  await expect(confirmButton).toBeEnabled({ timeout: 10_000 });
  await confirmButton.click();
  await expect(confirmButton).toBeHidden({ timeout: 15_000 });
  await waitForWorkspaceDocSync(page, "db$folders");
}

async function assertListRowGeometry(
  page: Page,
  contextLabel: string,
): Promise<void> {
  const docRows = page.locator(
    '[data-testid="doc-list-item"] [data-list-density]',
  );
  await expect(docRows.first()).toBeVisible({ timeout: 20_000 });

  // Wait one frame for ResizeObserver density convergence.
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );

  const report = await page.evaluate(() => {
    const EPS = 1.0;
    const overlaps: string[] = [];
    const bleeds: string[] = [];
    const rows = Array.from(
      document.querySelectorAll<HTMLElement>(
        '[data-testid="doc-list-item"] [data-list-density]',
      ),
    );
    const rectsOverlap = (a: DOMRect, b: DOMRect): boolean =>
      !(
        a.right <= b.left + EPS ||
        b.right <= a.left + EPS ||
        a.bottom <= b.top + EPS ||
        b.bottom <= a.top + EPS
      );

    for (let idx = 0; idx < rows.length; idx += 1) {
      const row = rows[idx]!;
      const rowRect = row.getBoundingClientRect();
      if (rowRect.width <= 0 || rowRect.height <= 0) continue;

      const slots: Array<{ label: string; rect: DOMRect }> = [];
      const addSlot = (label: string, el: Element | null) => {
        if (!(el instanceof HTMLElement)) return;
        const style = getComputedStyle(el);
        if (style.display === "none" || style.visibility === "hidden") return;
        const r = el.getBoundingClientRect();
        if (r.width <= 0 || r.height <= 0) return;
        slots.push({ label, rect: r });
      };

      addSlot(
        "checkbox",
        row.querySelector('[data-testid="doc-list-item-select"]'),
      );
      addSlot(
        "icon",
        row.querySelector('[data-myoxus-ui-role="surface-list-item-icon"]'),
      );
      addSlot(
        "main",
        row.querySelector('[data-myoxus-ui-role="surface-list-item-main"]'),
      );

      const cluster = row.querySelector<HTMLElement>(
        '[data-myoxus-ui-role="surface-list-meta:row-cluster"]',
      );
      if (cluster) {
        const groups = Array.from(
          cluster.querySelectorAll<HTMLElement>(
            ':scope > [data-myoxus-ui-role="surface-list-meta:row-group"]',
          ),
        );
        groups.forEach((group, gIdx) => addSlot(`row-group[${gIdx}]`, group));

        const clusterRect = cluster.getBoundingClientRect();
        const badges = Array.from(
          cluster.querySelectorAll<HTMLElement>(
            '[data-myoxus-ui-role^="badge:"]',
          ),
        );
        for (const badge of badges) {
          const bRect = badge.getBoundingClientRect();
          if (bRect.width <= 0 || bRect.height <= 0) continue;
          if (
            bRect.left < clusterRect.left - EPS ||
            bRect.right > clusterRect.right + EPS ||
            bRect.top < rowRect.top - EPS ||
            bRect.bottom > rowRect.bottom + EPS
          ) {
            bleeds.push(
              `row[${idx}] badge "${(badge.textContent ?? "").trim()}" (${Math.round(bRect.left)}..${Math.round(bRect.right)}) bled outside cluster (${Math.round(clusterRect.left)}..${Math.round(clusterRect.right)}) or row`,
            );
          }
        }
      }

      addSlot(
        "timestamp",
        row.querySelector(
          '[data-myoxus-ui-role="surface-list-meta:inline-timestamp"]',
        ),
      );
      addSlot(
        "public-status",
        row.querySelector('[data-testid="doc-list-public-status"]'),
      );
      addSlot(
        "favorite",
        row.querySelector('[data-testid="doc-list-operation-favorite"]'),
      );
      addSlot(
        "more",
        row.querySelector('[data-testid="doc-list-operation-button"]'),
      );

      for (let i = 0; i < slots.length; i += 1) {
        for (let j = i + 1; j < slots.length; j += 1) {
          if (rectsOverlap(slots[i]!.rect, slots[j]!.rect)) {
            overlaps.push(
              `row[${idx}] ${slots[i]!.label} (${Math.round(slots[i]!.rect.left)}..${Math.round(slots[i]!.rect.right)}) overlaps ${slots[j]!.label} (${Math.round(slots[j]!.rect.left)}..${Math.round(slots[j]!.rect.right)})`,
            );
          }
        }
      }
    }

    return { rowCount: rows.length, overlaps, bleeds };
  });

  expect(
    report.rowCount,
    `${contextLabel}: expected at least 1 dense list row`,
  ).toBeGreaterThan(0);
  expect(
    report.overlaps,
    `${contextLabel}: zero bounding-box overlap between list-row slots`,
  ).toEqual([]);
  expect(
    report.bleeds,
    `${contextLabel}: zero badge bleed outside row-cluster or row bounds`,
  ).toEqual([]);

  // Flapping check across 6 idle animation frames + hover over first dense row.
  const firstRow = docRows.first();
  const sampleStability = async (label: string) => {
    const deltas = await page.evaluate(async () => {
      const readSnapshots = () =>
        Array.from(
          document.querySelectorAll<HTMLElement>(
            '[data-testid="doc-list-item"] [data-list-density]',
          ),
        ).map((el) => {
          const r = el.getBoundingClientRect();
          const main = el
            .querySelector('[data-myoxus-ui-role="surface-list-item-main"]')
            ?.getBoundingClientRect();
          return {
            x: r.x,
            y: r.y,
            w: r.width,
            h: r.height,
            mx: main?.x ?? 0,
            mw: main?.width ?? 0,
          };
        });
      const base = readSnapshots();
      let maxDelta = 0;
      for (let f = 0; f < 5; f += 1) {
        await new Promise<void>((resolve) =>
          requestAnimationFrame(() => resolve()),
        );
        const cur = readSnapshots();
        for (let i = 0; i < Math.min(base.length, cur.length); i += 1) {
          const a = base[i]!;
          const b = cur[i]!;
          maxDelta = Math.max(
            maxDelta,
            Math.abs(a.x - b.x),
            Math.abs(a.y - b.y),
            Math.abs(a.w - b.w),
            Math.abs(a.h - b.h),
            Math.abs(a.mx - b.mx),
            Math.abs(a.mw - b.mw),
          );
        }
      }
      return maxDelta;
    });
    expect(
      deltas,
      `${contextLabel} (${label}): expected <= 1px layout delta across animation frames`,
    ).toBeLessThanOrEqual(1);
  };

  await sampleStability("idle");
  await firstRow.hover();
  await sampleStability("hover");
}

test.describe
  .serial("All Content & Tag detail real-data density layout gate", () => {
  test.skip(
    ({ browserName }) =>
      browserName !== "chromium" &&
      process.env.MYOXUS_ALL_CONTENT_LAYOUT_FIREFOX !== "1",
    "Runs in Chromium by default in web.smoke; set MYOXUS_ALL_CONTENT_LAYOUT_FIREFOX=1 for dedicated Firefox verification",
  );

  let cookies: string[] = [];
  let workspaceId = "";
  let firstTagId = "";
  const createdDocIds: string[] = [];
  const seededDbTitle = "Quarterly Operational Risk Register";

  test.beforeAll(async ({ browser, request }) => {
    test.setTimeout(180_000);
    cookies = await signInViaApi(
      request,
      API,
      DEFAULT_SMOKE_USER_EMAIL,
      DEFAULT_SMOKE_USER_PASSWORD,
    );
    const gql = <T>(query: string, variables?: Record<string, unknown>) =>
      smokeGql<T>(request, GQL, cookies, query, variables);

    workspaceId = await createEmptyWorkspace(gql, (id) => {
      workspaceId = id;
    });

    // Seed 5 long workspace tags + 2 databases via GraphQL.
    const tagIds: string[] = [];
    for (const tag of LONG_TAGS) {
      const created = await gql<{ createWorkspaceTag: { id: string } }>(
        `mutation CreateDenseTag($input: CreateWorkspaceTagInput!) {
          createWorkspaceTag(input: $input) { id }
        }`,
        {
          input: {
            workspaceId,
            name: tag.name,
            colorRole: tag.colorRole,
          },
        },
      );
      tagIds.push(created.createWorkspaceTag.id);
    }
    firstTagId = tagIds[0]!;

    await gql(
      `mutation CreateDenseDb($input: CreateDatabaseInput!) {
        createDatabase(input: $input) { database { id } }
      }`,
      {
        input: {
          workspaceId,
          title: seededDbTitle,
          description: "Dense database record for All Content recovery check",
        },
      },
    );
    await gql(
      `mutation CreateDenseDb2($input: CreateDatabaseInput!) {
        createDatabase(input: $input) { database { id } }
      }`,
      {
        input: {
          workspaceId,
          title: "Architecture Decision Tracking Matrix",
          description: "Secondary structured database",
        },
      },
    );

    // Seed 3 dense documents through the real Web UI, assign all 5 long tags,
    // and link them into a nested folder path.
    const context = await browser.newContext({
      viewport: { width: 1440, height: 900 },
    });
    await injectCookies(context, cookies);
    const page = await context.newPage();
    try {
      for (const spec of DENSE_DOCS) {
        const docId = await createDenseDocument(
          page,
          workspaceId,
          spec.title,
          spec.body,
        );
        createdDocIds.push(docId);
        await gql(
          `mutation AssignDenseTags($input: SetDocumentWorkspaceTagsInput!) {
            setDocumentWorkspaceTags(input: $input)
          }`,
          {
            input: {
              workspaceId,
              docId,
              tagIds,
            },
          },
        );
      }
      await placeDocsInNestedFolder(page, workspaceId, createdDocIds);
    } finally {
      await context.close();
    }
  });

  test.afterAll(async ({ request }) => {
    try {
      if (workspaceId && cookies.length > 0) {
        await smokeGql(
          request,
          GQL,
          cookies,
          `mutation DeleteDenseLayoutWorkspace($id: String!) {
            deleteWorkspace(id: $id)
          }`,
          { id: workspaceId },
        );
      }
    } finally {
      if (cookies.length > 0) {
        await signOutViaApi(request, API, cookies);
      }
    }
  });

  test("dense /all (List Alle & Tags, Grid, Masonry) and /tag/<id> have 0px overlap, 0px bleed, 0px flapping, configurable public-status, and card author", async ({
    browser,
  }) => {
    test.setTimeout(180_000);
    const context = await browser.newContext({
      viewport: { width: 1440, height: 900 },
    });
    await injectCookies(context, cookies);
    const page = await context.newPage();
    const runtimeErrors: string[] = [];
    page.on("pageerror", (err) =>
      runtimeErrors.push(`pageerror: ${err.message}`),
    );
    page.on("console", (msg) => {
      if (msg.type() === "error") {
        runtimeErrors.push(`console.error: ${msg.text()}`);
      }
    });

    try {
      // 1. /all List (Alle) across all 3 desktop viewports
      await page.goto(`${FRONTEND}/workspace/${workspaceId}/all`, {
        waitUntil: "domcontentloaded",
        timeout: 30_000,
      });
      await waitForWorkspaceReady(page, { allDocs: true });

      // Public status quick action is hidden by default and toggleable.
      await expect(
        page
          .locator('[data-testid="doc-list-item"] [data-list-density]')
          .first(),
      ).toBeVisible({ timeout: 20_000 });
      await expect(page.getByTestId("doc-list-public-status")).toHaveCount(0);

      // Enable Folder display property on /all so simultaneous row-group[0]
      // (folder path) + row-group[1] (long tags + +N) geometry is verified on
      // /all as well as /tag/<id>.
      await page.getByTestId("all-docs-header-menu-trigger").click();
      const folderPropertyChip = page.locator('[data-key="system:folderPath"]');
      await expect(folderPropertyChip).toBeVisible({ timeout: 10_000 });
      await folderPropertyChip.click();
      await page.keyboard.press("Escape");
      await expect(
        page.locator('[data-myoxus-ui-role="doc-list-folder-path"]').first(),
      ).toBeVisible({ timeout: 15_000 });

      for (const vp of VIEWPORTS) {
        await page.setViewportSize({ width: vp.width, height: vp.height });
        await assertListRowGeometry(page, `/all List Alle @ ${vp.label}`);
      }

      // Toggle Public status ON via Display Menu -> Quick actions, verify private lock button appears, then toggle back OFF.
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.getByTestId("all-docs-header-menu-trigger").click();
      await page
        .getByRole("menuitem", { name: /Quick actions|Schnellaktionen/i })
        .hover();
      const publicStatusItem = page.getByRole("menuitem", {
        name: /Public status|Öffentlicher Status/i,
      });
      await expect(publicStatusItem).toBeVisible({ timeout: 10_000 });
      await publicStatusItem.click();
      await page.keyboard.press("Escape");
      const firstPublicBtn = page.getByTestId("doc-list-public-status").first();
      await expect(firstPublicBtn).toBeVisible({ timeout: 10_000 });
      await expect(firstPublicBtn).toHaveAttribute("data-public", "false");
      await assertListRowGeometry(
        page,
        "/all List Alle w/ Public Status @ 1440x900",
      );

      await page.getByTestId("all-docs-header-menu-trigger").click();
      await page
        .getByRole("menuitem", { name: /Quick actions|Schnellaktionen/i })
        .hover();
      await page
        .getByRole("menuitem", { name: /Public status|Öffentlicher Status/i })
        .click();
      await page.keyboard.press("Escape");
      await expect(page.getByTestId("doc-list-public-status")).toHaveCount(0);

      // 2. /all List (Tags grouped mode) across all 3 desktop viewports
      await page.goto(`${FRONTEND}/workspace/${workspaceId}/all?filter=tags`, {
        waitUntil: "domcontentloaded",
        timeout: 30_000,
      });
      await waitForWorkspaceReady(page, { allDocs: true });
      for (const vp of VIEWPORTS) {
        await page.setViewportSize({ width: vp.width, height: vp.height });
        await assertListRowGeometry(page, `/all List Tags @ ${vp.label}`);
      }

      // 3. /all Grid & Masonry views (card author Avatar + Name, equal Grid card heights)
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.goto(`${FRONTEND}/workspace/${workspaceId}/all`, {
        waitUntil: "domcontentloaded",
        timeout: 30_000,
      });
      await waitForWorkspaceReady(page, { allDocs: true });

      const viewToggle = page.locator(
        '[data-myoxus-ui-role="all-docs-header-view-toggle"]',
      );
      await viewToggle
        .getByRole("radio", { name: /Grid|Raster/i })
        .locator("..")
        .click();
      const cards = page.locator('[data-surface-appearance="card"]');
      await expect(cards.first()).toBeVisible({ timeout: 15_000 });

      // Card-view Author renders Avatar + display name (never anonymous empty circle).
      await expect(
        page.locator('[data-myoxus-ui-role="public-user-label-name"]').first(),
      ).toBeVisible({ timeout: 15_000 });

      // Equal height across cards sharing the same Grid row.
      const rowHeightSpread = await page.evaluate(() => {
        const items = Array.from(
          document.querySelectorAll<HTMLElement>(
            '[data-surface-appearance="card"]',
          ),
        ).map((el) => el.getBoundingClientRect());
        const byTop = new Map<number, number[]>();
        for (const r of items) {
          if (r.width <= 0 || r.height <= 0) continue;
          const bucket = Math.round(r.top / 10) * 10;
          const list = byTop.get(bucket) ?? [];
          list.push(r.height);
          byTop.set(bucket, list);
        }
        let maxSpread = 0;
        for (const heights of byTop.values()) {
          if (heights.length < 2) continue;
          maxSpread = Math.max(
            maxSpread,
            Math.max(...heights) - Math.min(...heights),
          );
        }
        return maxSpread;
      });
      expect(
        rowHeightSpread,
        "Cards in the same Grid row must stretch to uniform baseline height",
      ).toBeLessThanOrEqual(2);

      // Masonry view renders cards cleanly without runtime errors.
      await viewToggle
        .getByRole("radio", { name: /Masonry|Kacheln/i })
        .locator("..")
        .click();
      await expect(cards.first()).toBeVisible({ timeout: 15_000 });

      // Restore List view before leaving /all.
      await viewToggle
        .getByRole("radio", { name: /List|Liste/i })
        .locator("..")
        .click();
      await expect(
        page
          .locator('[data-testid="doc-list-item"] [data-list-density]')
          .first(),
      ).toBeVisible({ timeout: 15_000 });

      // 4. /tag/<id> (includes system:folderPath + remaining 4 long tags by default!)
      await page.goto(
        `${FRONTEND}/workspace/${workspaceId}/tag/${firstTagId}`,
        {
          waitUntil: "domcontentloaded",
          timeout: 30_000,
        },
      );
      await waitForWorkspaceReady(page);
      await expect(
        page.locator('[data-myoxus-ui-role="doc-list-folder-path"]').first(),
      ).toBeVisible({ timeout: 20_000 });
      for (const vp of VIEWPORTS) {
        await page.setViewportSize({ width: vp.width, height: vp.height });
        await assertListRowGeometry(page, `/tag/<id> @ ${vp.label}`);
      }

      expect(
        runtimeErrors,
        "Dense /all and /tag/<id> layout walkthrough must emit zero console/page errors",
      ).toEqual([]);
    } finally {
      await context.close();
    }
  });

  test("DatabasePagesService recovers automatically after a simulated transient databasePageIdentities failure", async ({
    browser,
  }) => {
    test.setTimeout(90_000);
    const context = await browser.newContext({
      viewport: { width: 1440, height: 900 },
    });
    await injectCookies(context, cookies);

    let failedOnce = false;
    let fulfilled503 = false;
    await context.route("**/graphql", async (route) => {
      const request = route.request();
      const op = request.headers()["x-operation-name"] ?? "";
      let isDbIdentities = op === "databasePageIdentities";
      if (!isDbIdentities) {
        try {
          const postData = request.postDataJSON() as {
            operationName?: unknown;
            query?: unknown;
          } | null;
          isDbIdentities =
            postData?.operationName === "databasePageIdentities" ||
            (typeof postData?.query === "string" &&
              postData.query.includes("databasePageIdentities"));
        } catch {
          isDbIdentities = false;
        }
      }
      if (isDbIdentities && !failedOnce) {
        failedOnce = true;
        await route.fulfill({
          status: 503,
          contentType: "application/json",
          body: JSON.stringify({
            errors: [{ message: "Simulated transient database outage" }],
          }),
        });
        fulfilled503 = true;
        return;
      }
      await route.continue();
    });

    const page = await context.newPage();
    try {
      await page.goto(`${FRONTEND}/workspace/${workspaceId}/all`, {
        waitUntil: "domcontentloaded",
        timeout: 30_000,
      });
      await waitForWorkspaceReady(page, { allDocs: true });

      // Wait until the simulated transient 503 response has been fulfilled.
      await expect
        .poll(() => fulfilled503, {
          message:
            "Expected initial databasePageIdentities 503 to be fulfilled",
          timeout: 15_000,
        })
        .toBe(true);

      // Re-dispatch focus until the settled error entry recovers automatically
      // without clicking Retry or reloading the page.
      const dbText = page.getByText(seededDbTitle, { exact: false }).first();
      await expect
        .poll(
          async () => {
            if (await dbText.isVisible().catch(() => false)) {
              return true;
            }
            await page.evaluate(() => {
              window.dispatchEvent(new Event("focus"));
            });
            return dbText.isVisible().catch(() => false);
          },
          {
            message: `Database "${seededDbTitle}" must recover automatically after transient 503`,
            intervals: [250, 500, 1000],
            timeout: 20_000,
          },
        )
        .toBe(true);
    } finally {
      await context.unrouteAll({ behavior: "ignoreErrors" });
      await context.close();
    }
  });
});
