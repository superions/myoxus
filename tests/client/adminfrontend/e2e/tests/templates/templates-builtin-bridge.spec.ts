/**
 * E2E: Template Registry Builtin & Native Bundle Policy Contracts.
 *
 * Verifies the live admin-frontend and server template-policy lifecycle:
 *
 *  1. Source filter "Built-in" narrows the catalog to builtin entries.
 *  2. Detail drawer for a builtin entry shows the read-only banner
 *     (`role="status"`, `data-myoxus-ui-role="template-builtin-notice"`) and
 *     read-only metadata without removed client-builder controls.
 *  3. Default Policies tab persists toggle state via `setTemplateDefaultPolicy`
 *     across reload and restores the original state on teardown.
 *  4. Disabling an active default policy excludes that template from a newly
 *     provisioned workspace's template assignments while keeping other active
 *     defaults seeded.
 *  5. Active default policies seed native-bundle assignments for a newly
 *     created workspace without returning retired client-builder reconcile slugs.
 *  6. Retired client-builder compatibility mutations fail closed on the server.
 *
 * Selectors are locale-independent (data-testid + role + UUID) so the test
 * is stable regardless of which language the admin-frontend is rendering in.
 *
 * Prerequisites:
 *   - Stack running: build/scripts/server/stack-up.sh
 *   - Admin user exists (ensured in beforeAll via /api/setup/create-admin-user)
 *
 * Authentication: mirrors the already authenticated request context into the
 * browser, matching templates-navigation without an extra sign-in call.
 */

import type { APIRequestContext, BrowserContext, Page } from "@playwright/test";

import {
  ADMIN_FRONTEND_BASE,
  API_BASE,
  type ApiUser,
  createTestUser,
  deleteTestUser,
  ensureAdminUser,
  gqlRequest,
  injectRequestSessionCookies,
} from "../../fixtures/auth";
import { expect, test } from "../../fixtures/index";

const TEMPLATES_URL = `${ADMIN_FRONTEND_BASE}/templates`;

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

async function signInAsAdmin(
  context: BrowserContext,
  request: APIRequestContext,
): Promise<void> {
  await ensureAdminUser(request);
  await injectRequestSessionCookies(context, request);
}

interface BuiltinPolicy {
  templateId: string;
  applyToNewWorkspaces: boolean;
  selectionMode: string;
  provisioningMode: string;
}

/** Reads the raw default-policy rows so the test can pick a real templateId
 *  to mutate and later restore. */
async function fetchDefaultPolicies(
  request: APIRequestContext,
): Promise<BuiltinPolicy[]> {
  const data = await gqlRequest<{
    admin: { templateDefaultPolicies: BuiltinPolicy[] };
  }>(
    request,
    `query AdminTemplateDefaultPolicies {
       admin {
         templateDefaultPolicies {
           templateId
           applyToNewWorkspaces
           selectionMode
           provisioningMode
         }
       }
     }`,
  );
  return data.admin.templateDefaultPolicies ?? [];
}

/** Restore the original policy; cleanup failures must fail the test. */
async function restoreDefaultPolicy(
  request: APIRequestContext,
  policy: BuiltinPolicy,
): Promise<void> {
  await gqlRequest(
    request,
    `mutation RestorePolicy($templateId: String!, $applyToNewWorkspaces: Boolean!, $selectionMode: SelectionModeType!, $provisioningMode: ProvisioningModeType!) {
         admin {
           setTemplateDefaultPolicy(input: {
             templateId: $templateId,
             applyToNewWorkspaces: $applyToNewWorkspaces,
             selectionMode: $selectionMode,
             provisioningMode: $provisioningMode,
           })
         }
       }`,
    {
      templateId: policy.templateId,
      applyToNewWorkspaces: policy.applyToNewWorkspaces,
      selectionMode: policy.selectionMode,
      provisioningMode: policy.provisioningMode,
    },
  );
}

async function gotoTemplatesPage(page: Page): Promise<void> {
  await page.goto(TEMPLATES_URL, {
    waitUntil: "domcontentloaded",
    timeout: 20_000,
  });
  // Wait for the content template subnav to render before any further interaction.
  await expect(page.getByTestId("templates-content-subnav")).toBeVisible({
    timeout: 10_000,
  });
}

// ---------------------------------------------------------------------------
// INV-TPL-E2E-BB-01: Source filter "Built-in" lists only builtin entries
// ---------------------------------------------------------------------------

test.describe("INV-TPL-E2E-BB-01: Built-in source filter", () => {
  test('selecting "Built-in" filter narrows the catalog to builtin entries', async ({
    page,
    context,
    request,
  }) => {
    await signInAsAdmin(context, request);
    await gotoTemplatesPage(page);

    // Catalog tab is the default — wait for the table to render.
    await expect(page.locator("tbody tr").first()).toBeVisible({
      timeout: 10_000,
    });

    // Total row count before filtering.
    const allRowsBefore = await page.locator("tbody tr").count();

    // Click the "Built-in" filter button.
    const builtinFilter = page.getByRole("combobox", {
      name: "Filter templates",
      exact: true,
    });
    await expect(builtinFilter).toBeVisible({ timeout: 5_000 });
    await builtinFilter.click();
    await page.getByRole("option", { name: "Built-in", exact: true }).click();

    // After clicking, the button is pressed.
    await expect(builtinFilter).toHaveValue("Built-in");

    // Filtered rows: at least one builtin must exist.  Exact count is left
    // open so the test stays valid as the builder evolves.
    const filteredCount = await page.locator("tbody tr").count();
    expect(filteredCount).toBeGreaterThan(0);
    expect(filteredCount).toBeLessThanOrEqual(allRowsBefore);
  });
});

// ---------------------------------------------------------------------------
// INV-TPL-E2E-BB-02: Builtin detail drawer is read-only
// ---------------------------------------------------------------------------

test.describe("INV-TPL-E2E-BB-02: Builtin detail drawer read-only", () => {
  test("opening details on a builtin entry shows read-only notice and metadata", async ({
    page,
    context,
    request,
  }) => {
    await signInAsAdmin(context, request);
    await gotoTemplatesPage(page);
    await expect(page.locator("tbody tr").first()).toBeVisible({
      timeout: 10_000,
    });

    // Filter to builtins so the first row is guaranteed to be a builtin.
    await page
      .getByRole("combobox", { name: "Filter templates", exact: true })
      .click();
    await page.getByRole("option", { name: "Built-in", exact: true }).click();
    await expect(page.locator("tbody tr").first()).toBeVisible({
      timeout: 5_000,
    });

    // Open the row action menu on the first builtin row, then click Details.
    const firstRow = page.locator("tbody tr").first();
    await firstRow.getByTestId("templates-row-menu-trigger").click();
    await page.getByTestId("templates-row-menu-details").click();

    // Drawer renders the read-only banner (role=status) and read-only metadata
    // without editable form fields or retired builder-bump controls.
    const drawer = page.getByRole("dialog");
    await expect(drawer).toBeVisible({ timeout: 5_000 });
    await expect(
      drawer.locator('[data-myoxus-ui-role="template-builtin-notice"]'),
    ).toBeVisible({ timeout: 5_000 });
    await expect(drawer.getByRole("status")).toBeVisible({ timeout: 5_000 });
    expect(await drawer.locator("dl dt").count()).toBeGreaterThan(0);
    await expect(drawer.locator("input, textarea")).toHaveCount(0);
    await expect(
      drawer.getByTestId("templates-bump-builder-version"),
    ).toHaveCount(0);
  });
});

// ---------------------------------------------------------------------------
// Shared helper for BB-04/05/06: sign in as a regular user and return
// their first workspace ID. Missing sign-in/workspace state is a hard E2E
// failure because these specs validate seeded template contracts end-to-end.
// ---------------------------------------------------------------------------

async function signInAsUserAndGetWorkspace(
  request: APIRequestContext,
  email: string,
  password: string,
): Promise<string> {
  const signInRes = await request.post(`${API_BASE}/api/auth/sign-in`, {
    data: { email, password },
    headers: { "Content-Type": "application/json" },
  });
  expect(signInRes.ok(), `sign-in failed for test user ${email}`).toBe(true);

  const wsData = await gqlRequest<{ workspaces: Array<{ id: string }> }>(
    request,
    `query { workspaces { id } }`,
  );

  const workspaceId = wsData.workspaces[0]?.id;
  expect(workspaceId, `test user ${email} must have a workspace`).toEqual(
    expect.any(String),
  );
  return workspaceId;
}

// ---------------------------------------------------------------------------
// INV-TPL-E2E-BB-03: Default-policy toggle persists across reload
// ---------------------------------------------------------------------------

test.describe("INV-TPL-E2E-BB-03: Default-policy toggle round-trip", () => {
  test("toggling applyToNewWorkspaces persists and survives a reload", async ({
    page,
    context,
    request,
    adminRequest,
  }) => {
    await signInAsAdmin(context, request);

    // Pre-fetch real policies via authenticated GQL so we can target a known
    // row.  We capture the original state so we can restore on teardown.
    const policies = await fetchDefaultPolicies(adminRequest);
    expect(policies.length).toBeGreaterThan(0);

    let target: BuiltinPolicy | undefined;

    try {
      await gotoTemplatesPage(page);

      // Switch to Default Policies tab via locale-independent test-id.
      await page.getByTestId("templates-tab-default-policies").click();

      const targetRow = page
        .locator(
          '[data-testid^="default-policy-group-"] [data-myoxus-ui-role="surface-list-item"]',
        )
        .first();
      await targetRow
        .getByRole("button", { name: "Edit", exact: true })
        .click();
      const drawer = page.getByRole("dialog");
      await expect(drawer).toBeVisible();
      const details = await drawer.innerText();
      target = policies.find((policy) => details.includes(policy.templateId));
      expect(
        target,
        "the visible card must identify its server policy",
      ).toBeTruthy();
      const originalState = target!.applyToNewWorkspaces;
      await drawer.getByRole("button", { name: /close/i }).click();
      await expect(drawer).toBeHidden();

      // Narrow the Default Policies tableau to this exact templateId so toggling
      // between the Open and Curated groups keeps the locator pinned to target.
      const policyRows = page.locator(
        '[data-testid^="default-policy-group-"] [data-myoxus-ui-role="surface-list-item"]',
      );
      const searchInput = page.getByRole("textbox", {
        name: /search|suche/i,
      });
      await searchInput.fill(target!.templateId);
      await expect(policyRows).toHaveCount(1, { timeout: 8_000 });
      const pinnedRow = policyRows.first();
      await expect(pinnedRow).toBeVisible({ timeout: 8_000 });

      const switchEl = pinnedRow.getByRole("switch");
      await expect(switchEl).toBeChecked({ checked: originalState });

      // Click the switch — opens the confirm dialog (it does NOT mutate yet).
      await switchEl.locator("xpath=ancestor::label[1]").click();
      const confirmBtn = page.getByTestId("admin-confirm-modal-confirm");
      await expect(confirmBtn).toBeVisible({ timeout: 5_000 });

      // Confirm → fires setTemplateDefaultPolicy mutation.
      await confirmBtn.click();

      // Wait for the dialog to close.
      await expect(confirmBtn).toBeHidden({ timeout: 5_000 });

      // Switch should reflect the new (inverted) state.
      const newExpected = !originalState;
      await expect(pinnedRow.getByRole("switch")).toBeChecked({
        checked: newExpected,
        timeout: 8_000,
      });

      // Reload the page and verify the new state persists.
      await page.reload({ waitUntil: "domcontentloaded" });
      await page.getByTestId("templates-tab-default-policies").click();
      await page
        .getByRole("textbox", { name: /search|suche/i })
        .fill(target!.templateId);
      await expect(policyRows).toHaveCount(1, { timeout: 8_000 });
      const reloadedRow = policyRows.first();
      await expect(reloadedRow).toBeVisible({ timeout: 8_000 });
      const reloadedSwitch = reloadedRow.getByRole("switch");
      await expect(reloadedSwitch).toBeChecked({
        checked: newExpected,
        timeout: 5_000,
      });

      // Cross-check: query the server directly — DB row should match.
      const after = await fetchDefaultPolicies(adminRequest);
      const updated = after.find((p) => p.templateId === target!.templateId);
      expect(updated?.applyToNewWorkspaces).toBe(newExpected);
    } finally {
      // Restore the original policy state so the dev DB is unchanged.
      if (target) await restoreDefaultPolicy(adminRequest, target);
    }
  });
});

// ---------------------------------------------------------------------------
// Shared helpers for BB-04/05/06 (native-bundle default policies & retired
// client-builder compatibility boundaries).
// ---------------------------------------------------------------------------

interface WorkspaceTemplateAssignment {
  templateId: string;
  isEnabled: boolean;
}

async function fetchWorkspaceAssignments(
  adminRequest: APIRequestContext,
  workspaceId: string,
): Promise<WorkspaceTemplateAssignment[]> {
  const data = await gqlRequest<{
    admin: { templateAssignments: WorkspaceTemplateAssignment[] };
  }>(
    adminRequest,
    `query AdminWorkspaceTemplateAssignments($workspaceId: String!) {
       admin {
         templateAssignments(workspaceId: $workspaceId, skip: 0, take: 200) {
           templateId
           isEnabled
         }
       }
     }`,
    { workspaceId },
  );
  return data.admin.templateAssignments ?? [];
}

async function rawGqlRequest(
  request: APIRequestContext,
  query: string,
  variables?: Record<string, unknown>,
): Promise<{ status: number; errors?: Array<{ message: string }> }> {
  const res = await request.post(`${API_BASE}/graphql`, {
    data: { query, variables },
    headers: { "Content-Type": "application/json" },
  });
  const body = (await res.json()) as {
    errors?: Array<{ message: string }>;
  };
  return { status: res.status(), errors: body.errors };
}

// ---------------------------------------------------------------------------
// INV-TPL-E2E-BB-04: Disabled default policy → new workspace provisioning
//   omits that template while still seeding other active defaults.
// ---------------------------------------------------------------------------

test.describe("INV-TPL-E2E-BB-04: Disabled default policy excluded from new-workspace provisioning", () => {
  test("disabled default policy is absent from assignments for a new workspace", async ({
    request,
    adminRequest,
  }) => {
    await ensureAdminUser(adminRequest);

    const catalogData = await gqlRequest<{
      admin: {
        templateCatalog: Array<{ id: string; slug: string; source: string }>;
      };
    }>(
      adminRequest,
      `query {
         admin {
           templateCatalog(status: Active, take: 200) {
             id
             slug
             source
           }
         }
       }`,
    );

    const activeCatalog = catalogData?.admin?.templateCatalog ?? [];
    const activeIds = new Set(activeCatalog.map((entry) => entry.id));
    const policies = await fetchDefaultPolicies(adminRequest);
    const originalPolicy = policies.find(
      (policy) =>
        policy.applyToNewWorkspaces && activeIds.has(policy.templateId),
    );
    if (!originalPolicy) {
      throw new Error(
        "server must seed at least one active template with an enabled default policy",
      );
    }

    let user: ApiUser | null = null;

    try {
      // Disable the template's default policy.
      await gqlRequest(
        adminRequest,
        `mutation DisablePolicy($templateId: String!, $sel: SelectionModeType!, $prov: ProvisioningModeType!) {
           admin {
             setTemplateDefaultPolicy(input: {
               templateId: $templateId,
               applyToNewWorkspaces: false,
               selectionMode: $sel,
               provisioningMode: $prov,
             })
           }
         }`,
        {
          templateId: originalPolicy.templateId,
          sel: originalPolicy.selectionMode,
          prov: originalPolicy.provisioningMode,
        },
      );

      // Create a new user — workspace is initialized without the disabled template.
      user = await createTestUser(adminRequest);

      const workspaceId = await signInAsUserAndGetWorkspace(
        request,
        user.email,
        user.password,
      );

      const assignments = await fetchWorkspaceAssignments(
        adminRequest,
        workspaceId,
      );
      expect(assignments.length).toBeGreaterThan(0);
      expect(assignments.map((a) => a.templateId)).not.toContain(
        originalPolicy.templateId,
      );
    } finally {
      await restoreDefaultPolicy(adminRequest, originalPolicy);
      if (user) {
        await deleteTestUser(adminRequest, user.id);
      }
    }
  });
});

// ---------------------------------------------------------------------------
// INV-TPL-E2E-BB-05: Active default policies seed native-bundle workspace
//   assignments while retired client-builder reconcile slugs stay empty.
// ---------------------------------------------------------------------------

test.describe("INV-TPL-E2E-BB-05: Active default policies seed native bundles without client-builder slugs", () => {
  test("new workspace receives enabled default assignments and no retired client-builder slugs", async ({
    request,
    adminRequest,
  }) => {
    await ensureAdminUser(adminRequest);

    const catalogData = await gqlRequest<{
      admin: {
        templateCatalog: Array<{ id: string; slug: string; source: string }>;
      };
    }>(
      adminRequest,
      `query {
         admin {
           templateCatalog(status: Active, take: 200) {
             id
             slug
             source
           }
         }
       }`,
    );
    const activeCatalogById = new Map(
      (catalogData?.admin?.templateCatalog ?? []).map((entry) => [
        entry.id,
        entry,
      ]),
    );
    const enabledActivePolicies = (
      await fetchDefaultPolicies(adminRequest)
    ).filter(
      (policy) =>
        policy.applyToNewWorkspaces && activeCatalogById.has(policy.templateId),
    );
    expect(enabledActivePolicies.length).toBeGreaterThan(0);

    // Server `apply_default_policies_to_new_workspace` seeds only builtin
    // entries or bundle entries that currently have a Published revision.
    const bundlePolicies = enabledActivePolicies.filter(
      (policy) =>
        activeCatalogById.get(policy.templateId)?.source !== "Builtin",
    );
    const publishedBundleIds = new Set<string>();
    if (bundlePolicies.length > 0) {
      const fields = bundlePolicies
        .map(
          (policy, idx) =>
            `r${idx}: templateRevisions(templateId: ${JSON.stringify(policy.templateId)}, skip: 0, take: 20) { state }`,
        )
        .join("\n");
      const revData = await gqlRequest<{
        admin: Record<string, Array<{ state: string }>>;
      }>(adminRequest, `query { admin { ${fields} } }`);
      bundlePolicies.forEach((policy, idx) => {
        const revisions = revData?.admin?.[`r${idx}`] ?? [];
        if (revisions.some((rev) => rev.state === "Published")) {
          publishedBundleIds.add(policy.templateId);
        }
      });
    }
    const eligiblePolicies = enabledActivePolicies.filter(
      (policy) =>
        activeCatalogById.get(policy.templateId)?.source === "Builtin" ||
        publishedBundleIds.has(policy.templateId),
    );
    expect(eligiblePolicies.length).toBeGreaterThan(0);

    let user: ApiUser | null = null;
    try {
      user = await createTestUser(adminRequest);

      const workspaceId = await signInAsUserAndGetWorkspace(
        request,
        user.email,
        user.password,
      );

      const assignments = await fetchWorkspaceAssignments(
        adminRequest,
        workspaceId,
      );
      const assignedIds = new Set(
        assignments
          .filter((assignment) => assignment.isEnabled)
          .map((assignment) => assignment.templateId),
      );
      for (const policy of enabledActivePolicies) {
        const expectedAssigned =
          activeCatalogById.get(policy.templateId)?.source === "Builtin" ||
          publishedBundleIds.has(policy.templateId);
        expect(
          assignedIds.has(policy.templateId),
          `expected enabled default template ${activeCatalogById.get(policy.templateId)?.slug ?? policy.templateId} assignment=${expectedAssigned}`,
        ).toBe(expectedAssigned);
      }

      // All shipped templates are delivered as server-owned native bundles;
      // the retired client-builder reconcile list remains empty.
      const reconcileData = await gqlRequest<{
        workspaceTemplateReconcileSlugs: Array<{ slug: string }>;
      }>(
        request,
        `mutation ReconcileSlugs($wid: String!, $locale: String!) {
           workspaceTemplateReconcileSlugs(workspaceId: $wid, locale: $locale) {
             slug
           }
         }`,
        { wid: workspaceId, locale: "en" },
      );
      expect(reconcileData.workspaceTemplateReconcileSlugs).toEqual([]);
    } finally {
      if (user) {
        await deleteTestUser(adminRequest, user.id);
      }
    }
  });
});

// ---------------------------------------------------------------------------
// INV-TPL-E2E-BB-06: Retired client-builder compatibility mutations fail
//   closed on the server (retirement stays server-owned and applied reports
//   require a real workspace document ID).
// ---------------------------------------------------------------------------

test.describe("INV-TPL-E2E-BB-06: Retired client-builder compatibility mutations fail closed", () => {
  test("reportTemplateBuilderTrashed and doc-less reportTemplateBuilderApplied are rejected", async ({
    request,
    adminRequest,
  }) => {
    await ensureAdminUser(adminRequest);

    let user: ApiUser | null = null;

    try {
      user = await createTestUser(adminRequest);

      const workspaceId = await signInAsUserAndGetWorkspace(
        request,
        user.email,
        user.password,
      );

      const trashedResult = await rawGqlRequest(
        request,
        `mutation ReportTrashed($wid: String!, $slug: String!) {
           reportTemplateBuilderTrashed(workspaceId: $wid, slug: $slug)
         }`,
        { wid: workspaceId, slug: "business-daily" },
      );
      expect(trashedResult.status).toBe(200);
      expect(trashedResult.errors?.[0]?.message ?? "").toContain(
        "client-reported retirement is unsupported",
      );

      const appliedResult = await rawGqlRequest(
        request,
        `mutation ReportApplied($input: ReportBuilderAppliedInput!) {
           reportTemplateBuilderApplied(input: $input)
         }`,
        {
          input: {
            workspaceId,
            slug: "business-daily",
            appliedHash: "e2e-test-hash",
            locale: "en",
            docId: null,
          },
        },
      );
      expect(appliedResult.status).toBe(200);
      expect(appliedResult.errors?.[0]?.message ?? "").toContain(
        "doc_id is required",
      );
    } finally {
      if (user) {
        await deleteTestUser(adminRequest, user.id);
      }
    }
  });
});
