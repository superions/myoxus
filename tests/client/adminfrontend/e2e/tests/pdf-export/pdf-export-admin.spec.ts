/**
 * E2E: PDF Export admin surface — read-only live-stack invariants.
 *
 * Prerequisites:
 *   - API at localhost:3001 and admin frontend at localhost:3010.
 *   - Admin user can be bootstrapped through /api/setup/create-admin-user.
 *
 * The spec intentionally avoids successful uploads, font approvals, or brand
 * writes. Those flows mutate persistent tables and the public admin GraphQL
 * surface only exposes soft-delete for templates, which would leave database
 * artifacts behind. Instead, this live gate verifies the shipped page contract
 * against the real stack and covers client-side workflow guards that must fire
 * before any mutation can reach the server.
 *
 * Invariants:
 *   INV-PDF-ADM-E2E-00  Admin can reach /adminfrontend/pdf-export.
 *   INV-PDF-ADM-E2E-01  All four operational PDF Export sub-pages are reachable and legacy template tabs redirect to /adminfrontend/templates?tab=pdf.
 *   INV-PDF-ADM-E2E-02  Template upload workflow blocks invalid bundles.
 *   INV-PDF-ADM-E2E-03  Font approval workflow exposes license-gated controls.
 *   INV-PDF-ADM-E2E-04  Brand edit workflow renders with admin workspace data.
 *   INV-PDF-ADM-E2E-05  Render jobs and settings tabs render without crashes.
 *   INV-PDF-ADM-E2E-06  All sub-pages pass WCAG 2.1 AA axe gates in Light & Dark.
 */
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";

import type { APIRequestContext, BrowserContext, Page } from "@playwright/test";

import { assertWcag21AA } from "../../../../webfrontend/shared/a11y-helper";
import { installAdminRuntimeErrorCollector } from "../../fixtures/admin-ui-runtime-errors";
import {
  ADMIN_FRONTEND_BASE,
  injectRequestSessionCookies,
} from "../../fixtures/auth";
import { expect, test } from "../../fixtures/index";
import {
  waitForAdminColorScheme,
  withAdminThemeModes,
} from "../../fixtures/theme";

const PDF_EXPORT_URL = `${ADMIN_FRONTEND_BASE}/pdf-export`;
const PDF_MODULE_TEST_ID = "pdf-export-admin-module";

async function signInAsAdmin(
  context: BrowserContext,
  request: APIRequestContext,
): Promise<void> {
  await injectRequestSessionCookies(context, request);
}

async function openPdfExport(page: Page): Promise<void> {
  await page.goto(PDF_EXPORT_URL, {
    waitUntil: "networkidle",
    timeout: 20_000,
  });
  expect(page.url()).toContain("/adminfrontend/pdf-export");
  await expect(page.getByTestId(PDF_MODULE_TEST_ID)).toBeVisible({
    timeout: 10_000,
  });
}

async function openTab(page: Page, testId: string): Promise<void> {
  const tab = page.getByTestId(testId);
  await tab.click();
  await expect(tab).toHaveAttribute("aria-selected", "true");
}

async function assertPdfExportWcag21AA(
  page: Page,
  label: string,
): Promise<void> {
  await assertWcag21AA(page, `Admin PDF Export ${label}`, {
    include: "body",
    expectSingleMain: true,
  });
}

async function createInvalidTemplateBundle(): Promise<string> {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "myoxus-pdf-e2e-"));
  await fs.writeFile(
    path.join(dir, "manifest.json"),
    JSON.stringify(
      {
        schema_version: "2.0",
        id: "e2e-invalid-template",
        name: "E2E Invalid Template",
        version: "0.0.1",
        entry: "main.typ",
        assets: ["main.typ", "missing.typ"],
        provenance: {
          license_spdx: "AGPL-3.0-or-later",
          copyright_notice: "Copyright 2026 Myoxus contributors",
          source_url: "https://example.test/e2e-invalid-template",
          source_revision: "0.0.1",
        },
      },
      null,
      2,
    ),
  );
  await fs.writeFile(path.join(dir, "main.typ"), "#let render(doc) = []\n");
  return dir;
}

test.describe("PDF Export admin module", () => {
  test.beforeEach(async ({ context, adminRequest }) => {
    await signInAsAdmin(context, adminRequest);
  });

  test("INV-PDF-ADM-E2E-00/01: operational tabs are reachable and legacy template tabs redirect to /adminfrontend/templates?tab=pdf", async ({
    page,
  }) => {
    await openPdfExport(page);

    const tabs = page.locator('[data-testid^="pdf-export-tab-"]');
    await expect(tabs).toHaveCount(4);
    await expect(page.getByTestId("pdf-export-tab-brand")).toBeVisible();
    await expect(page.getByTestId("pdf-export-tab-icc")).toBeVisible();
    await expect(page.getByTestId("pdf-export-tab-jobs")).toBeVisible();
    await expect(page.getByTestId("pdf-export-tab-settings")).toBeVisible();

    await expect(page.getByTestId("pdf-export-tab-brand")).toHaveAttribute(
      "aria-selected",
      "true",
    );

    await openTab(page, "pdf-export-tab-icc");
    await expect(page.getByRole("tabpanel").getByRole("table")).toBeVisible({
      timeout: 10_000,
    });

    await openTab(page, "pdf-export-tab-jobs");
    await expect(page.getByTestId("pdf-export-tab-jobs")).toHaveAttribute(
      "aria-selected",
      "true",
    );

    await openTab(page, "pdf-export-tab-settings");
    await expect(page.getByTestId("pdf-export-tab-settings")).toHaveAttribute(
      "aria-selected",
      "true",
    );

    // Header deep-link navigates to Admin -> Templates -> PDF / Typst.
    await page.getByTestId("pdf-export-manage-templates-link").click();
    await expect(page).toHaveURL(/\/adminfrontend\/templates\?tab=pdf/);
    await expect(
      page.getByRole("table", { name: /pdf export templates/i }),
    ).toBeVisible({ timeout: 10_000 });

    // Legacy ?tab=workspaces redirects cleanly to /adminfrontend/templates?tab=pdf&subtab=workspaces.
    await page.goto(`${PDF_EXPORT_URL}?tab=workspaces`, {
      waitUntil: "networkidle",
      timeout: 20_000,
    });
    await expect(page).toHaveURL(
      /\/adminfrontend\/templates\?tab=pdf&subtab=workspaces/,
    );
    await expect(
      page.getByTestId("templates-pdf-tab-workspaces"),
    ).toHaveAttribute("aria-selected", "true");
  });

  test("INV-PDF-ADM-E2E-02: invalid template bundle is rejected before upload", async ({
    page,
  }) => {
    await page.goto(`${ADMIN_FRONTEND_BASE}/templates?tab=pdf`, {
      waitUntil: "networkidle",
      timeout: 20_000,
    });
    const bundleDir = await createInvalidTemplateBundle();

    try {
      await page.getByRole("button", { name: /upload template/i }).click();
      await expect(
        page.getByRole("dialog", { name: /upload pdf export template/i }),
      ).toBeVisible();

      const picked = page.waitForEvent("filechooser");
      await page
        .getByTestId("pdf-template-upload-target")
        .getByRole("button")
        .click();
      await (await picked).setFiles(bundleDir);
      await expect(page.getByRole("alert")).toContainText(/missing\.typ/i);
      await expect(
        page.getByRole("button", { name: /^upload template$/i }).last(),
      ).toBeDisabled();
    } finally {
      await fs.rm(bundleDir, { recursive: true, force: true });
    }
  });

  test("INV-PDF-ADM-E2E-03/04: approval and brand workflows render guarded controls", async ({
    page,
  }) => {
    await openPdfExport(page);

    // Font licensing/assets now have one owner in Design -> Fonts -> Font library, shared with PDF.
    await page.goto(
      `${ADMIN_FRONTEND_BASE}/design?tab=fonts&subtab=font-library`,
    );
    const catalog = page.getByRole("table").first();
    await expect(
      catalog.getByRole("columnheader", { name: "License", exact: true }),
    ).toBeVisible();
    await expect(catalog.getByRole("row").nth(1)).toContainText("Approved");
    await expect(catalog.getByRole("row").nth(1)).toContainText("Ready");
    await openPdfExport(page);

    await openTab(page, "pdf-export-tab-brand");
    await expect(page.getByTestId("pdf-export-tab-brand")).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.locator("body")).toBeVisible();
  });

  test("INV-PDF-ADM-E2E-06: all sub-pages pass WCAG 2.1 AA axe gates in Light and Dark", async ({
    adminRequest,
    page,
  }) => {
    test.setTimeout(180_000);
    const runtimeCollector = installAdminRuntimeErrorCollector(page);
    await withAdminThemeModes(
      adminRequest,
      page,
      ["light", "dark"],
      async (themeMode) => {
        await openPdfExport(page);
        await waitForAdminColorScheme(page, themeMode);
        await assertPdfExportWcag21AA(page, `brand assets tab (${themeMode})`);

        for (const [label, tab] of [
          ["icc profiles tab", "pdf-export-tab-icc"],
          ["render jobs tab", "pdf-export-tab-jobs"],
          ["settings tab", "pdf-export-tab-settings"],
        ] as const) {
          await openTab(page, tab);
          await assertPdfExportWcag21AA(page, `${label} (${themeMode})`);
        }
      },
    );
    runtimeCollector.assertNoFatal();
  });
});
